//! 録音中の自動スリープを止める。

/// 呼んだスレッドにだけ効く。画面が消えるのは止めない
#[cfg(windows)]
pub fn keep_awake(on: bool) {
    use windows_sys::Win32::System::Power::{
        SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
    };
    let state = if on {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    // 安全：引数は決められた値の組み合わせだけで、メモリには触らない。
    // 失敗しても録音はできるので、結果は見ない
    unsafe { SetThreadExecutionState(state) };
}

#[cfg(not(windows))]
pub fn keep_awake(_: bool) {}
