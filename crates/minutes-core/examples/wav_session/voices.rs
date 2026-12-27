//! アプリと同じ話者係を動かして、録音と聞き取りへの影響を測る（T-25）。
//!
//! 約束：
//!   - 動かすのは、アプリの `spawn_voice_worker` そのもの。ここでは時間とメモリを記録するだけ
//!   - 声の特徴には触れない。返すのは件数・時間・メモリだけ

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use minutes_contract::{HeardVoice, SpeakerEngine, VoiceUnusable, VOICE_WINDOW_SAMPLES};
use minutes_core::actor::SessionHandle;
use minutes_core::domain::view::SpeakerProgress;
use minutes_core::engine::catalog::SPEAKER_MODEL;
use minutes_core::engine::turns::WorkTurns;
use minutes_core::engine::voices::spawn_voice_worker;
use minutes_core::speech::detector::EarshotDetector;
use minutes_speaker::{SpeakerModel, VoiceMemory};
use serde_json::{json, Value};

use crate::support::{current_memory_mib, spread, AnyResult};

const MEMORY_EVERY: Duration = Duration::from_secs(60);
const LOOK_EVERY: Duration = Duration::from_millis(50);

#[derive(Default)]
struct Times {
    remember: Vec<f64>,
    group: Vec<f64>,
}

/// 計算の時間を記録する包み
struct Timed {
    inner: VoiceMemory,
    times: Arc<Mutex<Times>>,
}

impl Timed {
    fn note(&self, started: Instant, list: impl FnOnce(&mut Times) -> &mut Vec<f64>) {
        let mut times = self.times.lock().unwrap_or_else(PoisonError::into_inner);
        list(&mut times).push(started.elapsed().as_secs_f64());
    }
}

impl SpeakerEngine for Timed {
    fn remember(&mut self, window: &[f32; VOICE_WINDOW_SAMPLES]) -> Result<(), VoiceUnusable> {
        let started = Instant::now();
        let result = self.inner.remember(window);
        self.note(started, |times| &mut times.remember);
        result
    }
    fn group(&self) -> Vec<HeardVoice> {
        let started = Instant::now();
        let voices = self.inner.group();
        self.note(started, |times| &mut times.group);
        voices
    }
}

pub struct VoiceWork {
    session: SessionHandle,
    worker: JoinHandle<()>,
    times: Arc<Mutex<Times>>,
}

impl VoiceWork {
    pub fn start(
        model: PathBuf,
        id: &str,
        session: SessionHandle,
        turns: Arc<WorkTurns>,
    ) -> AnyResult<Self> {
        session.begin_voices(SPEAKER_MODEL.sha256)?;
        let times = Arc::<Mutex<Times>>::default();
        let noted = times.clone();
        let worker = spawn_voice_worker(
            session.clone(),
            id.to_owned(),
            Box::new(move || {
                let model = SpeakerModel::load(&model).map_err(|e| e.to_string())?;
                Ok(Box::new(Timed {
                    inner: VoiceMemory::new(model),
                    times: noted,
                }))
            }),
            Box::new(EarshotDetector::default()),
            turns,
        )?;
        Ok(Self {
            session,
            worker,
            times,
        })
    }

    fn heard(&self) -> usize {
        let times = self.times.lock().unwrap_or_else(PoisonError::into_inner);
        times.remember.len()
    }

    /// 整理が済むまで待ち、件数と時間を返す。`live` は、録音を止めた時までに聞いた窓の数
    pub fn finish(self, live: usize) -> AnyResult<Value> {
        let started = Instant::now();
        while self.session.view()?.speaker_progress == SpeakerProgress::Working {
            thread::sleep(LOOK_EVERY);
        }
        let cleanup_ms = started.elapsed().as_millis();
        let view = self.session.view()?;
        let _ = self.worker.join();
        let times = self.times.lock().unwrap_or_else(PoisonError::into_inner);
        let numbered = view.segments.iter().filter(|line| line.has_speaker_number);
        Ok(json!({
            "progress": view.speaker_progress,
            "windows": times.remember.len(),
            "windowsWhileRecording": live,
            "secondsPerWindow": spread(&times.remember),
            "secondsPerGrouping": spread(&times.group),
            "cleanupMs": cleanup_ms,
            "numberedLines": numbered.count(),
        }))
    }

    pub fn windows_so_far(&self) -> usize {
        self.heard()
    }
}

/// 1分ごとのメモリを記録する。話者係の有り無しの両方で使う
pub struct MemoryLog {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<Vec<f64>>,
}

impl MemoryLog {
    pub fn start() -> AnyResult<Self> {
        let stop = Arc::<AtomicBool>::default();
        let is_over = stop.clone();
        let thread = thread::Builder::new()
            .name("memory-log".into())
            .spawn(move || {
                let (mut log, mut due) = (Vec::new(), Instant::now());
                while !is_over.load(Ordering::Relaxed) {
                    if Instant::now() >= due {
                        log.push(current_memory_mib().round());
                        due += MEMORY_EVERY;
                    }
                    thread::sleep(LOOK_EVERY);
                }
                log
            })?;
        Ok(Self { stop, thread })
    }

    pub fn finish(self) -> Vec<f64> {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.join().unwrap_or_default()
    }
}
