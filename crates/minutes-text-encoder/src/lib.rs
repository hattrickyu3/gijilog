//! 文を数字の列にする部品（設計書 Phase 2 の 7.2節）。NexteraBERT v2 の日英版（一番小さいもの）を動かす。
//!
//! 約束：
//!   - 文も数字の列も、保存しない・通信しない・記録に出さない
//!   - 読むファイルは、公式が配る重み（`model.safetensors`）と語の表（`tokenizer.json`）だけ。
//!     計算の手順は、公式のコードから書き出したものを部品の中に持つ（`model/README.md`）

mod embedding;
mod model;
mod vocabulary;

pub use model::{NexteraBert, TextEncoderError, VECTOR_SIZE};
pub use vocabulary::Vocabulary;
