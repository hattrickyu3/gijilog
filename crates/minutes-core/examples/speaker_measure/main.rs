//! 声を見分ける力を測る道具（T-26 の材料）。**話者の正解が付いた公開音声だけに使う。**
//!
//! 使い方：
//!   speaker_measure clips   --model speaker.onnx --list 音声の一覧.txt --out 結果 [--threads 8]
//!   speaker_measure session --model speaker.onnx --wav 録音.wav --out 結果 [--threads 8]
//!
//! `clips` は1ファイルを1行とみなす。`session` は、アプリと同じ検出と区切りで行を作り、
//! アプリと同じ窓の選び方・まとめ方・番号の付け方で、行に番号を付ける。
//!
//! 約束：
//!   - 声の特徴はファイルに出さない。出すのは、行の位置と番号（結果.json）、窓どうしの類似度の表（結果.bin）だけ
//!   - 入力の WAV は読むだけで、変えない

use std::collections::HashMap;
use std::error::Error;
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use minutes_contract::{HeardVoice, SpeakerEngine, VoiceUnusable, VOICE_WINDOW_SAMPLES};
use minutes_core::domain::speakers::{number_rows, HeardRow};
use minutes_core::domain::time::SampleRange;
use minutes_core::engine::voices::VoiceListener;
use minutes_core::speech::detector::{EarshotDetector, SpeechDetector, FRAME_SAMPLES};
use minutes_core::speech::segmenter::{Segmenter, SegmenterConfig};
use minutes_core::speech::voice_window::{speech_frames, speech_len, QUIET_SAMPLES};
use minutes_speaker::{SpeakerModel, VoiceFeature, VoiceMemory};
use rayon::prelude::*;
use serde_json::json;

type Answer<T> = Result<T, Box<dyn Error>>;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("失敗：{error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Answer<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let option = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|at| args.get(at + 1))
            .cloned()
    };
    let need = |name: &str| option(name).ok_or(format!("{name} が要ります"));
    let threads = option("--threads").map_or(Ok(8), |t| t.parse())?;
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build_global()?;

    let started = Instant::now();
    let model = SpeakerModel::load(Path::new(&need("--model")?))?;
    let load_ms = started.elapsed().as_millis();
    let (rows, speech) = match args.first().map(String::as_str) {
        Some("clips") => (clip_rows(&need("--list")?)?, Vec::new()),
        Some("session") => session_rows(&read_wav(&need("--wav")?)?)?,
        _ => return Err("最初の言葉は clips か session にしてください".into()),
    };

    // アプリと同じ `VoiceListener` に、窓を選ばせる。特徴は時間がかかるので、後でまとめて作る
    let windows = Arc::new(Mutex::new(Vec::new()));
    let mut listener = VoiceListener::new(
        Box::new(Collector(windows.clone())),
        Box::new(EarshotDetector::default()),
    );
    for row in &rows {
        listener.hear_pcm(row.range, row.pcm_start, &row.pcm);
    }
    let picked = listener.rows();
    let windows = std::mem::take(&mut *windows.lock().map_err(|_| "窓を集められません")?);

    let started = Instant::now();
    let features = windows
        .par_iter()
        .map(|window| model.describe(window))
        .collect::<Result<Vec<VoiceFeature>, _>>()?;
    let describe_ms = started.elapsed().as_millis();

    let mut table = Vec::with_capacity(features.len() * features.len() * 4);
    for a in &features {
        for b in &features {
            table.extend_from_slice(&a.similarity(b).to_le_bytes());
        }
    }
    // アプリと同じまとめ方と番号の付け方
    let started = Instant::now();
    let voices = VoiceMemory::with_features(model, features).group();
    let heard: Vec<HeardRow> = picked
        .iter()
        .map(|row| HeardRow {
            range: row.range,
            voices: row
                .voices
                .iter()
                .map(|(at, is_clear)| (voices[*at].group, voices[*at].is_close && *is_clear))
                .collect(),
        })
        .collect();
    let numbers: HashMap<u64, u32> = number_rows(&heard)
        .into_iter()
        .map(|turn| (turn.range.start(), turn.speaker))
        .collect();
    let group_ms = started.elapsed().as_millis();

    let out = need("--out")?;
    std::fs::write(format!("{out}.bin"), table)?;
    let result = json!({
        "threads": threads,
        "loadMs": load_ms,
        "describeMs": describe_ms,
        "groupMs": group_ms,
        "rows": rows.iter().zip(&picked).map(|(row, picked)| json!({
            "name": row.name,
            "start": row.range.start(),
            "end": row.range.end(),
            "speech": row.speech,
            "windows": picked.voices.iter().map(|(at, _)| at).collect::<Vec<_>>(),
            // clips では、行の始まりが全部0なので番号は使わない
            "number": numbers.get(&row.range.start()),
        })).collect::<Vec<_>>(),
        "speech": speech,
    });
    std::fs::write(format!("{out}.json"), result.to_string())?;
    println!(
        "{out}：{}行、窓{}個、読み込み{load_ms}ms、特徴{describe_ms}ms、まとめ{group_ms}ms",
        rows.len(),
        windows.len()
    );
    Ok(())
}

