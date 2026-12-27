//! 置換辞書の当て方（設計書 5.6「辞書の当て方」）。

use std::collections::HashMap;

use aho_corasick::AhoCorasick;

use crate::domain::session::{DictionaryEntry, Scope};

/// 登録した語を、正しい表記に置き換える道具。
///
/// 約束：
///   - 原文を左から1回だけ見て、当たる中で最も長い語を選ぶ。置き換えた後の文字は見直さない
///   - 読みは、ひらがなとカタカナを同じとみなす。誤りの例は完全に一致した時だけ
///   - 語の端が英数字なら、その外側も英数字の所には当てない（`ai` は `email` に当たらない）
///   - もう正しい表記になっている所は変えない（`田中→田中さん` は「田中さん」を変えない）
///   - 同じ語が授業の辞書と全体の辞書にあれば、授業の辞書を使う
pub struct DictionaryMatcher<'a> {
    exact: Patterns<'a>,
    kana: Patterns<'a>,
}

struct Patterns<'a> {
    /// 語が1つも無い時は `None`
    finder: Option<AhoCorasick>,
    surfaces: Vec<&'a str>,
}

/// 同じ語が2つの置き換え先を持つ時に、どちらを使うか。大きい方を使う
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Strength {
    /// 正しい表記を、そのまま守るだけ
    Protect,
    Global,
    Course,
}

struct Found<'a> {
    start: usize,
    end: usize,
    surface: &'a str,
}

impl<'a> DictionaryMatcher<'a> {
    pub fn new(entries: &'a [DictionaryEntry]) -> Self {
        let mut exact = HashMap::new();
        let mut kana = HashMap::new();
        for entry in entries.iter().filter(|e| e.enabled) {
            let surface = entry.surface.as_str();
            let strength = match entry.scope {
                Scope::Global => Strength::Global,
                Scope::Course { .. } => Strength::Course,
            };
            put(&mut exact, surface.to_owned(), Strength::Protect, surface);
            for variant in &entry.variants {
                put(&mut exact, variant.clone(), strength, surface);
            }
            for reading in &entry.readings {
                put(&mut kana, to_katakana(reading), strength, surface);
            }
        }
        Self {
            exact: Patterns::new(exact),
            kana: Patterns::new(kana),
        }
    }

    pub fn apply(&self, text: &str) -> String {
        let mut found = self.exact.find(text);
        // ひらがなとカタカナは UTF-8 で同じ長さなので、位置は原文と一致する
        found.extend(self.kana.find(&to_katakana(text)));
        found.retain(|f| stands_alone(text, f.start, f.end));
        // 左から、同じ所なら長い順。長さも同じなら、並べ替えの前の順（誤りの例が読みより先）
        found.sort_by_key(|f| (f.start, std::cmp::Reverse(f.end)));
        let mut out = String::with_capacity(text.len());
        let mut done = 0;
        for f in found {
            if f.start >= done {
                out.push_str(&text[done..f.start]);
                out.push_str(f.surface);
                done = f.end;
            }
        }
        out.push_str(&text[done..]);
        out
    }
}

fn put<'a>(
    words: &mut HashMap<String, (Strength, &'a str)>,
    word: String,
    strength: Strength,
    surface: &'a str,
) {
    if word.is_empty() {
        return;
    }
    let kept = words.entry(word).or_insert((strength, surface));
    if strength > kept.0 {
        *kept = (strength, surface);
    }
}

impl<'a> Patterns<'a> {
    fn new(words: HashMap<String, (Strength, &'a str)>) -> Self {
        let (words, surfaces): (Vec<String>, Vec<&str>) = words
            .into_iter()
            .map(|(word, (_, surface))| (word, surface))
            .unzip();
        Self {
            // 作れないのは語の合計が数GBになる時だけ。登録の長さに上限があるので起きない
            finder: (!words.is_empty())
                .then(|| AhoCorasick::new(&words).ok())
                .flatten(),
            surfaces,
        }
    }

    /// 重なりも含めて、当たる所をすべて返す
    fn find(&self, text: &str) -> Vec<Found<'a>> {
        let Some(finder) = &self.finder else {
            return Vec::new();
        };
        finder
            .find_overlapping_iter(text)
            .map(|hit| Found {
                start: hit.start(),
                end: hit.end(),
                surface: self.surfaces[hit.pattern().as_usize()],
            })
            .collect()
    }
}

