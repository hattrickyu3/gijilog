//! 辞書と一括修正。認識の文字から、表示する文字を計算する（設計書 5.4・5.6）。
//!
//! 約束：
//!   - 値を返すだけ。認識の欄にも人の欄にも書かない（P2）
//!   - 人の欄がある行には、何も当てない
//!   - 毎回、認識の原文から計算する。同じ置換が重なって文字が増えることはない

pub mod book;
pub mod dictionary;
pub mod rules;
pub mod suggest;

use crate::domain::segment::Segment;
use crate::domain::session::{CorrectionRule, DictionarySnapshot};
use dictionary::DictionaryMatcher;

/// 辞書と一括修正を、何行にも続けて当てるための道具。
/// 辞書の下ごしらえに時間がかかるので、1行ごとに作らずに使い回す
pub struct Corrector<'a> {
    dictionary: DictionaryMatcher<'a>,
    rules: &'a [CorrectionRule],
}

impl<'a> Corrector<'a> {
    pub fn new(dictionary: &'a DictionarySnapshot, rules: &'a [CorrectionRule]) -> Self {
        Self {
            dictionary: DictionaryMatcher::new(&dictionary.entries),
            rules,
        }
    }

    /// 画面と議事録.md に出す文字。人の欄があれば、それをそのまま返す
    pub fn shown_text(&self, segment: &Segment) -> Option<String> {
        match segment.human() {
            Some(human) => Some(human.text().to_owned()),
            None => self.automatic_text(segment),
        }
    }

    /// 人の欄が無かったとしたら出ていた文字：認識の原文 → 辞書 → 一括修正（作った順）
    pub fn automatic_text(&self, segment: &Segment) -> Option<String> {
        let machine = segment.machine()?;
        let text = self.dictionary.apply(&machine.text);
        Some(
            self.rules
                .iter()
                .filter(|rule| rules::reaches(rule, segment))
                .fold(text, |text, rule| {
                    rules::replace_places(&text, &rule.from, &rule.to).text
                }),
        )
    }
}
