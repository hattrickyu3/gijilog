//! 途中で落ちても壊れない書き込み。

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

/// 改名がウイルス対策ソフト等に妨げられた時に、待ってからやり直す間隔（3回まで）
const RENAME_RETRY_WAITS: [Duration; 3] = [
    Duration::from_millis(50),
    Duration::from_millis(150),
    Duration::from_millis(400),
];

/// 書き込みの各段。テストがここで止めて、読める版が残ることを確かめる
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteStage {
    /// 一時ファイルを半分まで書いた
    HalfWritten,
    /// 一時ファイルを書き終え、ディスクに確定した
    TempSynced,
    /// 今までのファイルを「1つ前」に改名した
    PreviousKept,
    /// 一時ファイルを本物の名前に改名した
    Committed,
}

/// 各段の直後に呼ばれる。`Err` を返すとそこで中断する
pub type StageHook<'a> = &'a mut dyn FnMut(WriteStage) -> io::Result<()>;

pub fn no_hook(_: WriteStage) -> io::Result<()> {
    Ok(())
}

/// 3世代のファイルの場所
#[derive(Debug, Clone)]
pub struct RotatingFile {
    pub current: PathBuf,
    pub temp: PathBuf,
    pub previous: PathBuf,
}

impl RotatingFile {
    /// 一時名で書いてから入れ替え、今までの版を1つ残す（設計書 9.3）。
    ///
    /// 約束：
    ///   - 成功を返した時、`current` に新しい中身がディスクまで届いている
    ///   - どの段で落ちても、`current`・`temp`・`previous` のどれかに、正しく読める版が
    ///     必ず1つある（それまでに一度でも保存に成功していれば）
    ///   - 失敗を返す時は `temp` を消す。「保存できなかった」と伝えた中身が、
    ///     次に開いた時に出てこないようにするため
    pub fn replace(&self, bytes: &[u8], hook: StageHook<'_>) -> io::Result<()> {
        // 試験が途中で止めた時は、本当に落ちた時と同じ姿を残す
        let mut is_stopped = false;
        let result = self.replace_in_steps(bytes, &mut |stage| {
            let answer = hook(stage);
            is_stopped |= answer.is_err();
            answer
        });
        if result.is_err() && !is_stopped {
            let _ = fs::remove_file(&self.temp);
        }
        result
    }

    /// 前の異常終了で `temp` に残った版を、`current` にする。今の `current` は1つ前になる
    pub fn promote_temp(&self) -> io::Result<()> {
        if self.current.exists() {
            rename_with_retry(&self.current, &self.previous)?;
        }
        rename_with_retry(&self.temp, &self.current)
    }

    fn replace_in_steps(&self, bytes: &[u8], hook: StageHook<'_>) -> io::Result<()> {
        write_synced(&self.temp, bytes, hook)?;
        if self.current.exists() {
            rename_with_retry(&self.current, &self.previous)?;
        }
        hook(WriteStage::PreviousKept)?;
        if let Err(error) = rename_with_retry(&self.temp, &self.current) {
            // 「変更前のまま」に戻してから失敗を返す。戻せなくても previous は読める
            let _ = fs::rename(&self.previous, &self.current);
            return Err(error);
        }
        hook(WriteStage::Committed)
    }
}

/// 一時名で書いてから入れ替える。今までの版は残さない。
///
/// 約束：成功を返した時、`path` に新しい中身がディスクまで届いている。途中で落ちても `path` は壊れない
pub fn replace_file(path: &Path, temp: &Path, bytes: &[u8]) -> io::Result<()> {
    write_synced(temp, bytes, &mut no_hook)?;
    rename_with_retry(temp, path)
}

fn write_synced(path: &Path, bytes: &[u8], hook: StageHook<'_>) -> io::Result<()> {
    let (first, second) = bytes.split_at(bytes.len() / 2);
    let mut file = File::create(path)?;
    file.write_all(first)?;
    hook(WriteStage::HalfWritten)?;
    file.write_all(second)?;
    file.sync_all()?;
    drop(file);
    hook(WriteStage::TempSynced)
}

/// 改名する。行き先があれば置き換える。妨げられたら3回までやり直す
pub fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    let mut result = fs::rename(from, to);
    for wait in RENAME_RETRY_WAITS {
        if result.is_ok() {
            break;
        }
        thread::sleep(wait);
        result = fs::rename(from, to);
    }
    result
}
