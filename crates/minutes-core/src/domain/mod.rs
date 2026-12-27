//! 議事録のデータと、変更してよい操作。ファイルにも時計にも触らない。

pub mod ai_writes;
pub mod fingerprint;
pub mod highlights;
pub mod quotes;
pub mod section_hint;
pub mod segment;
pub mod sentences;
pub mod session;
pub mod speakers;
pub mod summary;
pub mod time;
pub mod topics;
pub mod view;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// この版が知らない項目の置き場。捨てずに書き戻す（設計書 5.1）
pub type UnknownFields = serde_json::Map<String, serde_json::Value>;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DomainError {
    #[error("見つかりません：{0}")]
    NotFound(String),
    #[error("今の状態ではできません：{0}")]
    InvalidState(String),
    #[error("{0}")]
    InvalidInput(String),
}

const ULID_LENGTH: usize = 26;

fn is_ulid(raw: &str) -> bool {
    raw.len() == ULID_LENGTH
        && raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b.is_ascii_uppercase() && !b"ILOU".contains(&b)))
}

/// ID の型を作る。
///
/// 約束：いつでも ULID の形（26文字）。フォルダ名に使うため、記号や `..` が入る余地を残さない
macro_rules! ulid_type {
    ($($(#[$doc:meta])* $name:ident),+ $(,)?) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(raw: impl Into<String>) -> Result<Self, DomainError> {
                let raw = raw.into();
                if !is_ulid(&raw) {
                    return Err(DomainError::InvalidInput(format!(
                        "{} は26文字の ULID にしてください（受け取った長さ：{}）",
                        stringify!($name), raw.len()
                    )));
                }
                Ok(Self(raw))
            }
            pub fn as_str(&self) -> &str { &self.0 }
        }
        impl TryFrom<String> for $name {
            type Error = DomainError;
            fn try_from(raw: String) -> Result<Self, DomainError> { Self::new(raw) }
        }
        impl From<$name> for String {
            fn from(id: $name) -> String { id.0 }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&self.0) }
        }
    )+};
}

ulid_type!(
    /// 議事録
    SessionId,
    /// 音声の1本
    TrackId,
    /// 文字起こしの1行
    SegmentId,
    /// 授業
    CourseId,
    /// 一括修正（1B）
    RuleId,
    /// 辞書の1語（1B）
    EntryId,
    /// 区切り（1B）
    SectionId,
    /// 自分のメモ
    MemoId,
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_accepts_only_ulid_shape() {
        assert!(SessionId::new("01JFX0000000000000000000AB").is_ok());
        assert!(
            SessionId::new("01JFX0000000000000000000A").is_err(),
            "25文字"
        );
        assert!(
            SessionId::new("01JFX0000000000000000000ABC").is_err(),
            "27文字"
        );
        assert!(SessionId::new("../../../../../../../../ab").is_err());
        assert!(SessionId::new("01jfx0000000000000000000ab").is_err());
    }
}
