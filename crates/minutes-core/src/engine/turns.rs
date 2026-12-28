//! 裏の計算の順番。話者係（`voices`）と文を読む係（`texts`）が分け合う。
//!
//! たとえると、1つしかない作業机の札。札を持った係だけが計算し、録音中は録音の係に机を譲る。

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

#[derive(Default)]
struct TurnState {
    /// 録音中の議事録。ほかの議事録の計算は、切れ目で待つ
    recording: Option<String>,
    /// 録音の後や起動の後に、計算を進めている議事録
    background: Option<String>,
    is_busy: bool,
    is_closed: bool,
}

/// 裏の計算の順番を決める札。アプリに1つだけ作り、全部の係で分け合う。
///
/// 約束：
///   - 計算中の係は、いつも1つ以下
///   - 録音中は、その録音の係だけが進む。途中だった計算があっても、録音の係を待たせない
#[derive(Default)]
pub struct WorkTurns {
    state: Mutex<TurnState>,
    changed: Condvar,
}

/// 計算してよい札。捨てると、次の係へ渡る
pub(super) struct Turn<'a>(&'a WorkTurns);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.change(|state| state.is_busy = false);
    }
}

impl TurnState {
    fn lets_in(&self, session_id: &str) -> bool {
        let is_mine = |slot: &Option<String>| slot.as_deref().is_none_or(|id| id == session_id);
        !self.is_busy
            && match &self.recording {
                Some(recording) => recording == session_id,
                None => is_mine(&self.background),
            }
    }
}

impl WorkTurns {
    fn state(&self) -> MutexGuard<'_, TurnState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, change: impl FnOnce(&mut TurnState)) {
        change(&mut self.state());
        self.changed.notify_all();
    }

    /// 録音中の議事録を伝える。録音が終わったら `None`
    pub fn set_recording(&self, session_id: Option<&str>) {
        self.change(|state| state.recording = session_id.map(str::to_owned));
    }

    pub(super) fn is_recording(&self) -> bool {
        self.state().recording.is_some()
    }

    /// アプリを終える。待っている係を全部帰す
    pub fn close(&self) {
        self.change(|state| state.is_closed = true);
    }

    /// 順番が来るまで待つ。アプリが終わる時は `None`
    pub(super) fn wait(&self, session_id: &str) -> Option<Turn<'_>> {
        let mut state = self.state();
        while !state.is_closed && !state.lets_in(session_id) {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if state.is_closed {
            return None;
        }
        // 1つの議事録を終えてから次へ移る。計算の途中の物を、いくつもの議事録ぶん溜めないため
        if state.recording.is_none() {
            state.background = Some(session_id.to_owned());
        }
        state.is_busy = true;
        Some(Turn(self))
    }

    /// この議事録の計算を終えた
    pub(super) fn leave(&self, session_id: &str) {
        self.change(|state| {
            if state.background.as_deref() == Some(session_id) {
                state.background = None;
            }
        });
    }
}

#[cfg(windows)]
pub(super) fn lower_priority() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };
    // 安全：今のスレッドの優先度を下げるだけ。失敗しても普通の優先度のまま動く
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
}

#[cfg(unix)]
pub(super) fn lower_priority() {
    /// Android が「裏の仕事」に使う値（THREAD_PRIORITY_BACKGROUND）
    const BACKGROUND: i32 = 10;
    // 安全：今のスレッドの優先度を下げるだけ。失敗しても普通の優先度のまま動く
    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, BACKGROUND) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_recording_goes_ahead_of_the_work_in_progress() {
        let turns = WorkTurns::default();
        drop(turns.wait("前").unwrap());
        // 「前」はまだ続きがあるが、録音が始まったら譲る
        turns.set_recording(Some("今"));
        assert!(!turns.state().lets_in("前"));
        drop(turns.wait("今").unwrap());
        // 録音が終わったら、途中だった方から続ける
        turns.set_recording(None);
        assert!(turns.state().lets_in("前"));
        assert!(!turns.state().lets_in("今"));
        turns.leave("前");
        assert!(turns.state().lets_in("今"));
    }

    #[test]
    fn only_one_works_at_a_time_and_closing_sends_everyone_home() {
        let turns = WorkTurns::default();
        let turn = turns.wait("前").unwrap();
        assert!(!turns.state().lets_in("前"));
        drop(turn);
        assert!(turns.state().lets_in("前"));
        turns.close();
        assert!(turns.wait("前").is_none());
    }
}
