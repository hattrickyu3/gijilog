//! マイク試験：音量だけを見る。音はどこにも書かない（設計書 7.3 の `mic_test_start`）。

use std::io;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Instant;

use super::level::loudness;
use super::mic::{MicError, MicInput, MicPiece};
use super::recorder::RecorderTimings;
use crate::ports::{CoreEvent, EventSink, Severity};

/// 動いているマイク試験。`stop` で終わる
pub struct RunningMicTest {
    stop: Sender<()>,
    thread: JoinHandle<()>,
}

impl RunningMicTest {
    pub fn stop(self) {
        drop(self.stop);
        let _ = self.thread.join();
    }
}

/// 約束：音はファイルに書かず、画面へも渡さない。出すのは `sessionId` が null の音量だけ
pub fn start_mic_test(
    mut input: Box<dyn MicInput>,
    events: Arc<dyn EventSink>,
    timings: &RecorderTimings,
) -> io::Result<RunningMicTest> {
    let (stop, stopped) = mpsc::channel::<()>();
    let (every, stalled_after) = (timings.level_every, timings.stalled_after);
    let thread = thread::Builder::new()
        .name("minutes-mic-test".into())
        .spawn(move || {
            let mut last_audio = Instant::now();
            while stopped.recv_timeout(every) == Err(RecvTimeoutError::Timeout) {
                match recent_loudness(input.as_mut()) {
                    Ok(Some(level)) => {
                        last_audio = Instant::now();
                        events.emit(CoreEvent::RecordingLevel {
                            session_id: None,
                            level,
                            in_speech: false,
                            elapsed_ms: 0,
                        });
                    }
                    Ok(None) if last_audio.elapsed() < stalled_after => {}
                    lost => {
                        let error = lost.err().unwrap_or(MicError::NotFound).to_app_error();
                        events.emit(CoreEvent::alert(error, Severity::Warning, None));
                        break;
                    }
                }
            }
            input.stop();
        })?;
    Ok(RunningMicTest { stop, thread })
}

/// 前に見てから今までの音量。何も届いていなければ `None`
fn recent_loudness(input: &mut dyn MicInput) -> Result<Option<f32>, MicError> {
    let mut level: Option<f32> = None;
    while let Some(piece) = input.read()? {
        if let MicPiece::Audio(samples) = piece {
            level = Some(level.unwrap_or(0.0).max(loudness(&samples)));
        }
    }
    Ok(level)
}
