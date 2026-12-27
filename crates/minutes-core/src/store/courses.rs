//! 授業の一覧（`courses.json`、設計書 5.2・9.1）。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::atomic::replace_file;
use super::{IoContext, StoreError};
use crate::domain::{CourseId, DomainError, UnknownFields};

pub const MAX_COURSE_CHARS: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Course {
    pub id: CourseId,
    pub name: String,
    pub created_at: String,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 授業名を整える。空なら授業なし。
///
/// 約束：返す名前は1〜100文字で、改行などの制御文字を含まない
pub fn normalize_course_name(raw: &str) -> Result<Option<String>, DomainError> {
    let name = raw.trim();
    if name.is_empty() {
        return Ok(None);
    }
    let count = name.chars().count();
    if count > MAX_COURSE_CHARS || name.chars().any(char::is_control) {
        return Err(DomainError::InvalidInput(format!(
            "授業名は{MAX_COURSE_CHARS}文字まで、改行なしにしてください（今は{count}文字）"
        )));
    }
    Ok(Some(name.to_owned()))
}

/// 約束：同じ名前の授業は1つだけ。読めない `courses.json` は上書きせず失敗を返す
#[derive(Debug, Clone)]
pub struct CourseStore {
    path: PathBuf,
}

impl CourseStore {
    pub fn new(data_folder: &Path) -> Self {
        Self {
            path: data_folder.join("courses.json"),
        }
    }

    pub fn list(&self) -> Result<Vec<Course>, StoreError> {
        match fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| StoreError::Invalid {
                path: self.path.clone(),
                why: e.to_string(),
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e).at("授業の一覧の読み込み", &self.path),
        }
    }

    pub fn name_of(&self, id: &CourseId) -> Option<String> {
        self.list()
            .ok()?
            .into_iter()
            .find(|course| course.id == *id)
            .map(|course| course.name)
    }

    /// 同じ名前の授業があればそれを、無ければ新しく足して返す。`name` は整えた後のもの
    pub fn find_or_add(
        &self,
        name: &str,
        new_id: CourseId,
        created_at: String,
    ) -> Result<Course, StoreError> {
        let mut courses = self.list()?;
        if let Some(found) = courses.iter().find(|course| course.name == name) {
            return Ok(found.clone());
        }
        let added = Course {
            id: new_id,
            name: name.to_owned(),
            created_at,
            unknown: UnknownFields::new(),
        };
        courses.push(added.clone());
        let bytes = serde_json::to_vec_pretty(&courses).map_err(|e| StoreError::Invalid {
            path: self.path.clone(),
            why: e.to_string(),
        })?;
        replace_file(&self.path, &self.path.with_extension("json.tmp"), &bytes)
            .at("授業の一覧の保存", &self.path)?;
        Ok(added)
    }
}
