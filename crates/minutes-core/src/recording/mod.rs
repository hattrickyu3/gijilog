//! 録音の流れ（設計書 4.3 の「音声係」、6章）。
//!
//! 約束：マイクそのものには触らない。`mic::Microphones` の差し込み口を通して音を受け取るので、
//! マイクの無い所でも身代わりで試せる。

pub mod intake;
pub mod level;
pub mod mic;
pub mod mic_test;
pub mod recorder;
