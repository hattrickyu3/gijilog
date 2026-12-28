//! ファイルの読み書き。議事録のデータがディスクに触るのはここだけ。

pub mod ai_reads;
pub mod atomic;
pub mod audio;
pub mod audio_file;
pub mod courses;
pub mod data_home;
pub mod dictionary;
pub mod export;
pub mod models;
pub mod recovery;
pub mod save_root;
pub mod session_list;
pub mod session_repo;
pub mod settings;

use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("{action}に失敗しました（{}）：{source}", path.display())]
    Io {
        action: &'static str,
        path: PathBuf,
        source: io::Error,
    },
    #[error("ファイルの中身が正しくありません（{}）：{why}", path.display())]
    Invalid { path: PathBuf, why: String },
    #[error(
        "この議事録は新しい版のアプリで作られています（形式 {found}）。アプリを新しくしてください"
    )]
    NewerSchema { found: u64 },
    #[error("辞書は新しい版のアプリで作られています（形式 {found}）。アプリを新しくしてください")]
    NewerDictionary { found: u64 },
    #[error("議事録の記録が見つかりません（{}）", .0.display())]
    NoSession(PathBuf),
    #[error("書いた音声を読み直したら中身が違いました（{}）。保存先のディスクを確かめてください", .0.display())]
    VerifyFailed(PathBuf),
    #[error("保存先が決まっていないか、使えません。設定で保存先を選び直してください")]
    NoSaveRoot,
    #[error("前に書き出したフォルダが見つかりません（{}）。つなぎ直すか、今の保存先に新しく書き出してください", .0.display())]
    ExportFolderGone(PathBuf),
    #[error("モデルがありません（{}）", .0.display())]
    NoModel(PathBuf),
    #[error("公開されているモデルと中身が違います（{}）。壊れているか、別のファイルです", .0.display())]
    WrongModel(PathBuf),
}

/// `io::Error` に「何をしようとして、どのファイルで」を付ける
pub(crate) trait IoContext<T> {
    fn at(self, action: &'static str, path: &Path) -> Result<T, StoreError>;
}

impl<T> IoContext<T> for io::Result<T> {
    fn at(self, action: &'static str, path: &Path) -> Result<T, StoreError> {
        self.map_err(|source| StoreError::Io {
            action,
            path: path.to_owned(),
            source,
        })
    }
}
