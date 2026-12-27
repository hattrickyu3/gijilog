//! 話題の区切りの候補（設計書 5.7・10.3、Phase 2 の 7.3節）。方式は2つ。
//!
//! - 間と言い回し：行の間の長さと言い回しから、その場で計算する。軽いので保存しない
//! - 話題：録音を止めた後に、文を読む係が見つけた変わり目を記録しておき、それを出す
//!
//! どちらも候補で、人が認めるまで区切りではない。人の答えは、どちらの方式でも同じ所に残る
//! （認めたら区切り、断ったら「ここでは出さない」という位置）。

use serde::{Deserialize, Serialize};

use super::fingerprint::fingerprint;
use super::segment::EditEffect;
use super::session::SessionDoc;
use super::time::{samples_to_ms, SAMPLE_RATE};
use super::topics::TURN_METHOD_VERSION;
use super::{DomainError, UnknownFields};

/// 話し声の無い間がこれ以上なら候補（仮の値）
const LONG_QUIET: u64 = 3 * SAMPLE_RATE;
/// 候補どうし、候補と区切り、録音の始まりとの間を、これ以上あける（仮の値）
const APART: u64 = 120 * SAMPLE_RATE;
/// 言い回しがある行は、間がこれだけ長いのと同じ強さとみなす（仮の値）
const PHRASE_WORTH: u64 = 3 * SAMPLE_RATE;

