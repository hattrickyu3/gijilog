//! 議事録の一覧（`summary.json`、設計書 9.1）。
//!
//! `summary.json` は `session.json` の写し。毎回すべての議事録を読まずに一覧を出すためだけに使い、
//! 消えても壊れても `session.json` から作り直す。書くのは一覧を作る時だけ（書き手は1人のまま）。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use super::atomic::replace_file;
use super::session_repo::SessionRepo;
use super::{IoContext, StoreError};
use crate::domain::session::{AudioLocation, SessionDoc, SessionState};
use crate::domain::view::{session_summary, ExportStatus, SessionSummary};
use crate::domain::{CourseId, SessionId};

/// 前の起動でやり残したこと
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LeftWork {
    None,
    /// 録音か仕上げの途中で終わった。復旧（設計書 9.5）が要る
    Interrupted,
    /// 完了しているが、議事録.md の書き直しか、やり直しの聞き取りか、話者の整理が残っている
    Unwritten,
}

impl LeftWork {
    pub fn of(doc: &SessionDoc) -> Self {
        if doc.state() != SessionState::Ready {
            Self::Interrupted
        } else if doc.export().status == ExportStatus::Pending
            || doc.has_pending_recognition()
            || (doc.has_unsettled_speakers() && has_audio(doc))
        {
            Self::Unwritten
        } else {
            Self::None
        }
    }
}

/// 話者を分けるには音声が要る。無ければ、途中の番号のままにする
fn has_audio(doc: &SessionDoc) -> bool {
    *doc.track().location() != AudioLocation::Missing
}

/// 一覧の1件
#[derive(Debug)]
pub struct ListedSession {
    pub folder: PathBuf,
    /// 読めなかったら、その理由
    pub found: Result<(SessionSummary, LeftWork), StoreError>,
}

/// 写しを作った時の `session.json` の姿。今と同じなら、写しをそのまま使える
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stamp {
    bytes: u64,
    modified_ns: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SummaryFile {
    of: Stamp,
    left_work: LeftWork,
    summary: SessionSummary,
}

/// `sessions\` の下の議事録のフォルダ。名前が ID の形でないものは含めない
pub fn session_folders(sessions_folder: &Path) -> Result<Vec<PathBuf>, StoreError> {
    const ACTION: &str = "議事録の一覧の読み込み";
    let mut found = Vec::new();
    if !sessions_folder.exists() {
        return Ok(found);
    }
    for entry in fs::read_dir(sessions_folder).at(ACTION, sessions_folder)? {
        let path = entry.at(ACTION, sessions_folder)?.path();
        if session_name(&path).is_some() && path.is_dir() {
            found.push(path);
        }
    }
    found.sort();
    Ok(found)
}

/// フォルダの名前が議事録の ID なら、それを返す
pub fn session_name(folder: &Path) -> Option<&str> {
    let name = folder.file_name()?.to_str()?;
    SessionId::new(name).is_ok().then_some(name)
}

/// フォルダ1つ分の要約を読む。写しが古ければ作り直して残す。
///
/// 約束：動いている議事録（書き手がいるもの）には使わない。書いている途中を読まないため
pub fn list_session(
    folder: &Path,
    course_name: &dyn Fn(&CourseId) -> Option<String>,
) -> ListedSession {
    ListedSession {
        folder: folder.to_owned(),
        found: read_summary(folder, course_name),
    }
}

fn read_summary(
    folder: &Path,
    course_name: &dyn Fn(&CourseId) -> Option<String>,
) -> Result<(SessionSummary, LeftWork), StoreError> {
    let path = folder.join("summary.json");
    let stamp = stamp_of(folder);
    if let Some(copy) = stamp.as_ref().and_then(|now| fresh_copy(&path, now)) {
        return Ok((copy.summary, copy.left_work));
    }
    let doc = SessionRepo::new(folder).load()?.doc;
    let name = doc.course_id().and_then(course_name);
    let summary = session_summary(&doc, name.as_deref());
    let left_work = LeftWork::of(&doc);
    if let Some(of) = stamp {
        let copy = SummaryFile {
            of,
            left_work,
            summary: summary.clone(),
        };
        // 書けなくても、次にまた session.json から作ればよい
        if let Ok(bytes) = serde_json::to_vec(&copy) {
            let _ = replace_file(&path, &folder.join("summary.json.tmp"), &bytes);
        }
    }
    Ok((summary, left_work))
}

/// `.tmp` が残っている時は、そちらが新しいことがあるので写しを使わない（`None`）
fn stamp_of(folder: &Path) -> Option<Stamp> {
    if folder.join("session.json.tmp").exists() {
        return None;
    }
    let metadata = fs::metadata(folder.join("session.json")).ok()?;
    let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(Stamp {
        bytes: metadata.len(),
        modified_ns: u64::try_from(modified.as_nanos()).ok()?,
    })
}

fn fresh_copy(path: &Path, now: &Stamp) -> Option<SummaryFile> {
    let copy: SummaryFile = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    (copy.of == *now).then_some(copy)
}
