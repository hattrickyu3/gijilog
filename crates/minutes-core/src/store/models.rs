//! アプリ内のモデルの置き場。照合に合ったものだけを使う。

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use super::atomic::rename_with_retry;
use super::audio::{sha256_file, to_hex};
use super::{IoContext, StoreError};
use crate::engine::catalog::{KnownFile, KnownModel, SPEAKER_MODEL, TEXT_MODEL};

/// 途中のファイルの名前に付ける印
const DOWNLOADING: &str = "downloading";
const IMPORTING: &str = "importing";

/// モデルのファイルの様子
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelFile {
    Absent,
    /// 大きさか中身が、公開されているものと違う
    Invalid,
    /// 大きさは合っている。中身は `verified_path` が確かめる
    Present,
}

/// ファイルの大きさと更新日時。これが同じなら、中身の照合をやり直さない
type Stamp = (u64, Option<SystemTime>);

/// 約束：`verified_path` が返すのは、SHA-256 が一覧の値と一致したファイルだけ
pub struct ModelStore {
    folder: PathBuf,
    known: &'static [KnownModel],
    checked: Mutex<HashMap<&'static str, (Stamp, bool)>>,
}

impl ModelStore {
    pub fn new(folder: &Path, known: &'static [KnownModel]) -> Self {
        Self {
            folder: folder.to_owned(),
            known,
            checked: Mutex::default(),
        }
    }

    pub fn known(&self) -> &'static [KnownModel] {
        self.known
    }

    /// 中身は読まずに分かる範囲で答える。前に照合して違っていたものは `Invalid`
    pub fn look(&self, model: &KnownFile) -> ModelFile {
        let Some(stamp) = stamp_of(&self.path_of(model)) else {
            return ModelFile::Absent;
        };
        let known_bad = matches!(self.last_check(model), Some((last, false)) if last == stamp);
        if stamp.0 != model.bytes || known_bad {
            ModelFile::Invalid
        } else {
            ModelFile::Present
        }
    }

    /// 照合に合ったファイルの場所。無ければ `NoModel`、違えば `WrongModel`。
    /// 初めての時は全部読むので1秒ほどかかる
    pub fn verified_path(&self, model: &KnownFile) -> Result<PathBuf, StoreError> {
        let path = self.path_of(model);
        let stamp = stamp_of(&path).ok_or_else(|| StoreError::NoModel(path.clone()))?;
        let is_good = match self.last_check(model) {
            Some((last, is_good)) if last == stamp => is_good,
            _ => {
                let is_good = stamp.0 == model.bytes && sha256_file(&path)? == model.sha256;
                self.remember(model, stamp, is_good);
                is_good
            }
        };
        if is_good {
            Ok(path)
        } else {
            Err(StoreError::WrongModel(path))
        }
    }

    /// 手元のファイルを写して取り込む。
    ///
    /// 約束：照合に合わなければ何も変えずに `WrongModel` を返す。元のファイルには触らない
    pub fn import(&self, model: &KnownFile, source: &Path) -> Result<(), StoreError> {
        const ACTION: &str = "モデルの取り込み";
        let bytes = fs::metadata(source).at(ACTION, source)?.len();
        if bytes != model.bytes {
            return Err(StoreError::WrongModel(source.to_owned()));
        }
        fs::create_dir_all(&self.folder).at(ACTION, &self.folder)?;
        let dest = self.path_of(model);
        let temp = self.temp_of(model, IMPORTING);
        let result = copy_and_hash(source, &temp).and_then(|sha256| {
            if sha256 != model.sha256 {
                return Err(StoreError::WrongModel(source.to_owned()));
            }
            rename_with_retry(&temp, &dest).at(ACTION, &dest)
        });
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        } else if let Some(stamp) = stamp_of(&dest) {
            self.remember(model, stamp, true);
        }
        result
    }

    /// 取得したファイルを一時的に置く場所。置き場が無ければ作る
    pub fn download_place(&self, model: &KnownFile) -> Result<PathBuf, StoreError> {
        fs::create_dir_all(&self.folder).at("モデルの取得", &self.folder)?;
        Ok(self.temp_of(model, DOWNLOADING))
    }

    /// 取得し終えたファイルを照合し、合えば本物の名前にする。
    ///
    /// 約束：照合に合わなければ `WrongModel` を返し、取得したファイルは消す。今までのモデルは変えない
    pub fn adopt_download(&self, model: &KnownFile) -> Result<(), StoreError> {
        const ACTION: &str = "モデルの取得";
        let temp = self.temp_of(model, DOWNLOADING);
        let dest = self.path_of(model);
        let result = sha256_file(&temp).and_then(|sha256| {
            if sha256 != model.sha256 {
                return Err(StoreError::WrongModel(temp.clone()));
            }
            rename_with_retry(&temp, &dest).at(ACTION, &dest)
        });
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        } else if let Some(stamp) = stamp_of(&dest) {
            self.remember(model, stamp, true);
        }
        result
    }

    /// 前の起動で途中のまま残った、取得・取り込みの一時ファイルを消す
    pub fn remove_leftovers(&self) {
        let known = self.known.iter().map(KnownModel::file);
        for file in known.chain([SPEAKER_MODEL]).chain(TEXT_MODEL) {
            for suffix in [DOWNLOADING, IMPORTING] {
                let _ = fs::remove_file(self.temp_of(&file, suffix));
            }
        }
    }

    fn temp_of(&self, model: &KnownFile, suffix: &str) -> PathBuf {
        self.folder.join(format!("{}.{suffix}", model.file_name))
    }

    fn path_of(&self, model: &KnownFile) -> PathBuf {
        self.folder.join(model.file_name)
    }

    fn last_check(&self, model: &KnownFile) -> Option<(Stamp, bool)> {
        let checked = self.checked.lock().unwrap_or_else(PoisonError::into_inner);
        checked.get(model.file_name).copied()
    }

    fn remember(&self, model: &KnownFile, stamp: Stamp, is_good: bool) {
        self.checked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(model.file_name, (stamp, is_good));
    }
}

fn stamp_of(path: &Path) -> Option<Stamp> {
    let metadata = fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
    Some((metadata.len(), metadata.modified().ok()))
}

fn copy_and_hash(source: &Path, dest: &Path) -> Result<String, StoreError> {
    const ACTION: &str = "モデルの取り込み";
    let mut input = File::open(source).at(ACTION, source)?;
    let mut output = File::create(dest).at(ACTION, dest)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let count = input.read(&mut buffer).at(ACTION, source)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
        output.write_all(&buffer[..count]).at(ACTION, dest)?;
    }
    output.sync_all().at(ACTION, dest)?;
    Ok(to_hex(&hasher.finalize()))
}