/// 窓の音を集めるだけの係。何番目の窓かを、まとまりの番号の代わりに返す
struct Collector(Arc<Mutex<Vec<Box<[f32; VOICE_WINDOW_SAMPLES]>>>>);

impl SpeakerEngine for Collector {
    fn remember(&mut self, window: &[f32; VOICE_WINDOW_SAMPLES]) -> Result<(), VoiceUnusable> {
        self.0
            .lock()
            .map_err(|_| VoiceUnusable)?
            .push(Box::new(*window));
        Ok(())
    }
    fn group(&self) -> Vec<HeardVoice> {
        let count = self.0.lock().map_or(0, |windows| windows.len());
        let nth = |group| HeardVoice {
            group,
            is_close: true,
        };
        (0..count).map(nth).collect()
    }
}

struct Row {
    name: String,
    range: SampleRange,
    /// 録音の `pcm_start` から行の終わりまでの音。アプリと同じだけ前から持つ
    pcm_start: u64,
    pcm: Vec<i16>,
    /// 行の話し声の長さ（サンプル数）
    speech: usize,
}

impl Row {
    fn new(
        name: String,
        range: SampleRange,
        whole: &[i16],
        detector: &mut dyn SpeechDetector,
    ) -> Self {
        let (start, end) = (range.start() as usize, range.end() as usize);
        let pcm_start = start.saturating_sub(QUIET_SAMPLES);
        Self {
            name,
            range,
            pcm_start: pcm_start as u64,
            pcm: whole[pcm_start..end].to_vec(),
            speech: speech_len(&speech_frames(detector, &whole[start..end])),
        }
    }
}

fn clip_rows(list: &str) -> Answer<Vec<Row>> {
    let mut detector = EarshotDetector::default();
    std::fs::read_to_string(list)?
        .lines()
        .filter(|line| !line.is_empty())
        .map(|path| {
            let pcm = read_wav(path)?;
            let range = SampleRange::new(0, pcm.len() as u64)?;
            Ok(Row::new(path.to_owned(), range, &pcm, &mut detector))
        })
        .collect()
}

/// アプリと同じ検出と区切りで行を作る。録音全体の話し声の範囲も返す
fn session_rows(pcm: &[i16]) -> Answer<(Vec<Row>, Vec<[usize; 2]>)> {
    let mut detector = EarshotDetector::default();
    let mut segmenter = Segmenter::new(SegmenterConfig::default(), 0)?;
    let mut cuts = Vec::new();
    let (frames, rest) = pcm.as_chunks::<FRAME_SAMPLES>();
    for frame in frames {
        cuts.extend(segmenter.push(frame, detector.score(frame)));
    }
    if !rest.is_empty() {
        cuts.extend(segmenter.push(rest, 0.0));
    }
    cuts.extend(segmenter.finish());

    let mut spans: Vec<[usize; 2]> = Vec::new();
    for (n, on) in speech_frames(&mut detector, pcm).into_iter().enumerate() {
        let (start, end) = (n * FRAME_SAMPLES, (n + 1) * FRAME_SAMPLES);
        match spans.last_mut() {
            Some(last) if on && last[1] == start => last[1] = end,
            _ if on => spans.push([start, end]),
            _ => {}
        }
    }
    let rows = cuts
        .iter()
        .map(|cut| Row::new(String::new(), cut.range, pcm, &mut detector))
        .collect();
    Ok((rows, spans))
}

/// 16kHz・1ch・16bit の WAV だけを読む
fn read_wav(path: &str) -> Answer<Vec<i16>> {
    let bytes = std::fs::read(path)?;
    let word = |at: usize| bytes.get(at..at + 4).and_then(|b| b.try_into().ok());
    let mut at = 12;
    let mut is_expected = false;
    while let Some(size) = word(at + 4).map(u32::from_le_bytes) {
        let body = at + 8;
        let end = (body + size as usize).min(bytes.len());
        match &bytes[at..at + 4] {
            b"fmt " => {
                is_expected = bytes[body..].starts_with(&[1, 0, 1, 0])
                    && word(body + 4).map(u32::from_le_bytes) == Some(16_000)
                    && bytes[body + 14..].starts_with(&[16, 0]);
            }
            b"data" if is_expected => {
                let (samples, _) = bytes[body..end].as_chunks::<2>();
                return Ok(samples.iter().map(|b| i16::from_le_bytes(*b)).collect());
            }
            _ => {}
        }
        at = body + size as usize + (size as usize & 1);
    }
    Err(format!("16kHz・1ch・16bit の WAV ではありません：{path}").into())
}
