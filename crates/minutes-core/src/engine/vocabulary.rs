//! 聞き取りの横に置く単語帳（設計書 Phase 2 の 6章）。議事録の辞書の写しから作る。

use std::sync::Arc;

use crate::domain::session::DictionarySnapshot;
use crate::store::audio::sha256_bytes;

/// これより短い言葉は、聞き取りには使わない（空白を除いた文字の数）
pub use haas_core::boost::MIN_WORD_CHARS;

/// 1つの言葉：正しい表記と、かなの読み。
/// 誤りの例は持たない（間違いの方へ寄せてしまうため）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedWord {
    pub surface: String,
    pub readings: Vec<String>,
}

/// 認識係に渡す単語帳。
///
/// 約束：
///   - 言葉は1つ以上あり、同じ表記は1つにまとめてある
///   - 同じ辞書からは、いつも同じ `sha256` になる
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordList {
    words: Vec<ListedWord>,
    sha256: String,
}

impl WordList {
    /// 辞書の写しから作る。入るのは、オンで「聞き取りにも使う」言葉だけ。無ければ `None`
    pub fn from_dictionary(dictionary: &DictionarySnapshot) -> Option<Arc<Self>> {
        let mut words: Vec<ListedWord> = Vec::new();
        let chosen = |e: &&crate::domain::session::DictionaryEntry| e.enabled && e.for_listening;
        for entry in dictionary.entries.iter().filter(chosen) {
            // 全体と授業の両方に同じ表記があれば、読みを合わせる
            match words.iter_mut().find(|w| w.surface == entry.surface) {
                Some(word) => {
                    for reading in &entry.readings {
                        if !word.readings.contains(reading) {
                            word.readings.push(reading.clone());
                        }
                    }
                }
                None => words.push(ListedWord {
                    surface: entry.surface.clone(),
                    readings: entry.readings.clone(),
                }),
            }
        }
        if words.is_empty() {
            return None;
        }
        // 言葉には改行が入らないので、改行で区切れば一通りに決まる
        let written: Vec<String> = words
            .iter()
            .map(|w| format!("{}\n{}\n", w.surface, w.readings.join("\n")))
            .collect();
        Some(Arc::new(Self {
            sha256: sha256_bytes(written.join("\n").as_bytes()),
            words,
        }))
    }

    pub fn words(&self) -> &[ListedWord] {
        &self.words
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::session::{DictionaryEntry, Scope};
    use crate::domain::{CourseId, EntryId, UnknownFields};

    fn entry(surface: &str, reading: &str) -> DictionaryEntry {
        DictionaryEntry {
            id: EntryId::new("00000000000000000000000001").unwrap(),
            surface: surface.into(),
            readings: vec![reading.into()],
            variants: vec!["誤りの例".into()],
            scope: Scope::Global,
            enabled: true,
            for_listening: true,
            created_at: "2026-12-25T10:30:00+09:00".into(),
            unknown: UnknownFields::new(),
        }
    }
    fn list(entries: &[DictionaryEntry]) -> Option<Arc<WordList>> {
        WordList::from_dictionary(&DictionarySnapshot {
            taken_at: "2026-12-25T10:30:00+09:00".into(),
            entries: entries.to_vec(),
            unknown: UnknownFields::new(),
        })
    }

    #[test]
    fn only_words_that_are_on_and_for_listening_are_listed() {
        assert_eq!(list(&[]), None);
        let off = DictionaryEntry {
            enabled: false,
            ..entry("オフの言葉", "おふ")
        };
        let replace_only = DictionaryEntry {
            for_listening: false,
            ..entry("置き換えだけ", "おきかえ")
        };
        assert_eq!(list(&[off.clone(), replace_only.clone()]), None);
        let listed = list(&[off, entry("品質管理", "ひんしつかんり"), replace_only]).unwrap();
        let expected = ListedWord {
            surface: "品質管理".into(),
            readings: vec!["ひんしつかんり".into()],
        };
        assert_eq!(listed.words(), [expected], "誤りの例は入らない");
    }

    #[test]
    fn the_same_spelling_is_one_word_and_the_mark_follows_the_words() {
        let in_course = DictionaryEntry {
            scope: Scope::Course {
                id: CourseId::new("00000000000000000000000009").unwrap(),
            },
            ..entry("講演", "コウエン")
        };
        let both = list(&[entry("講演", "こうえん"), in_course]).unwrap();
        assert_eq!(both.words().len(), 1);
        assert_eq!(both.words()[0].readings, ["こうえん", "コウエン"]);
        let one = list(&[entry("講演", "こうえん")]).unwrap();
        assert_eq!(
            one.sha256(),
            list(&[entry("講演", "こうえん")]).unwrap().sha256()
        );
        assert_ne!(one.sha256(), both.sha256());
    }
}
