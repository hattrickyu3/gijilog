//! 人が直した前後の差から、一括修正と辞書の候補を作る（設計書 5.6「候補の作り方」）。
//!
//! 候補を作るだけで、当てることも登録することもしない。どちらも人が決める。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use similar::{capture_diff_slices, Algorithm, DiffTag};

use super::dictionary::is_alphanumeric;
use super::rules::{preview_with, Replacement};
use crate::domain::segment::Segment;
use crate::domain::session::SessionDoc;
use crate::domain::SegmentId;

/// 候補にする言葉の長さ（直す前）
const FROM_CHARS: std::ops::RangeInclusive<usize> = 2..=20;
/// 候補にする言葉の長さの上限（直した後）。辞書に登録できる長さと同じ
const MAX_TO_CHARS: usize = super::book::MAX_WORD_CHARS;

/// 「`from` を `to` に直した」という組
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WordChange {
    pub from: String,
    pub to: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Katakana,
    Kanji,
    Alphanumeric,
    Hiragana,
    Other,
}

fn kind_of(c: char) -> Kind {
    match c {
        'ァ'..='ヺ' | 'ー' | 'ｦ'..='ﾟ' => Kind::Katakana,
        '一'..='鿿' | '㐀'..='䶿' | '々' | '〆' => Kind::Kanji,
        'ぁ'..='ゖ' | 'ゝ' | 'ゞ' => Kind::Hiragana,
        _ if is_alphanumeric(c) => Kind::Alphanumeric,
        _ => Kind::Other,
    }
}

/// 差を広げてよい文字種か。ひらがなと記号は、言葉の切れ目とみなす
fn holds_word(kind: Kind) -> bool {
    matches!(kind, Kind::Katakana | Kind::Kanji | Kind::Alphanumeric)
}

/// 前と後の、対応する範囲（文字の番号）
#[derive(Clone, Copy)]
struct Hunk {
    before: (usize, usize),
    after: (usize, usize),
}

/// 直す前後の文から、言葉の置き換えを取り出す。
///
/// 約束：
///   - 差を、同じ文字種（カタカナ・漢字・英数字）が続く所まで広げる
///   - 次は返さない：直す前が1文字・21文字以上・ひらがなと記号だけ、直した後が空か記号だけ、
///     改行を含む、変えた文字が文の半分を超える（書き直しとみなす）
pub fn word_changes(before: &str, after: &str) -> Vec<WordChange> {
    let before: Vec<char> = before.chars().collect();
    let after: Vec<char> = after.chars().collect();
    let ops = capture_diff_slices(Algorithm::Myers, &before, &after);
    let hunks: Vec<Hunk> = ops
        .iter()
        .filter(|op| op.tag() != DiffTag::Equal)
        .map(|op| Hunk {
            before: (op.old_range().start, op.old_range().end),
            after: (op.new_range().start, op.new_range().end),
        })
        .collect();
    let removed: usize = hunks.iter().map(|h| h.before.1 - h.before.0).sum();
    let added: usize = hunks.iter().map(|h| h.after.1 - h.after.0).sum();
    if removed * 2 > before.len() || added * 2 > after.len() {
        return Vec::new();
    }

    let mut words: Vec<Hunk> = Vec::new();
    for hunk in hunks {
        let wide = widen(hunk, &before, &after);
        match words.last_mut() {
            Some(last) if wide.before.0 <= last.before.1 && wide.after.0 <= last.after.1 => {
                last.before.1 = last.before.1.max(wide.before.1);
                last.after.1 = last.after.1.max(wide.after.1);
            }
            _ => words.push(wide),
        }
    }
    let mut changes: Vec<WordChange> = Vec::new();
    for word in words {
        let from = &before[word.before.0..word.before.1];
        let to = &after[word.after.0..word.after.1];
        let change = WordChange {
            from: from.iter().collect(),
            to: to.iter().collect(),
        };
        if is_worth_offering(from, to) && !changes.contains(&change) {
            changes.push(change);
        }
    }
    changes
}

