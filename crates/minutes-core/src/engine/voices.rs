//! 話者係。行を1つずつもらい、声の似かたで番号を付けて `SessionActor` に送る（設計書 Phase 2 の 5章）。
//!
//! 約束：
//!   - 声の特徴は、差し込まれた係（`SpeakerEngine`）の中にだけある。ここでは番号しか受け取らない（P7）
//!   - 音声の置き場所を覚えない。計算の順番が来てから、開いた音声を書き手にもらう
//!   - 計算は優先度の低い1スレッド。アプリ全体でも、同時に1つだけ（設計書 4.3節）
//!   - どう終わっても、終わる時に声の特徴を捨てる

use std::io;
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use minutes_contract::{SpeakerEngine, VOICE_WINDOW_SAMPLES};

use super::turns::{lower_priority, WorkTurns};
use crate::actor::{SessionHandle, VoiceJob};
use crate::domain::speakers::{number_rows, HeardRow, SpeakerStage};
use crate::domain::time::SampleRange;
use crate::speech::detector::SpeechDetector;
use crate::speech::resample::to_f32;
use crate::speech::voice_window::{pick_row_windows, stands_out, QUIET_SAMPLES};
use crate::store::StoreError;

/// 音声が読めない時は、1回だけ、開き直した音声でやり直す
const MAX_READS: u32 = 2;

/// 声を聞き分ける部品を用意する。失敗したら、その理由（画面に出せる日本語）
pub type PrepareSpeaker = dyn FnOnce() -> Result<Box<dyn SpeakerEngine>, String> + Send;

// ---- 話者係 ----

/// 話者係を始める。整理が済むか、`SessionActor` が終わるか、止められると終わる。
///
/// 部品の用意（約1秒）も係の中で行うので、録音の開始を待たせない
pub fn spawn_voice_worker(
    session: SessionHandle,
    session_id: String,
    prepare: Box<PrepareSpeaker>,
    detector: Box<dyn SpeechDetector>,
    turns: Arc<WorkTurns>,
) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("minutes-voices".into())
        .spawn(move || {
            lower_priority();
            if let Err(why) = work(&session, &session_id, prepare, detector, &turns) {
                session.voices_stopped(why);
            }
            turns.leave(&session_id);
        })
}

fn work(
    session: &SessionHandle,
    session_id: &str,
    prepare: Box<PrepareSpeaker>,
    detector: Box<dyn SpeechDetector>,
    turns: &WorkTurns,
) -> Result<(), String> {
    let Some(turn) = turns.wait(session_id) else {
        return Ok(());
    };
    let mut listener = VoiceListener::new(prepare()?, detector);
    drop(turn);
    while let Some(job) = session.next_voice_job(listener.row_count()) {
        let Some(turn) = turns.wait(session_id) else {
            return Ok(());
        };
        match job {
            VoiceJob::Line { range, is_live } => {
                // 周りの静かさを見るため、行の少し前から読む
                let from = range.start().saturating_sub(QUIET_SAMPLES as u64);
                let with_past = SampleRange::new(from, range.end()).unwrap_or(range);
                let Some(pcm) = read_audio(session, with_past) else {
                    return Ok(());
                };
                let pcm = pcm.map_err(|error| {
                    format!("音声が読めないので、話者を分けられませんでした。{error}")
                })?;
                let has_voice = listener.hear_pcm(range, with_past.start(), &pcm);
                if has_voice && is_live {
                    session.report_voices(number_rows(&listener.rows()), SpeakerStage::Provisional);
                }
            }
            VoiceJob::Settle => {
                let numbered = number_rows(&listener.rows());
                // 知らせるより先に、声の特徴を捨てる（T-29）
                drop(listener);
                drop(turn);
                session.report_voices(numbered, SpeakerStage::Settled);
                return Ok(());
            }
        }
    }
    Ok(())
}

/// 音声の範囲を読む。やり直す時も、今の音声を開いてもらう所から始める。帰る時は `None`
fn read_audio(session: &SessionHandle, range: SampleRange) -> Option<Result<Vec<i16>, StoreError>> {
    let mut reads = 1;
    loop {
        let audio = session.open_audio_for_voices()?;
        match audio.and_then(|mut audio| audio.read_range(range)) {
            Err(_) if reads < MAX_READS => reads += 1,
            answer => return Some(answer),
        }
    }
}

/// 行から窓を選んで聞き、行ごとの答えをまとめる。アプリと、正しさを測る道具の両方が使う
pub struct VoiceListener {
    engine: Box<dyn SpeakerEngine>,
    detector: Box<dyn SpeechDetector>,
    /// 行ごとの（範囲, 覚えた窓ごとに、周りの音より十分大きいか）
    heard: Vec<(SampleRange, Vec<bool>)>,
}

impl VoiceListener {
    pub fn new(engine: Box<dyn SpeakerEngine>, detector: Box<dyn SpeechDetector>) -> Self {
        Self {
            engine,
            detector,
            heard: Vec::new(),
        }
    }

    pub fn row_count(&self) -> usize {
        self.heard.len()
    }

    /// 行を1つ聞く。返すのは、声を1つでも覚えたか。`pcm` は、録音の `pcm_start` から行の終わりまでの音。
    ///
    /// 約束：話し声が足りない行と、声の特徴を作れなかった行は、「声の無い行」として数える
    pub fn hear_pcm(&mut self, range: SampleRange, pcm_start: u64, pcm: &[i16]) -> bool {
        let row_at = (range.start() - pcm_start) as usize;
        let windows = pick_row_windows(self.detector.as_mut(), pcm.get(row_at..).unwrap_or(&[]));
        let mut voices = Vec::with_capacity(windows.len());
        for window in &windows {
            let at = row_at + window.start;
            let sound = to_f32(&pcm[at..at + VOICE_WINDOW_SAMPLES]);
            let is_heard = sound
                .as_slice()
                .try_into()
                .is_ok_and(|sound| self.engine.remember(sound).is_ok());
            // 覚えられなかった窓も「確かでない」と数えて、行に番号が付かないようにする
            voices.push(is_heard.then(|| stands_out(pcm_start, pcm, at)));
        }
        let is_whole = voices.iter().all(Option::is_some);
        let kept = voices.into_iter().flatten();
        let kept: Vec<bool> = kept.map(|is_clear| is_clear && is_whole).collect();
        let has_voice = !kept.is_empty();
        self.heard.push((range, kept));
        has_voice
    }

    /// 今までの行の答え。行を聞くたびに、全部をまとめ直した結果になる
    pub fn rows(&self) -> Vec<HeardRow> {
        let mut answers = self.engine.group().into_iter();
        self.heard
            .iter()
            .map(|(range, clear)| HeardRow {
                range: *range,
                voices: clear
                    .iter()
                    .zip(answers.by_ref())
                    .map(|(is_clear, voice)| (voice.group, voice.is_close && *is_clear))
                    .collect(),
            })
            .collect()
    }
}
