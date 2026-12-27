//! マイクとスリープ防止。OS に触る部分だけを受け持つ（設計書 4.1・6.2）。
//!
//! 約束：
//!   - 音はメモリの固定長の入れ物で渡すだけ。ファイルにも通信にも触らない
//!   - 選んだマイク以外は開かない

mod awake;
mod handoff;
mod wasapi;

pub use wasapi::SystemMicrophones;
