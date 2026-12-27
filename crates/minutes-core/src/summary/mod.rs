//! つないだ AI とやり取りする文字の組み立てと、届いた要約の確かめ方。
//!
//! 約束：ここは値を返すだけ。通信もファイルの読み書きもしない（P1）

pub mod incoming;
pub mod models;
pub mod passage;
pub mod search;
