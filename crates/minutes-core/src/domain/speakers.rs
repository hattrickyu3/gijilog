//! 話者分別のデータと、番号の付け方（設計書 Phase 2 の 5章）。ファイルにも音にも触らない。
//!
//! P2 と同じ形で、自動の欄（`AutoSpeakers`）と人の欄（`SpeakerName`）を分けて持つ。
//! 自動の欄を書く関数は、人の欄を引数にも戻り値にも持たない。
//! つないだ AI が付けた名前は、人の欄と同じ形で、別の欄に持つ。

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use super::segment::Segment;
use super::time::SampleRange;
use super::{SegmentId, UnknownFields};

/// まとめ方・しきい値・番号の付け方の版。決まりを変えたら増やす
pub const SPEAKER_METHOD_VERSION: u32 = 1;
/// 「確か」な行がこの数だけあるまとまりにだけ、番号を付ける（設計書 5.3節）
pub const ROWS_FOR_A_NUMBER: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpeakerStage {
    /// 途中。番号は付け替わることがある
    Provisional,
    /// 停止後の整理が済んだ
    Settled,
}

/// 番号の付いた行1つ
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeakerTurn {
    pub range: SampleRange,
    /// 1から始まる番号
    pub speaker: u32,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 自動の欄。いつでも音声から作り直せる
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoSpeakers {
    pub stage: SpeakerStage,
    pub model_sha256: String,
    pub method_version: u32,
    pub turns: Vec<SpeakerTurn>,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// まとまりに付けた名前1つ。人の欄と、AI の欄で使う
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeakerName {
    pub name: String,
    /// 名前を付けた時に、そのまとまりにいた行。番号は作り直すと変わるので、行で覚える
    pub evidence: Vec<SegmentId>,
    pub edited_at: String,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 聞いた行1つ。`voices` は窓ごとの（まとまり, 確かか）。話し声が足りない行は空
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeardRow {
    pub range: SampleRange,
    pub voices: Vec<(usize, bool)>,
}

impl HeardRow {
    /// 行のまとまり。窓が全部同じまとまりで、全部「確か」な時だけ決まる
    fn group(&self) -> Option<usize> {
        let (first, _) = *self.voices.first()?;
        let is_sure = |(group, is_sure): &(usize, bool)| *group == first && *is_sure;
        self.voices.iter().all(is_sure).then_some(first)
    }
}

/// 行に番号を付ける。
///
/// 約束：
///   - 番号は、最初に話した順に1から、抜けなく付く。同じまとまりは同じ番号
///   - 窓が割れた行・「確か」でない行・行の数が足りないまとまりには付かない（返す中に入らない）
///   - 渡す順と、まとまりの番号の付け方が違っても、答えは変わらない
pub fn number_rows(rows: &[HeardRow]) -> Vec<SpeakerTurn> {
    let mut grouped: Vec<(SampleRange, usize)> = rows
        .iter()
        .filter_map(|row| row.group().map(|group| (row.range, group)))
        .collect();
    grouped.sort_by_key(|(range, _)| range.start());
    let mut row_counts: HashMap<usize, usize> = HashMap::new();
    for (_, group) in &grouped {
        *row_counts.entry(*group).or_default() += 1;
    }
    let mut numbers: HashMap<usize, u32> = HashMap::new();
    grouped
        .into_iter()
        .filter(|(_, group)| row_counts[group] >= ROWS_FOR_A_NUMBER)
        .map(|(range, group)| {
            let next = numbers.len() as u32 + 1;
            SpeakerTurn {
                range,
                speaker: *numbers.entry(group).or_insert(next),
                unknown: UnknownFields::new(),
            }
        })
        .collect()
}

/// 行に出す話者が、どこから来たか
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum SpeakerSource {
    /// その行に人が付けた
    Line,
    /// 同じ番号の行ぜんぶに、人かつないだ AI が名前を付けた
    Named,
    /// 声の似かたで自動で分けた番号
    Auto,
}

/// 行に出す話者
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownSpeaker {
    /// 出す文字。同じ文字なら同じ人として扱う
    pub label: String,
    pub source: SpeakerSource,
}

/// 番号と名前の対応を計算した表。何行も続けて見る時は、使い回す。
///
/// 約束（いつでも成り立つこと）：
///   - 1つの番号に付く名前は1つまで。1つの名前の記録が付く番号も1つまで
///   - 名前は、付けた時の行の長さを最も多く含むまとまりに付く
///   - 人の名前と AI の名前の両方がある番号には、人の名前が出る
pub struct SpeakerBook {
    /// 行の始まり → 番号
    numbers: HashMap<u64, u32>,
    by_person: NameTable,
    by_ai: NameTable,
    is_settled: bool,
}

/// 1つの欄（人か AI）の名前と、番号の対応
struct NameTable {
    /// 番号 → 名前
    names: HashMap<u32, String>,
    /// 欄の何番目か → その名前が付きたい番号。負けて出ていない名前も含む
    wanted: HashMap<usize, u32>,
}

impl NameTable {
    fn new(segments: &[Segment], numbers: &HashMap<u64, u32>, given: &[SpeakerName]) -> Self {
        let mut wishes = name_wishes(segments, numbers, given);
        // 重なりの長い順。同じ長さなら後から付けた名前が先
        wishes.sort_unstable_by(|a, b| b.cmp(a));
        let mut names = HashMap::new();
        for (_, index, number) in &wishes {
            let name = || given[*index].name.clone();
            names.entry(*number).or_insert_with(name);
        }
        Self {
            names,
            wanted: wishes.iter().map(|(_, index, n)| (*index, *n)).collect(),
        }
    }

    fn name_of(&self, number: u32) -> Option<&str> {
        self.names.get(&number).map(String::as_str)
    }
}

impl SpeakerBook {
    pub(super) fn new(
        segments: &[Segment],
        auto: Option<&AutoSpeakers>,
        human: &[SpeakerName],
        ai: &[SpeakerName],
    ) -> Self {
        let turns = auto.map_or(&[][..], |auto| &auto.turns);
        let numbers: HashMap<u64, u32> = turns
            .iter()
            .filter(|turn| turn.speaker > 0)
            .map(|turn| (turn.range.start(), turn.speaker))
            .collect();
        Self {
            by_person: NameTable::new(segments, &numbers, human),
            by_ai: NameTable::new(segments, &numbers, ai),
            numbers,
            is_settled: auto.is_some_and(|auto| auto.stage == SpeakerStage::Settled),
        }
    }

    pub fn number_of(&self, segment: &Segment) -> Option<u32> {
        self.numbers.get(&segment.range().start()).copied()
    }

    /// その番号に出す名前。人の付けた名前が先、無ければ AI の付けた名前
    pub fn name_of(&self, number: u32) -> Option<&str> {
        self.person_name_of(number)
            .or_else(|| self.by_ai.name_of(number))
    }

    /// その番号に、人が付けた名前
    pub fn person_name_of(&self, number: u32) -> Option<&str> {
        self.by_person.name_of(number)
    }

    /// その番号に、AI が付けた名前があるか。人の名前に隠れている物も含む
    pub(super) fn has_ai_name(&self, number: u32) -> bool {
        self.by_ai.name_of(number).is_some()
    }

    /// 人の欄の `index` 番目の名前が、その番号に付きたいものか
    pub(super) fn is_about(&self, index: usize, number: u32) -> bool {
        self.by_person.wanted.get(&index) == Some(&number)
    }

    /// AI の欄の `index` 番目の名前が、その番号に付きたいものか
    pub(super) fn is_ai_about(&self, index: usize, number: u32) -> bool {
        self.by_ai.wanted.get(&index) == Some(&number)
    }

    /// 画面に出す話者（設計書 5.3節の優先の順）。分からない行は `None`。
    ///
    /// 約束：文字を人が直した行には、自動の番号を出さない（U-19 の仮の動き）。付けた名前は出す
    pub fn shown(&self, segment: &Segment) -> Option<ShownSpeaker> {
        if let Some(name) = segment.speaker() {
            return Some(ShownSpeaker {
                label: name.to_owned(),
                source: SpeakerSource::Line,
            });
        }
        let number = self.number_of(segment)?;
        if let Some(name) = self.name_of(number) {
            return Some(ShownSpeaker {
                label: name.to_owned(),
                source: SpeakerSource::Named,
            });
        }
        (!segment.is_locked()).then(|| ShownSpeaker {
            label: format!("話者{number}"),
            source: SpeakerSource::Auto,
        })
    }

    /// 議事録.md に出す話者。途中の番号は出さない
    pub fn written(&self, segment: &Segment) -> Option<ShownSpeaker> {
        self.shown(segment)
            .filter(|shown| self.is_settled || shown.source != SpeakerSource::Auto)
    }
}

/// 名前ごとに、行の長さを最も多く含む番号を選ぶ。返すのは（重なりの長さ, 欄の何番目か, 番号）
fn name_wishes(
    segments: &[Segment],
    numbers: &HashMap<u64, u32>,
    given: &[SpeakerName],
) -> Vec<(u64, usize, u32)> {
    if numbers.is_empty() || given.is_empty() {
        return Vec::new();
    }
    let ranges: HashMap<&SegmentId, SampleRange> =
        segments.iter().map(|s| (s.id(), s.range())).collect();
    let wish = |(index, name): (usize, &SpeakerName)| {
        let mut shared: BTreeMap<u32, u64> = BTreeMap::new();
        for range in name.evidence.iter().filter_map(|id| ranges.get(id)) {
            if let Some(number) = numbers.get(&range.start()) {
                *shared.entry(*number).or_default() += range.sample_count();
            }
        }
        // 同じ長さなら、先に話した方（小さい番号）
        let best = shared.into_iter().rev().max_by_key(|(_, len)| *len);
        best.map(|(number, len)| (len, index, number))
    };
    given.iter().enumerate().filter_map(wish).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(at: u64, voices: &[(usize, bool)]) -> HeardRow {
        HeardRow {
            range: SampleRange::new(at * 16_000, (at + 1) * 16_000).unwrap(),
            voices: voices.to_vec(),
        }
    }

    fn numbered(rows: &[HeardRow]) -> Vec<(u64, u32)> {
        let turns = number_rows(rows).into_iter();
        turns
            .map(|t| (t.range.start() / 16_000, t.speaker))
            .collect()
    }

    #[test]
    fn a_group_needs_enough_sure_rows() {
        let rows = |count: u64| (0..count).map(|n| row(n, &[(3, true)])).collect::<Vec<_>>();
        assert_eq!(numbered(&[]), []);
        assert_eq!(numbered(&rows(ROWS_FOR_A_NUMBER as u64 - 1)), []);
        let enough = numbered(&rows(ROWS_FOR_A_NUMBER as u64));
        assert_eq!(enough.len(), ROWS_FOR_A_NUMBER);
        assert!(enough.iter().all(|(_, number)| *number == 1));
    }

    #[test]
    fn split_and_unsure_rows_get_no_number() {
        let mut rows: Vec<_> = (0..5).map(|n| row(n, &[(0, true), (0, true)])).collect();
        rows.push(row(5, &[(0, true), (1, true)]));
        rows.push(row(6, &[(0, true), (0, false)]));
        rows.push(row(7, &[]));
        assert_eq!(numbered(&rows), [(0, 1), (1, 1), (2, 1), (3, 1), (4, 1)]);
    }
}
