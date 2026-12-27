//! 保存先への書き出し。フォルダ名を決め、2つのファイルだけを残し、外での書き換えを潰さない。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::atomic::replace_file;
use super::audio::{sha256_bytes, sha256_file};
use super::{IoContext, StoreError};
use crate::domain::session::{ExportState, UNTITLED};
use crate::domain::time::LocalMinute;

pub const MARKDOWN_NAME: &str = "議事録.md";
pub const AUDIO_NAME: &str = "音声.wav";
const MARKDOWN_TEMP_NAME: &str = "議事録.md.tmp";
pub const MAX_FOLDER_TITLE_CHARS: usize = 60;

/// Windows がファイル名として受け付けない名前
const RESERVED_NAMES: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];

/// 題名を、フォルダ名に使える形にする（設計書 9.4）。
///
/// 約束：
///   - 返す文字列は1〜61文字で、使えない文字・制御文字を含まず、末尾が空白や点ではない
///   - 予約名（CON など）には前に `_` を付ける
pub fn folder_title(title: &str) -> String {
    let replaced: String = title
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || r#"\/:*?"<>|"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(MAX_FOLDER_TITLE_CHARS)
        .collect();
    let trimmed = replaced.trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    let name = if trimmed.is_empty() {
        UNTITLED
    } else {
        trimmed
    };
    if is_reserved(name) {
        format!("_{name}")
    } else {
        name.to_owned()
    }
}

fn is_reserved(name: &str) -> bool {
    // 「CON.txt」のように拡張子が付いていても予約名として扱われる
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let upper = stem.to_ascii_uppercase();
    if RESERVED_NAMES.contains(&upper.as_str()) {
        return true;
    }
    let mut chars = upper.chars();
    let prefix: String = chars.by_ref().take(3).collect();
    let number = chars.next();
    (prefix == "COM" || prefix == "LPT")
        && number.is_some_and(|c| "123456789¹²³".contains(c))
        && chars.next().is_none()
}

/// 例：`2026-12-24_1030_経営学入門 第12回`
pub fn folder_base_name(created_at: LocalMinute, title: &str) -> String {
    format!("{}_{}", created_at.for_folder_name(), folder_title(title))
}

/// 保存先に、この議事録のためのフォルダを新しく作る。同名があれば `_2`、`_3` を付ける。
///
/// 約束：
///   - 返すフォルダは今作ったもので、中は空。既にあるフォルダは使わない
///   - 作る前に、その場所を `before_create` に渡す。先に記録しておけば、作った直後に落ちても
///     忘れない（作れた場所は、最後に渡した場所と同じ）
pub fn create_session_folder(
    save_root: &Path,
    base_name: &str,
    before_create: &mut dyn FnMut(&Path),
) -> Result<PathBuf, StoreError> {
    let mut number = 1u32;
    loop {
        let name = match number {
            1 => base_name.to_owned(),
            n => format!("{base_name}_{n}"),
        };
        let folder = save_root.join(name);
        number += 1;
        if folder.exists() {
            continue;
        }
        before_create(&folder);
        match fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e).at("保存先のフォルダ作成", &folder),
        }
    }
}

/// 今ディスクにある議事録.md が、アプリの書いたものかどうか
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownOnDisk {
    Absent,
    /// アプリが書いた内容のまま。値はその SHA-256
    Ours(String),
    /// アプリの外で書き換えられている
    ChangedOutside,
}

/// 今ある議事録.md を、前に書いた値と比べる（P6）
pub fn inspect_markdown(folder: &Path, export: &ExportState) -> Result<MarkdownOnDisk, StoreError> {
    let path = folder.join(MARKDOWN_NAME);
    match path.try_exists() {
        Ok(false) => return Ok(MarkdownOnDisk::Absent),
        Ok(true) => {}
        Err(e) => return Err(e).at("議事録.md の確認", &path),
    }
    let actual = sha256_file(&path)?;
    let known = [&export.expected_md_sha256, &export.previous_md_sha256];
    if known.into_iter().flatten().any(|hash| *hash == actual) {
        Ok(MarkdownOnDisk::Ours(actual))
    } else {
        Ok(MarkdownOnDisk::ChangedOutside)
    }
}

/// これから `markdown` を書くための記録を作る。書く前に `session.json` へ保存すること。
///
/// 約束：`previous` には「今ディスクにある値」を入れる。続けて2回、書く前に落ちても、
/// 自分が書いたファイルを「外で変更された」と誤らない
pub fn plan_markdown_write(
    export: &ExportState,
    on_disk: &MarkdownOnDisk,
    markdown: &str,
) -> ExportState {
    ExportState {
        expected_md_sha256: Some(sha256_bytes(markdown.as_bytes())),
        previous_md_sha256: match on_disk {
            MarkdownOnDisk::Ours(hash) => Some(hash.clone()),
            _ => export.expected_md_sha256.clone(),
        },
        ..export.clone()
    }
}

/// 議事録.md を書く。`plan_markdown_write` の記録を保存した後に呼ぶ
pub fn write_markdown(folder: &Path, markdown: &str) -> Result<(), StoreError> {
    let path = folder.join(MARKDOWN_NAME);
    let temp = folder.join(MARKDOWN_TEMP_NAME);
    let result = replace_file(&path, &temp, markdown.as_bytes()).at("議事録.md の書き出し", &path);
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn com_and_lpt_need_a_number() {
        assert!(is_reserved("com1"));
        assert!(is_reserved("LPT9.log"));
        assert!(!is_reserved("COM"));
        assert!(!is_reserved("COM10"));
        assert!(!is_reserved("COMPANY"));
        assert!(!is_reserved("第1回"));
    }
}
