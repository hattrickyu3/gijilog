//! `session.json` の読み書きと、形式の版の扱い。

use std::fs;
use std::path::{Path, PathBuf};

use super::atomic::{no_hook, rename_with_retry, RotatingFile, StageHook};
use super::{IoContext, StoreError};
use crate::domain::session::{SessionDoc, SCHEMA_VERSION};

/// 読み込んだ議事録
#[derive(Debug)]
pub struct LoadedSession {
    pub doc: SessionDoc,
    /// 新しい版のアプリで作られているので、書き換えてはいけない
    pub read_only: bool,
}

/// 議事録1件のフォルダ（`sessions\<ID>\`）の `session.json` を受け持つ
#[derive(Debug, Clone)]
pub struct SessionRepo {
    folder: PathBuf,
    file: RotatingFile,
}

enum Candidate {
    Readable(Box<LoadedSession>),
    Newer(u64),
    Unreadable,
}

impl SessionRepo {
    pub fn new(session_folder: &Path) -> Self {
        Self {
            folder: session_folder.to_owned(),
            file: RotatingFile {
                current: session_folder.join("session.json"),
                temp: session_folder.join("session.json.tmp"),
                previous: session_folder.join("session.prev.json"),
            },
        }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// 約束：
    ///   - `Ok` を返した時、内容はディスクまで届いている（P4）
    ///   - 呼んでよいのは、動いている議事録では `SessionActor` だけ、始まる前は `recovery` だけ。
    ///     ほかから呼ぶと「書き手は1人」が破れ、後から保存した方が相手の変更を消す
    pub fn save(&self, doc: &SessionDoc) -> Result<(), StoreError> {
        self.save_with_hook(doc, &mut no_hook)
    }

    /// `save` と同じ。各段で止める試験のための入口
    pub fn save_with_hook(&self, doc: &SessionDoc, hook: StageHook<'_>) -> Result<(), StoreError> {
        if doc.schema_version() > SCHEMA_VERSION {
            return Err(StoreError::NewerSchema {
                found: u64::from(doc.schema_version()),
            });
        }
        let bytes = serde_json::to_vec_pretty(doc).map_err(|e| StoreError::Invalid {
            path: self.file.current.clone(),
            why: e.to_string(),
        })?;
        self.keep_newer_temp()?;
        self.file
            .replace(&bytes, hook)
            .at("議事録の記録の保存", &self.file.current)
    }

    /// 異常終了で `.tmp` にだけ残った新しい版があれば、上書きする前に本物の名前へ移す。
    /// 移さずに書くと、書いている途中でもう一度落ちた時に、その版を失う
    fn keep_newer_temp(&self) -> Result<(), StoreError> {
        let rev_in = |path: &Path| match parse(&fs::read(path).ok()?) {
            Candidate::Readable(loaded) => Some(loaded.doc.rev()),
            _ => None,
        };
        if !self.file.temp.is_file() {
            return Ok(()); // ふだんはここで終わる
        }
        let Some(temp_rev) = rev_in(&self.file.temp) else {
            return Ok(());
        };
        if rev_in(&self.file.current).is_some_and(|current| current >= temp_rev) {
            return Ok(());
        }
        self.file
            .promote_temp()
            .at("議事録の記録の保存", &self.file.temp)
    }

    /// `session.json`・`.tmp`・`session.prev.json` のうち、正しく読める一番新しい版を返す。
    ///
    /// 約束：
    ///   - ファイルを変えない
    ///   - 新しさは番号（`rev`）で決める。停電で最後の改名だけが失われ、新しい版が `.tmp` に
    ///     残っていても、古い版に戻らない。同じ番号なら上の並びの順
    ///   - 新しい版のアプリの記録があれば、それを読み取り専用で返す。読めなければ `NewerSchema`
    ///     （壊れているとみなして古い版に戻すと、新しい版の内容を失うため）
    pub fn load(&self) -> Result<LoadedSession, StoreError> {
        const ACTION: &str = "議事録の記録の読み込み";
        let mut any_file = false;
        let mut best: Option<LoadedSession> = None;
        let mut spare_error = None;
        for path in self.candidates() {
            let bytes = match fs::read(path) {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                // 読めない理由が「無い」以外なら、古い版で上書きしないよう止める
                Err(e) if *path == self.file.current => return Err(e).at(ACTION, path),
                // 控えだけが読めない時は、本物が読めていれば続ける
                Err(e) => {
                    spare_error.get_or_insert((e, path));
                    continue;
                }
            };
            any_file = true;
            match parse(&bytes) {
                Candidate::Readable(loaded) => {
                    let age = |l: &LoadedSession| (l.read_only, l.doc.rev());
                    if best.as_ref().is_none_or(|best| age(&loaded) > age(best)) {
                        best = Some(*loaded);
                    }
                }
                Candidate::Newer(found) => return Err(StoreError::NewerSchema { found }),
                Candidate::Unreadable => {}
            }
        }
        if let Some(best) = best {
            return Ok(best);
        }
        if let Some((error, path)) = spare_error {
            return Err(error).at(ACTION, path);
        }
        if any_file {
            return Err(StoreError::Invalid {
                path: self.file.current.clone(),
                why: "どの版も読めません".into(),
            });
        }
        Err(StoreError::NoSession(self.folder.clone()))
    }

    /// 読めなかったファイルを消さずに `.broken` を付けて残す
    pub fn set_aside_broken_files(&self) -> Result<(), StoreError> {
        for path in self.candidates() {
            if path.exists() {
                let kept = unused_broken_name(path);
                rename_with_retry(path, &kept).at("壊れた記録の取り置き", path)?;
            }
        }
        Ok(())
    }

    fn candidates(&self) -> [&PathBuf; 3] {
        [&self.file.current, &self.file.temp, &self.file.previous]
    }
}

fn unused_broken_name(path: &Path) -> PathBuf {
    let base = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    (1u32..)
        .map(|n| match n {
            1 => path.with_file_name(format!("{base}.broken")),
            _ => path.with_file_name(format!("{base}.{n}.broken")),
        })
        .find(|candidate| !candidate.exists())
        .unwrap_or_else(|| path.with_file_name(format!("{base}.broken")))
}

fn parse(bytes: &[u8]) -> Candidate {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return Candidate::Unreadable;
    };
    let Some(version) = value
        .get("schemaVersion")
        .and_then(serde_json::Value::as_u64)
    else {
        return Candidate::Unreadable;
    };
    let is_newer = version > u64::from(SCHEMA_VERSION);
    let doc = serde_json::from_value::<SessionDoc>(value)
        .ok()
        .filter(|doc| doc.check_invariants().is_ok());
    match doc {
        Some(doc) => Candidate::Readable(Box::new(LoadedSession {
            doc,
            read_only: is_newer,
        })),
        None if is_newer => Candidate::Newer(version),
        None => Candidate::Unreadable,
    }
}
