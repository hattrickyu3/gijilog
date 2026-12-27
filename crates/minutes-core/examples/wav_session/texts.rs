//! アプリと同じ「文を読む係」を動かして、録音への影響（T-25）と、停止後の時間とメモリ（T-46）を測る。
//!
//! 約束：
//!   - 動かすのは、アプリの `spawn_text_worker` そのもの。ここでは時間とメモリを記録するだけ
//!   - 選ばれた文は返さない。返すのは件数・時間・メモリだけ

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use minutes_contract::{TextEncoder, TextUnusable};
use minutes_core::actor::SessionHandle;
use minutes_core::domain::view::TextProgress;
use minutes_core::engine::catalog::TEXT_MODEL;
use minutes_core::engine::texts::{spawn_text_worker, TextNeeds};
use minutes_core::engine::turns::WorkTurns;
use minutes_text_encoder::NexteraBert;
use serde_json::{json, Value};

use crate::support::{current_memory_mib, spread, AnyResult};

const LOOK_EVERY: Duration = Duration::from_millis(20);

#[derive(Default)]
struct Times {
    /// モデルを読み込み始めた時刻
    loads: Vec<Instant>,
    sentences: Vec<f64>,
}

type Noted = Arc<Mutex<Times>>;

/// 計算の時間を記録する包み
struct Timed {
    inner: NexteraBert,
    times: Noted,
}

impl TextEncoder for Timed {
    fn encode(&mut self, sentence: &str) -> Result<Vec<f32>, TextUnusable> {
        let started = Instant::now();
        let result = self.inner.encode(sentence);
        let took = started.elapsed().as_secs_f64();
        let mut times = self.times.lock().unwrap_or_else(PoisonError::into_inner);
        times.sentences.push(took);
        result
    }
}

pub struct TextWork {
    session: SessionHandle,
    times: Noted,
}

impl TextWork {
    /// `turns` は、話者係と分け合う札。録音の始まりから付けておく（アプリと同じ）
    pub fn start(
        weights: PathBuf,
        words: PathBuf,
        id: &str,
        session: SessionHandle,
        turns: Arc<WorkTurns>,
    ) -> AnyResult<Self> {
        session.begin_text(TextNeeds {
            highlights: true,
            ..TextNeeds::ONLY_QUOTES
        })?;
        let times = Noted::default();
        let noted = times.clone();
        spawn_text_worker(
            session.clone(),
            id.to_owned(),
            TEXT_MODEL[0].sha256,
            Box::new(move || {
                let mut times = noted.lock().unwrap_or_else(PoisonError::into_inner);
                times.loads.push(Instant::now());
                drop(times);
                let inner = NexteraBert::load(&weights, &words).map_err(|e| e.to_string())?;
                Ok(Box::new(Timed {
                    inner,
                    times: noted.clone(),
                }))
            }),
            turns,
        )?;
        Ok(Self { session, times })
    }

    /// 今までに読んだ文の数。録音中は0のはず
    pub fn read_so_far(&self) -> usize {
        self.times
            .lock()
            .map_or(0, |times| times.sentences.len() + times.loads.len())
    }

    /// 選び終わるまで待ち、件数・時間・メモリを返す
    pub fn finish(self, while_recording: usize) -> AnyResult<Value> {
        let before = current_memory_mib();
        let mut most = before;
        let waited = Instant::now();
        while self.session.view()?.text_progress != TextProgress::Done {
            most = most.max(current_memory_mib());
            if waited.elapsed() > Duration::from_secs(1_800) {
                return Err("重要な発言の計算が30分たっても終わりません".into());
            }
            thread::sleep(LOOK_EVERY);
        }
        let ended = Instant::now();
        // 帰る係がモデルを手放すのを待ってから、残ったメモリを見る
        thread::sleep(Duration::from_secs(1));
        let times = self.times.lock().unwrap_or_else(PoisonError::into_inner);
        let started = times.loads.first().copied().unwrap_or(ended);
        Ok(json!({
            "workWhileRecording": while_recording,
            "modelLoads": times.loads.len(),
            "sentences": times.sentences.len(),
            "secondsPerSentence": spread(&times.sentences),
            "secondsFromModelLoadToDone": (ended - started).as_secs_f64(),
            "memoryMib": { "before": before, "most": most, "after": current_memory_mib() },
            "picked": self.session.view()?.highlights.len(),
        }))
    }
}