/// 文の頭の、意味を持たない言葉。読み飛ばす
const FILLERS: [&str; 13] = [
    "えーと",
    "えっと",
    "えー",
    "あのー",
    "あの",
    "まあ",
    "はい",
    "ま",
    "で",
    "じゃあ",
    "、",
    "。",
    " ",
];
/// 話題が変わる時によく使う言い回し
const PHRASES: [&str; 14] = [
    "次に",
    "次は",
    "続いて",
    "それでは",
    "では、",
    "では次",
    "さて",
    "話は変わ",
    "話を変え",
    "話を戻",
    "本題に",
    "最後に",
    "改めて",
    "ちょっと脱線",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum SectionHintReason {
    /// 話し声の無い間が長い
    Quiet,
    /// 話題を変える言い回しで始まる
    Phrase,
    /// 前と後ろで、話の中身が離れている
    Topic,
}

/// 区切りの候補の選び方。人が設定で選ぶ
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum SectionMethod {
    /// 話の中身の変わり目。文を読むモデルが要る。まだ見つけていない議事録では「間と言い回し」を出す
    #[default]
    Topic,
    /// 間と言い回し
    Pauses,
}

/// 文を読む係が見つけた、話題の変わり目の記録。端末の中の計算だけが書く
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopicTurns {
    /// 変わり目の位置。どれも行の始まりで、時刻の順
    pub at_samples: Vec<u64>,
    pub model_sha256: String,
    pub method_version: u32,
    /// もとにした行の並びの指紋（`SessionDoc::heard_lines_hash`）
    pub lines_hash: String,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 区切りの候補。行の始まりに置く
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SectionHint {
    pub at_sample: u64,
    /// 直前の話し声からの間（サンプル数）
    pub quiet: u64,
    pub reason: SectionHintReason,
}

impl SectionHint {
    pub fn quiet_ms(&self) -> u64 {
        samples_to_ms(self.quiet)
    }
}

/// 人に見せる候補。時刻の順。
///
/// 約束：
///   - 同じ議事録と方式なら、いつ計算しても同じ。1つに答えても、ほかの候補の場所は変わらない
///   - 話題の変わり目がまだ記録されていなければ、間と言い回しの候補を出す
///   - もう区切りがある所の近くと、人が「要らない」と答えた所は出さない
pub fn section_hints(doc: &SessionDoc, method: SectionMethod) -> Vec<SectionHint> {
    let mut hints = match (method, doc.topic_turns()) {
        (SectionMethod::Topic, Some(turns)) => topic_hints(turns),
        _ => strongest_apart(all_hints(doc)),
    };
    hints.retain(|hint| {
        !doc.declined_sections().contains(&hint.at_sample)
            && doc
                .sections()
                .iter()
                .all(|s| s.at_sample.abs_diff(hint.at_sample) >= APART)
    });
    hints
}

fn topic_hints(turns: &TopicTurns) -> Vec<SectionHint> {
    let hint = |at: &u64| SectionHint {
        at_sample: *at,
        quiet: 0,
        reason: SectionHintReason::Topic,
    };
    turns.at_samples.iter().map(hint).collect()
}

fn all_hints(doc: &SessionDoc) -> Vec<SectionHint> {
    let corrector = doc.corrector();
    let mut last_end = None;
    let mut hints = Vec::new();
    for segment in doc.segments() {
        // 文字の無い行（話し声なし、人が消した行）は、間の一部とみなす
        let Some(text) = corrector.shown_text(segment).filter(|t| !t.is_empty()) else {
            continue;
        };
        let range = segment.range();
        if let Some(last_end) = last_end {
            let quiet = range.start().saturating_sub(last_end);
            let has_phrase = starts_a_topic(&text);
            if has_phrase || quiet >= LONG_QUIET {
                hints.push(SectionHint {
                    at_sample: range.start(),
                    quiet,
                    reason: if has_phrase {
                        SectionHintReason::Phrase
                    } else {
                        SectionHintReason::Quiet
                    },
                });
            }
        }
        last_end = Some(range.end());
    }
    hints
}

/// 強い順に、近すぎるものを除いて選ぶ
fn strongest_apart(mut hints: Vec<SectionHint>) -> Vec<SectionHint> {
    let strength = |hint: &SectionHint| {
        let phrase = match hint.reason {
            SectionHintReason::Phrase => PHRASE_WORTH,
            SectionHintReason::Quiet | SectionHintReason::Topic => 0,
        };
        hint.quiet + phrase
    };
    hints.sort_by_key(|hint| (std::cmp::Reverse(strength(hint)), hint.at_sample));
    let mut chosen: Vec<SectionHint> = Vec::new();
    for hint in hints {
        let is_apart = |c: &SectionHint| c.at_sample.abs_diff(hint.at_sample) >= APART;
        if hint.at_sample >= APART && chosen.iter().all(is_apart) {
            chosen.push(hint);
        }
    }
    chosen.sort_by_key(|hint| hint.at_sample);
    chosen
}

fn starts_a_topic(text: &str) -> bool {
    let mut rest = text;
    loop {
        if PHRASES.iter().any(|phrase| rest.starts_with(phrase)) {
            return true;
        }
        match FILLERS.iter().find_map(|filler| rest.strip_prefix(filler)) {
            Some(after) => rest = after,
            None => return false,
        }
    }
}

impl SessionDoc {
    /// 聞き取れた行の並びの指紋。
    ///
    /// 人が文字を直しても変わらない。直している間に、候補の場所が動かないようにするため
    pub fn heard_lines_hash(&self) -> String {
        let heard = self.segments().iter().filter(|line| {
            let machine = line.machine();
            machine.is_some_and(|machine| !machine.text.is_empty())
        });
        let places: Vec<(&str, String)> = heard
            .map(|line| (line.id().as_str(), line.range().start().to_string()))
            .collect();
        fingerprint(places.iter().flat_map(|(id, start)| [*id, start.as_str()]))
    }

    /// 話題の変わり目が、今の行の並びと選び方で見つけたものか
    pub fn has_fresh_topic_turns(&self) -> bool {
        self.topic_turns().is_some_and(|turns| {
            turns.method_version == TURN_METHOD_VERSION
                && turns.lines_hash == self.heard_lines_hash()
        })
    }

    /// 端末の中で見つけた変わり目を受け取る。
    ///
    /// 約束：
    ///   - 本文・区切り・人の答えには触れない
    ///   - 計算の間に行の並びが変わっていたら、何も変えずに断る
    ///   - 行の始まりでない位置か、時刻の順でない並びが混ざっていたら、全部を断る
    pub fn apply_topic_turns(&mut self, turns: TopicTurns) -> Result<EditEffect, DomainError> {
        self.require_ready()?;
        if turns.lines_hash != self.heard_lines_hash() {
            return Err(DomainError::InvalidState(
                "計算の間に、行の並びが変わりました".into(),
            ));
        }
        let is_line_start = |at: &u64| self.segments().iter().any(|s| s.range().start() == *at);
        let is_in_order = turns.at_samples.windows(2).all(|pair| pair[0] < pair[1]);
        if !is_in_order || !turns.at_samples.iter().all(is_line_start) {
            return Err(DomainError::InvalidInput(
                "行の始まりでない所が、話題の変わり目に混ざっています".into(),
            ));
        }
        if self.topic_turns() == Some(&turns) {
            return Ok(EditEffect::Unchanged);
        }
        self.replace_topic_turns(turns);
        Ok(EditEffect::Changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topic_phrases_are_found_behind_fillers() {
        for yes in [
            "次に、品質管理について",
            "えー、それでは始めます",
            "えっと、ちょっと脱線しますね",
            "はい、では次の資料です",
        ] {
            assert!(starts_a_topic(yes), "{yes}");
        }
        for no in [
            "",
            "えー、",
            "その次に出てくる",
            "これが最後に残る",
            "マーケットの話",
        ] {
            assert!(!starts_a_topic(no), "{no}");
        }
    }

    #[test]
    fn the_strongest_ones_are_kept_apart() {
        let hint = |seconds: u64, quiet: u64, reason| SectionHint {
            at_sample: seconds * SAMPLE_RATE,
            quiet: quiet * SAMPLE_RATE,
            reason,
        };
        let (quiet, phrase) = (SectionHintReason::Quiet, SectionHintReason::Phrase);
        let chosen = strongest_apart(vec![
            hint(119, 60, quiet),
            hint(120, 4, quiet),
            hint(239, 5, quiet),
            hint(240, 0, phrase),
            hint(359, 3, quiet),
        ]);
        let at: Vec<u64> = chosen.iter().map(|h| h.at_sample / SAMPLE_RATE).collect();
        // 239秒が一番強い。120秒と240秒はそこから近すぎ、119秒は録音の始まりに近すぎる
        assert_eq!(at, [239, 359]);
    }
}
