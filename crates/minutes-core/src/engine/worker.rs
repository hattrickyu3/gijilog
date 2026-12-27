//! 認識係。認識待ちを1件ずつもらい、音声をファイルから読んで認識し、結果を `SessionActor` に送る。

use std::io;
use std::thread::{self, JoinHandle};

use rayon::ThreadPool;

use super::{EngineInfo, Recognition, RecognitionHints, RecognizeError, Recognizer};
use crate::actor::{AssignedJob, JobPace, SessionHandle};
use crate::domain::SegmentId;
use crate::speech::resample::to_f32;

/// 失敗したら1回だけ自動でやり直す（設計書 6.4）
const MAX_ATTEMPTS: u32 = 2;
const MAX_LIVE_THREADS: usize = 4;

/// 認識に使うスレッドの数
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecognitionThreads {
    /// 録音中
    pub live: usize,
    /// 停止した後の残り
    pub catch_up: usize,
}

impl RecognitionThreads {
    /// 約束：live は1〜4、catch_up は1〜8（設計書 4.3）
    pub fn recommended(logical_cpus: usize) -> Self {
        Self {
            live: (logical_cpus / 2).clamp(1, MAX_LIVE_THREADS),
            catch_up: minutes_contract::recommend_threads(logical_cpus),
        }
    }
}

/// 認識1件の報告
#[derive(Debug)]
pub struct RecognitionReport {
    pub segment_id: SegmentId,
    pub engine: EngineInfo,
    /// 最後の失敗は、記録に残す短い印で返す
    pub result: Result<Recognition, String>,
    pub attempts: u32,
}

/// 認識係を始める。`SessionActor` が終わると、認識係も終わる
pub fn spawn_recognition_worker(
    session: SessionHandle,
    mut recognizer: Box<dyn Recognizer>,
    threads: RecognitionThreads,
) -> io::Result<JoinHandle<()>> {
    let live = build_pool(threads.live)?;
    let catch_up = build_pool(threads.catch_up)?;
    thread::Builder::new()
        .name("minutes-recognition".into())
        .spawn(move || {
            while let Some(job) = session.next_job() {
                let pool = match job.pace {
                    JobPace::Live => &live,
                    JobPace::CatchUp => &catch_up,
                };
                let report = run_job(&job, recognizer.as_mut(), pool);
                session.report_recognition(report);
            }
        })
}

fn build_pool(threads: usize) -> io::Result<ThreadPool> {
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|n| format!("minutes-recognition-{n}"))
        .build()
        .map_err(io::Error::other)
}

fn run_job(
    job: &AssignedJob,
    recognizer: &mut dyn Recognizer,
    pool: &ThreadPool,
) -> RecognitionReport {
    let mut attempts = 0;
    let result = loop {
        attempts += 1;
        match recognize_once(job, recognizer, pool) {
            Ok(recognition) => break Ok(recognition),
            Err(code) if attempts >= MAX_ATTEMPTS => break Err(code),
            Err(_) => {}
        }
    };
    RecognitionReport {
        segment_id: job.segment_id.clone(),
        engine: recognizer.info(),
        result,
        attempts,
    }
}

fn recognize_once(
    job: &AssignedJob,
    recognizer: &mut dyn Recognizer,
    pool: &ThreadPool,
) -> Result<Recognition, String> {
    let pcm = job
        .audio
        .open()
        .and_then(|mut reader| reader.read_range(job.range))
        .map_err(|_| "AUDIO_UNREADABLE".to_owned())?;
    let pcm = to_f32(&pcm);
    // 対応していない手がかりを渡すと断られるので、使えるエンジンにだけ単語帳を渡す
    let hints = RecognitionHints {
        vocabulary: job
            .vocabulary
            .clone()
            .filter(|_| recognizer.capabilities().vocabulary),
    };
    // move で「1人だけが使う借用」ごと渡す（Recognizer は同時に使えない約束のため）
    pool.install(move || recognizer.recognize(&pcm, &hints))
        .map_err(|e: RecognizeError| e.code().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_counts_follow_the_design() {
        let of = |cpus| {
            let t = RecognitionThreads::recommended(cpus);
            (t.live, t.catch_up)
        };
        assert_eq!(of(0), (1, 1));
        assert_eq!(of(1), (1, 1));
        assert_eq!(of(4), (2, 4));
        assert_eq!(of(8), (4, 8));
        assert_eq!(of(16), (4, 8));
    }
}
