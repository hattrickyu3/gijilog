//! ぎじログと、AI の側が起動する中継ぎ（`gijilog-mcp.exe`）の間の、短い約束。
//!
//! 約束：
//!   - ポートを開かない。使うのは、この PC の中の名前付きパイプだけ
//!   - つなげるのは、同じ Windows 利用者のプログラムだけ。ほかの PC からは断る
//!   - 議事録の中身は知らない。道具の名前と引数を運び、返事の文をそのまま返す

#![cfg(windows)]

mod client;
mod server;
mod win;

use serde::{Deserialize, Serialize};

pub use client::{ask, AskError};
pub use server::{LinkServer, OpenError};
pub use win::new_pass;

/// 約束の版。やり取りの形を変えたら増やす。合わない中継ぎには、入れ直すよう返す
pub const LINK_VERSION: u32 = 1;
/// 同時につながれる数。5つ目からは、空くまで待つ
pub const MAX_CONNECTIONS: usize = 4;
/// 1つの頼みごとの大きさの上限（バイト）
pub const MAX_REQUEST_BYTES: usize = 256 * 1024;

/// 中継ぎから、アプリへの頼みごと。1行の JSON で送る
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkRequest {
    pub link_version: u32,
    /// 「つなぐ」を押した時に、アプリが作った合い札
    pub pass: String,
    pub tool: String,
    pub args: serde_json::Value,
}

/// アプリの返事。`text` は、そのまま AI に渡す文
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkReply {
    pub is_error: bool,
    pub text: String,
}

/// パイプの名前。利用者の番号（SID）を入れ、ほかの利用者のアプリと混ざらないようにする
pub fn pipe_name() -> std::io::Result<String> {
    // 開発ビルドだけ、ふだんのアプリとぶつからない別の名前にできる
    #[cfg(debug_assertions)]
    if let Ok(name) = std::env::var("MINUTES_TEST_PIPE") {
        return Ok(format!(r"\\.\pipe\gijilog-test-{name}"));
    }
    Ok(format!(r"\\.\pipe\gijilog-{}", win::current_user()?))
}
