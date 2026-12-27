//! 保存済みの議事録の同じ行を、複数のモデルで認識し直して速さを比べる。
//!
//! 行ごとにモデルを交代で走らせる。CPU の温度による速さの変化が、どのモデルにも同じにかかる。

use std::path::PathBuf;
use std::time::Instant;

use minutes_core::engine::{Recognition, RecognitionHints, Recognizer};
use minutes_core::speech::resample::to_f32;
use minutes_core::store::audio::AudioReader;
use minutes_core::store::session_repo::SessionRepo;
use serde_json::json;

use crate::support::{load_model, peak_memory_mib, save_json, spread, AnyResult, Options};

struct Entry {
    recognizer: minutes_core::engine::haas::HaasRecognizer,
    seconds: Vec<f64>,
    texts: Vec<String>,
}

pub fn run(options: &Options) -> AnyResult<()> {
    let out = options.output_path("out")?;
    let threads = options.number_or("threads", 8)? as usize;
    let every = options.number_or("every", 1)?.max(1) as usize;
    let session_folder = options.path("session")?;
    let doc = SessionRepo::new(&session_folder).load()?.doc;
    let mut audio = AudioReader::open(
        &session_folder,
        doc.export().folder.as_deref(),
        doc.track().location(),
    )?;
    let mut entries = Vec::new();
    for path in options.text("models")?.split(',') {
        entries.push(Entry {
            recognizer: load_model(&PathBuf::from(path))?,
            seconds: Vec::new(),
            texts: Vec::new(),
        });
    }
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;

    let mut audio_seconds = Vec::new();
    for (index, segment) in doc.segments().iter().step_by(every).enumerate() {
        let pcm = to_f32(&audio.read_range(segment.range())?);
        audio_seconds.push(pcm.len() as f64 / 16_000.0);
        if index == 0 {
            for entry in &mut entries {
                recognize(&pool, &mut entry.recognizer, &pcm)?; // 準備運動。数えない
            }
        }
        // 先に走る方が有利・不利にならないよう、行ごとに順番を入れ替える
        let count = entries.len();
        for turn in 0..count {
            let entry = &mut entries[(index + turn) % count];
            let started = Instant::now();
            let recognition = recognize(&pool, &mut entry.recognizer, &pcm)?;
            entry.seconds.push(started.elapsed().as_secs_f64());
            entry.texts.push(recognition.text);
        }
    }

    let total_audio: f64 = audio_seconds.iter().sum();
    let models: Vec<_> = entries
        .iter()
        .map(|entry| {
            let total: f64 = entry.seconds.iter().sum();
            let speeds: Vec<f64> = audio_seconds
                .iter()
                .zip(&entry.seconds)
                .map(|(a, t)| a / t)
                .collect();
            json!({
                "variant": entry.recognizer.info().variant,
                "totalMs": (total * 1000.0).round(),
                "timesRealtime": total_audio / total,
                "perLineTimesRealtime": spread(&speeds),
                "characters": entry.texts.iter().map(|t| t.chars().count()).sum::<usize>(),
                "emptyLines": entry.texts.iter().filter(|t| t.is_empty()).count(),
            })
        })
        .collect();
    let first = &entries[0].texts;
    let differences: Vec<_> = entries[1..]
        .iter()
        .map(|entry| {
            let distance: usize = first
                .iter()
                .zip(&entry.texts)
                .map(|(a, b)| edit_distance(a, b))
                .sum();
            let base: usize = first.iter().map(|t| spoken_characters(t).len()).sum();
            json!({
                "variant": entry.recognizer.info().variant,
                "againstFirst": distance as f64 / base.max(1) as f64,
                "identicalLines": first.iter().zip(&entry.texts).filter(|(a, b)| a == b).count(),
            })
        })
        .collect();
    save_json(
        &out,
        &json!({
            "threads": threads,
            "everyNthLine": every,
            "lines": audio_seconds.len(),
            "audioSeconds": total_audio,
            "models": models,
            // 正解の文が無いので精度ではない。2つの出力がどれだけ違うかだけを表す
            "characterDifference": differences,
            "peakMemoryMib": peak_memory_mib().round(),
        }),
    )
}

fn recognize(
    pool: &rayon::ThreadPool,
    recognizer: &mut (impl Recognizer + ?Sized),
    pcm: &[f32],
) -> AnyResult<Recognition> {
    Ok(pool.install(move || recognizer.recognize(pcm, &RecognitionHints::default()))?)
}

/// 記号と空白を除いた文字
fn spoken_characters(text: &str) -> Vec<char> {
    text.chars()
        .filter(|c| c.is_alphanumeric() || *c == 'ー')
        .collect()
}

fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b) = (spoken_characters(a), spoken_characters(b));
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let replaced = diagonal + usize::from(x != y);
            diagonal = row[j + 1];
            row[j + 1] = replaced.min(row[j] + 1).min(diagonal + 1);
        }
    }
    row[b.len()]
}
