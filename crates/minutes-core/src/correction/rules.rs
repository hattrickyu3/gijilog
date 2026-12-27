//! 一括修正（検索と置換）の当て方と、当てる前の下見（設計書 5.6「一括修正の当て方」）。

use serde::Serialize;

use super::Corrector;
use crate::domain::segment::Segment;
use crate::domain::session::{CorrectionRule, SessionDoc};
use crate::domain::time::{samples_to_ms, SampleRange};
use crate::domain::DomainError;

pub const MAX_RULE_CHARS: usize = 100;

/// 一括修正の中身。
///
/// 約束（いつでも）：`from` は1〜100文字、`to` は0〜100文字、どちらも改行などを含まず、同じ文字ではない
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replacement {
    from: String,
    to: String,
    /// 当てる範囲。`None` なら全体（録音中なら、これから届く行にも当たる）
    span: Option<SampleRange>,
}

impl Replacement {
    pub fn new(from: &str, to: &str, span: Option<SampleRange>) -> Result<Self, DomainError> {
        let refuse = |why: String| Err(DomainError::InvalidInput(why));
        if from.is_empty() {
            return refuse("直す前の言葉を入れてください".into());
        }
        if from == to {
            return refuse("直す前と直した後が同じです".into());
        }
        for text in [from, to] {
            let count = text.chars().count();
            if count > MAX_RULE_CHARS || text.chars().any(char::is_control) {
                return refuse(format!(
                    "一括修正の言葉は{MAX_RULE_CHARS}文字まで、改行なしにしてください（今は{count}文字）"
                ));
            }
        }
        Ok(Self {
            from: from.to_owned(),
            to: to.to_owned(),
            span,
        })
    }
    pub fn from(&self) -> &str {
        &self.from
    }
    pub fn to(&self) -> &str {
        &self.to
    }
    pub fn span(&self) -> Option<SampleRange> {
        self.span
    }
}

pub struct Replaced {
    pub text: String,
    /// 置き換えた所の数
    pub places: usize,
}

/// `from` を左から順に `to` へ置き換える。
///
/// 約束：もう `to` になっている所は数えず、変えない（`田中→田中さん` は「田中さん」を変えない）
pub fn replace_places(text: &str, from: &str, to: &str) -> Replaced {
    let guards_result = to.contains(from);
    let mut out = String::with_capacity(text.len());
    let mut places = 0;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let step = if guards_result && rest.starts_with(to) {
            out.push_str(to);
            to.len()
        } else if rest.starts_with(from) {
            out.push_str(to);
            places += 1;
            from.len()
        } else {
            out.push(c);
            c.len_utf8()
        };
        rest = &rest[step..];
    }
    Replaced { text: out, places }
}

fn is_in(span: Option<SampleRange>, segment: &Segment) -> bool {
    let start = segment.range().start();
    span.is_none_or(|span| span.start() <= start && start < span.end())
}

/// この行に当ててよい修正か。人の欄がある行は、呼ぶ前に除いてある
pub fn reaches(rule: &CorrectionRule, segment: &Segment) -> bool {
    is_in(rule.span, segment) && !rule.excluded.contains(segment.id())
}

/// 変わる行
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct CorrectionHit {
    pub segment_id: String,
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub start_ms: u64,
    pub before: String,
    pub after: String,
    /// この行の中で置き換わる所の数
    pub places: usize,
}

/// 同じ言葉があるが、人が直した行なので変えない所
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct LockedHit {
    pub segment_id: String,
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub start_ms: u64,
    pub places: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct CorrectionPreview {
    pub hits: Vec<CorrectionHit>,
    pub locked: Vec<LockedHit>,
}

impl CorrectionPreview {
    pub fn open_places(&self) -> usize {
        self.hits.iter().map(|hit| hit.places).sum()
    }
    pub fn locked_places(&self) -> usize {
        self.locked.iter().map(|hit| hit.places).sum()
    }
}

/// 当てたらどうなるかを、当てずに調べる。
///
/// 約束：議事録を変えない。`hits` は、すぐ後に当てた時に変わる行・変わった後の文字と一致する
pub fn preview(doc: &SessionDoc, replacement: &Replacement) -> CorrectionPreview {
    preview_with(&doc.corrector(), doc, replacement)
}

/// 下ごしらえの済んだ `corrector` で、`preview` と同じことをする
pub(super) fn preview_with(
    corrector: &Corrector<'_>,
    doc: &SessionDoc,
    replacement: &Replacement,
) -> CorrectionPreview {
    let mut found = CorrectionPreview::default();
    for segment in doc.segments() {
        if !is_in(replacement.span, segment) {
            continue;
        }
        let Some(before) = corrector.shown_text(segment) else {
            continue;
        };
        let Replaced { text, places } = replace_places(&before, &replacement.from, &replacement.to);
        if places == 0 {
            continue;
        }
        let segment_id = segment.id().to_string();
        let start_ms = samples_to_ms(segment.range().start());
        if segment.is_locked() {
            found.locked.push(LockedHit {
                segment_id,
                start_ms,
                places,
            });
        } else {
            found.hits.push(CorrectionHit {
                segment_id,
                start_ms,
                before,
                after: text,
                places,
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn replaced(text: &str, from: &str, to: &str) -> (String, usize) {
        let done = replace_places(text, from, to);
        (done.text, done.places)
    }

    #[test]
    fn replaces_every_place_once_from_the_left() {
        assert_eq!(
            replaced("ハウスとハウス", "ハウス", "Haas"),
            ("HaasとHaas".into(), 2)
        );
        assert_eq!(replaced("あああ", "ああ", "い"), ("いあ".into(), 1));
        assert_eq!(
            replaced("ab", "a", "ba"),
            ("bab".into(), 1),
            "後の文字は見直さない"
        );
        assert_eq!(replaced("えー、次", "えー、", ""), ("次".into(), 1));
        assert_eq!(replaced("無い", "ハウス", "Haas"), ("無い".into(), 0));
    }

    #[test]
    fn a_place_that_is_already_right_is_not_counted() {
        assert_eq!(
            replaced("田中と田中さん", "田中", "田中さん"),
            ("田中さんと田中さん".into(), 1)
        );
        assert_eq!(replaced("お田中", "田中", "お田中"), ("お田中".into(), 0));
    }

    #[test]
    fn word_limits() {
        let max = "あ".repeat(MAX_RULE_CHARS);
        let make = |from: &str, to: &str| Replacement::new(from, to, None).is_ok();
        assert!(make("あ", "") && make(&max, "い") && make("い", &max));
        assert!(!make("", "い") && !make("い", "い"));
        assert!(!make(&format!("{max}あ"), "い") && !make("い", &format!("{max}あ")));
        assert!(!make("一\n二", "い") && !make("い", "一\n二"));
    }
}
