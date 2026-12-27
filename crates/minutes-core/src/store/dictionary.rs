//! 利用者の辞書の置き場（`dictionary.json`、設計書 9.1）。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::atomic::replace_file;
use super::{IoContext, StoreError};
use crate::correction::book::{DictionaryBook, DICTIONARY_SCHEMA_VERSION};

/// 約束：読めない、または新しい版のアプリが書いた `dictionary.json` は、上書きせずに失敗を返す
#[derive(Debug, Clone)]
pub struct DictionaryStore {
    path: PathBuf,
}

impl DictionaryStore {
    pub fn new(data_folder: &Path) -> Self {
        Self {
            path: data_folder.join("dictionary.json"),
        }
    }

    /// 無ければ空の辞書
    pub fn load(&self) -> Result<DictionaryBook, StoreError> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(DictionaryBook::default()),
            Err(e) => return Err(e).at("辞書の読み込み", &self.path),
        };
        // 新しい版は形が違うことがあるので、中身より先に番号だけを見る
        let raw: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| self.broken(&e))?;
        let version = raw["schemaVersion"].as_u64().unwrap_or(0);
        if version > u64::from(DICTIONARY_SCHEMA_VERSION) {
            return Err(StoreError::NewerDictionary { found: version });
        }
        serde_json::from_value(raw).map_err(|e| self.broken(&e))
    }

    /// 成功を返した時、ディスクまで届いている
    pub fn save(&self, book: &DictionaryBook) -> Result<(), StoreError> {
        let bytes = serde_json::to_vec_pretty(book).map_err(|e| self.broken(&e))?;
        replace_file(&self.path, &self.path.with_extension("json.tmp"), &bytes)
            .at("辞書の保存", &self.path)
    }

    fn broken(&self, error: &serde_json::Error) -> StoreError {
        StoreError::Invalid {
            path: self.path.clone(),
            why: error.to_string(),
        }
    }
}