fn widen(hunk: Hunk, before: &[char], after: &[char]) -> Hunk {
    let Hunk {
        before: (mut b0, mut b1),
        after: (mut a0, mut a1),
    } = hunk;
    let kind = |chars: &[char], range: std::ops::Range<usize>, index: usize| {
        range.contains(&index).then(|| kind_of(chars[index]))
    };
    // 差の端の文字種。前と後で違うことがあるので、両方を見る
    let left = [kind(before, b0..b1, b0), kind(after, a0..a1, a0)];
    let right = [
        kind(before, b0..b1, b1.wrapping_sub(1)),
        kind(after, a0..a1, a1.wrapping_sub(1)),
    ];
    let continues = |edge: [Option<Kind>; 2], next: char| {
        let next = kind_of(next);
        holds_word(next) && edge.contains(&Some(next))
    };
    while b0 > 0 && a0 > 0 && before[b0 - 1] == after[a0 - 1] && continues(left, before[b0 - 1]) {
        (b0, a0) = (b0 - 1, a0 - 1);
    }
    while b1 < before.len()
        && a1 < after.len()
        && before[b1] == after[a1]
        && continues(right, before[b1])
    {
        (b1, a1) = (b1 + 1, a1 + 1);
    }
    Hunk {
        before: (b0, b1),
        after: (a0, a1),
    }
}

fn is_worth_offering(from: &[char], to: &[char]) -> bool {
    let has_word = |text: &[char]| text.iter().any(|c| holds_word(kind_of(*c)));
    let has_letter = |text: &[char]| text.iter().any(|c| kind_of(*c) != Kind::Other);
    FROM_CHARS.contains(&from.len())
        && (1..=MAX_TO_CHARS).contains(&to.len())
        && has_word(from)
        && has_letter(to)
        && !from.iter().chain(to).any(|c| c.is_control())
        && [from, to].iter().all(|text| !is_edged_by_space(text))
}

fn is_edged_by_space(text: &[char]) -> bool {
    [text.first(), text.last()]
        .iter()
        .any(|c| c.is_some_and(|c| c.is_whitespace()))
}

/// `before` から人の文字への、置き換えの組を取り出す。直していない行と、認識の文字が無い行は空
fn changes_from(before: Option<&str>, segment: &Segment) -> Vec<WordChange> {
    match (before, segment.human()) {
        (Some(before), Some(human)) => word_changes(before, human.text()),
        _ => Vec::new(),
    }
}

/// 「ほかの行も直しませんか」の提案
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct CorrectionSuggestion {
    pub from: String,
    pub to: String,
    /// まだ直していない行にある数。1以上
    pub open_hits: usize,
    /// 人が直した行に残っている数
    pub locked_hits: usize,
}

/// 直した1行から、一括修正の提案を作る。約束：未ロックの行に1件も当たらないものは返さない
pub fn suggest_for_line(doc: &SessionDoc, id: &SegmentId) -> Vec<CorrectionSuggestion> {
    let Some(segment) = doc.segment(id) else {
        return Vec::new();
    };
    let corrector = doc.corrector();
    // ほかの行で今見えている文字を直すので、辞書と一括修正を当てた後の文字と比べる
    changes_from(corrector.automatic_text(segment).as_deref(), segment)
        .into_iter()
        .filter_map(|WordChange { from, to }| {
            let replacement = Replacement::new(&from, &to, None).ok()?;
            let found = preview_with(&corrector, doc, &replacement);
            (!found.hits.is_empty()).then(|| CorrectionSuggestion {
                from,
                to,
                open_hits: found.open_places(),
                locked_hits: found.locked_places(),
            })
        })
        .collect()
}

