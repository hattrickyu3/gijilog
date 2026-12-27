//! 議事録の中身（データ・区切り・保存）をまとめるクレート。
//!
//! 約束：
//!   - 画面（Tauri）・マイク・通信を知らない。依存に通信用の部品を入れない（tests/t01_no_network.rs）
//!   - 計算（domain / correction / speech / markdown）は値を返すだけ。ファイルに触るのは store だけ
//!   - 1つの議事録を変えられるのは actor だけ。認識係（engine::worker）も依頼を送る側

pub mod actor;
pub mod correction;
pub mod domain;
pub mod engine;
pub mod markdown;
pub mod ports;
pub mod recording;
pub mod service;
pub mod speech;
pub mod store;
pub mod summary;
