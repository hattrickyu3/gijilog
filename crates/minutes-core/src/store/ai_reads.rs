//! つないだ AI が議事録を読んだ記録（`ai-reads.jsonl`、設計書 MCP の 5.4節）。1行が1回。
//!
//! 議事録（`session.json`）には書かない。読まれただけで、議事録の変更の番号を進めないため。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::atomic::replace_file;
use super::{IoContext, StoreError};

pub const MAX_READS: usize = 1_000;

/// 1回ぶんの記録。題名・本文・探した言葉を入れる項目は作らない
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiRead {
    pub at: String,
    /// 相手の名前。利用者が押したボタンの名前で、相手の自称ではない
    pub peer: String,
    pub tool: String,
    /// 渡した議事録
    pub ids: Vec<String>,
    /// 渡した文字数
    pub chars: usize,
}

/// 約束：
///   - `add` が成功を返した時、記録はディスクまで届いている
///   - 古い順に並び、1,000行まで。超えた分は古い方から消す
///   - 読めない行は飛ばす（1行が壊れても、ほかの記録は見える）
#[derive(Debug)]
pub struct AiReadLog {
    path: PathBuf,
}

impl AiReadLog {
    pub fn new(data_folder: &Path) -> Self {
        Self {
            path: data_folder.join("ai-reads.jsonl"),
        }
    }

    pub fn list(&self) -> Result<Vec<AiRead>, StoreError> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e).at("AI が読んだ記録の読み込み", &self.path),
        };
        let lines = bytes.split(|b| *b == b'\n');
        Ok(lines
            .filter_map(|line| serde_json::from_slice(line).ok())
            .collect())
    }

    pub fn add(&self, read: AiRead) -> Result<(), StoreError> {
        let mut reads = self.list()?;
        reads.push(read);
        let extra = reads.len().saturating_sub(MAX_READS);
        self.save(&reads[extra..])
    }

    /// 消した議事録を記録から外す。その議事録だけの行は、行ごと消す
    pub fn forget(&self, id: &str) -> Result<(), StoreError> {
        let mut reads = self.list()?;
        let is_about = |read: &AiRead| read.ids.iter().any(|i| i == id);
        if !reads.iter().any(is_about) {
            return Ok(());
        }
        reads.retain(|read| !(is_about(read) && read.ids.len() == 1));
        for read in &mut reads {
            read.ids.retain(|i| i != id);
        }
        self.save(&reads)
    }

    fn save(&self, reads: &[AiRead]) -> Result<(), StoreError> {
        let mut bytes = Vec::new();
        for read in reads {
            serde_json::to_writer(&mut bytes, read).map_err(|e| StoreError::Invalid {
                path: self.path.clone(),
                why: e.to_string(),
            })?;
            bytes.push(b'\n');
        }
        replace_file(&self.path, &self.path.with_extension("jsonl.tmp"), &bytes)
            .at("AI が読んだ記録の保存", &self.path)
    }
}