/// ひらがなをカタカナにそろえる。ほかの文字は変えない
pub fn to_katakana(text: &str) -> String {
    const GAP: u32 = 'ア' as u32 - 'あ' as u32;
    text.chars()
        .map(|c| match c {
            'ぁ'..='ゖ' => char::from_u32(c as u32 + GAP).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// 半角・全角の英数字か
pub fn is_alphanumeric(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '０'..='９' | 'Ａ'..='Ｚ' | 'ａ'..='ｚ')
}

/// 英数字の語の途中を切り取っていないか
fn stands_alone(text: &str, start: usize, end: usize) -> bool {
    let cuts_word = |outside: Option<char>, inside: Option<char>| {
        outside.is_some_and(is_alphanumeric) && inside.is_some_and(is_alphanumeric)
    };
    let word = &text[start..end];
    !cuts_word(text[..start].chars().next_back(), word.chars().next())
        && !cuts_word(text[end..].chars().next(), word.chars().next_back())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{CourseId, EntryId, UnknownFields};

    fn entry(surface: &str, readings: &[&str], variants: &[&str]) -> DictionaryEntry {
        let own = |words: &[&str]| words.iter().map(|w| (*w).to_owned()).collect();
        DictionaryEntry {
            id: EntryId::new("00000000000000000000000001").unwrap(),
            surface: surface.into(),
            readings: own(readings),
            variants: own(variants),
            scope: Scope::Global,
            enabled: true,
            for_listening: true,
            created_at: "2026-12-24T10:30:00+09:00".into(),
            unknown: UnknownFields::new(),
        }
    }
    fn apply(entries: &[DictionaryEntry], text: &str) -> String {
        DictionaryMatcher::new(entries).apply(text)
    }

    #[test]
    fn readings_ignore_the_kind_of_kana_but_variants_do_not() {
        let words = [entry("Haas", &["ハース"], &["ハウス"])];
        assert_eq!(
            apply(&words, "ハースとはーすとハウスとはうす"),
            "HaasとHaasとHaasとはうす"
        );
        assert_eq!(apply(&words, ""), "");
        assert_eq!(apply(&[], "ハース"), "ハース");
        assert_eq!(to_katakana("ぁゖーア漢a"), "ァヶーア漢a");
    }

    #[test]
    fn the_longest_word_wins_and_the_result_is_not_read_again() {
        let words = [
            entry("品質管理バランス", &[], &["品質管理バス"]),
            entry("避難", &[], &["回避"]),
            entry("回避", &[], &["避難"]),
        ];
        assert_eq!(apply(&words, "品質管理バスの話"), "品質管理バランスの話");
    }

    #[test]
    fn a_word_inside_an_english_word_is_left_alone() {
        let words = [entry("AI", &[], &["ai"]), entry("AIDS", &[], &["aids"])];
        assert_eq!(
            apply(&words, "aiとemailとai。aidsとｘai"),
            "AIとemailとAI。AIDSとｘai"
        );
        // 長い語が途中で切れる時は、短い語に当て直さない（どちらも単語の途中）
        assert_eq!(apply(&words, "aidsx"), "aidsx");
    }

    #[test]
    fn text_that_is_already_right_does_not_grow() {
        let words = [entry("田中さん", &[], &["田中"])];
        assert_eq!(apply(&words, "田中と田中さん"), "田中さんと田中さん");
        let words = [entry("お田中", &[], &["田中"])];
        assert_eq!(apply(&words, "お田中と田中"), "お田中とお田中");
    }

    #[test]
    fn off_is_off_and_the_course_beats_the_whole() {
        let mut off = entry("Haas", &["ハース"], &[]);
        off.enabled = false;
        assert_eq!(apply(&[off], "ハース"), "ハース");
        let everywhere = entry("公園", &["コウエン"], &[]);
        let mut in_course = entry("講演", &["こうえん"], &[]);
        in_course.scope = Scope::Course {
            id: CourseId::new("00000000000000000000000009").unwrap(),
        };
        for order in [
            [everywhere.clone(), in_course.clone()],
            [in_course, everywhere],
        ] {
            assert_eq!(apply(&order, "コウエン"), "講演");
        }
    }
}