/// 議事録全体で人が直した言葉と、それを直した行の数。多い順、同じ数なら文字の順。
///
/// 約束：認識の原文と比べる。辞書は原文に当てるので、次に同じ間違いが出た時に効く言葉になり、
/// この議事録に一括修正を当てても、候補は変わらない
pub fn changes_by_hand(doc: &SessionDoc) -> Vec<(WordChange, usize)> {
    let mut counts: BTreeMap<WordChange, usize> = BTreeMap::new();
    for segment in doc.segments().iter().filter(|s| s.is_locked()) {
        let machine = segment.machine().map(|m| m.text.as_str());
        for change in changes_from(machine, segment) {
            *counts.entry(change).or_default() += 1;
        }
    }
    let mut changes: Vec<_> = counts.into_iter().collect();
    changes.sort_by_key(|(_, lines)| std::cmp::Reverse(*lines));
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changes(before: &str, after: &str) -> Vec<(String, String)> {
        let found = word_changes(before, after);
        found.into_iter().map(|c| (c.from, c.to)).collect()
    }
    fn pair(from: &str, to: &str) -> Vec<(String, String)> {
        vec![(from.into(), to.into())]
    }

    #[test]
    fn a_difference_grows_to_the_whole_word() {
        assert_eq!(
            changes("次はハウスの話をします", "次はハースの話をします"),
            pair("ハウス", "ハース")
        );
        assert_eq!(
            changes("今日は経営額の話をします", "今日は経営学の話をします"),
            pair("経営額", "経営学")
        );
        assert_eq!(
            changes("これはハウスという部品です", "これはHaasという部品です"),
            pair("ハウス", "Haas")
        );
        assert_eq!(
            changes(
                "今日は品質管理バスだけ説明しました",
                "今日は品質管理バランスだけ説明しました"
            ),
            pair("バス", "バランス")
        );
    }

    #[test]
    fn two_words_in_one_line_are_two_changes_and_repeats_are_one() {
        assert_eq!(
            changes(
                "ハウスを使って経営額を学ぶという話でした",
                "Haasを使って経営学を学ぶという話でした"
            ),
            [pair("ハウス", "Haas"), pair("経営額", "経営学")].concat()
        );
        assert_eq!(
            changes(
                "ハウスは速い、だからハウスを使いましょう",
                "ハースは速い、だからハースを使いましょう"
            ),
            pair("ハウス", "ハース")
        );
    }

    #[test]
    fn what_is_not_a_word_is_not_offered() {
        for (why, before, after) in [
            ("同じ", "そのままの文です", "そのままの文です"),
            (
                "句読点だけ",
                "そうです、次に進みます",
                "そうです。次に進みます",
            ),
            (
                "ひらがなだけ",
                "それわ違うと思います",
                "それは違うと思います",
            ),
            (
                "直す前が1文字",
                "この本を木に掛けてください",
                "この本を気に掛けてください",
            ),
            (
                "足しただけ",
                "次の話をしていきます",
                "次の話を、しっかりしていきます",
            ),
            (
                "消しただけ",
                "次のハウスの話をしていきます",
                "次のの話をしていきます",
            ),
            ("書き直し", "ハウスです", "まったく別の文にしました"),
            ("空にした", "ハウスの話です", ""),
        ] {
            assert_eq!(changes(before, after), [], "{why}");
        }
    }

    #[test]
    fn length_and_half_limits() {
        let long = |n: usize| {
            format!(
                "{}という名前の部品を使うという話を今からしていきます",
                "ア".repeat(n)
            )
        };
        let after = "Haasという名前の部品を使うという話を今からしていきます";
        assert_eq!(changes(&long(20), after).len(), 1);
        assert_eq!(changes(&long(21), after), []);
        // 6文字のうち3文字（ちょうど半分）は候補、5文字のうち3文字は書き直し
        assert_eq!(
            changes("ハウスの話だ", "テレビの話だ"),
            pair("ハウス", "テレビ")
        );
        assert_eq!(changes("ハウスの話", "テレビの話"), []);
    }
}
