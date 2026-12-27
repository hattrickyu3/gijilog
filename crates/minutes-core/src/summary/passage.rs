//! 議事録の本文を、AI に渡す形にする。値を返すだけで、通信もファイルも知らない（設計書 MCP の 3.2・3.3節）。
//!
//! 約束：
//!   - 話者に付けた名前（人の物も AI の物も）・自分のメモ・直す前の文字は入らない。
//!     話者は「話者1」「話者2」「不明」とだけ書く（発言の中に出てくる名前は残る）
//!   - 行の番号は、議事録の中の何番目の行か。本文が同じなら、いつ数えても同じ

use std::collections::BTreeMap;

use crate::domain::fingerprint::fingerprint;
use crate::domain::segment::Segment;
use crate::domain::session::SessionDoc;
use crate::domain::summary::{lines_of, spoken_lines, SummaryScope};
use crate::domain::SegmentId;

/// 全体を指す場所の名前
pub const WHOLE: &str = "whole";
/// 誰の声か分からない行の呼び方
pub const UNKNOWN: &str = "不明";
const VERSION_CHARS: usize = 16;

/// 文字のある行の並び。`spoken_lines` の結果か、その一部
pub type Lines<'l, 's> = &'l [(&'s Segment, String)];

/// 行の番号。1から始まる
pub fn line_number(doc: &SessionDoc, line: &Segment) -> u32 {
    let segments = doc.segments();
    let at = segments.partition_point(|s| s.range().start() < line.range().start());
    u32::try_from(at + 1).unwrap_or(u32::MAX)
}

/// AI に見せる1行。改行は空白に替え、終わりに改行を1つ付ける
pub fn numbered_line(number: u32, speaker: Option<&String>, text: &str) -> String {
    let speaker = speaker.map(|s| format!("{s}：")).unwrap_or_default();
    format!("[{number}] {speaker}{}\n", text.trim().replace('\n', " "))
}

/// 行の話者を、名前を使わない呼び方に替える。話者が1人も付いていなければ空
pub fn plain_speakers(doc: &SessionDoc, lines: Lines) -> BTreeMap<SegmentId, String> {
    let book = doc.speaker_book();
    let mut seen: Vec<String> = Vec::new();
    let mut labels = BTreeMap::new();
    for (line, _) in lines {
        let label = match book.written(line) {
            Some(speaker) => {
                let at = seen.iter().position(|s| *s == speaker.label);
                let at = at.unwrap_or_else(|| {
                    seen.push(speaker.label);
                    seen.len() - 1
                });
                format!("話者{}", at + 1)
            }
            None => UNKNOWN.to_owned(),
        };
        labels.insert(line.id().clone(), label);
    }
    if seen.is_empty() {
        labels.clear();
    }
    labels
}

/// 場所の名前。全体は `whole`、最初の区切りより前は `S0`、区切りは前から `S1`、`S2`…。
/// もう無い区切りなら `None`
pub fn place_name(doc: &SessionDoc, scope: &SummaryScope) -> Option<String> {
    match scope {
        SummaryScope::Whole => Some(WHOLE.to_owned()),
        SummaryScope::Head => Some("S0".to_owned()),
        SummaryScope::Section { id } => {
            let at = doc.sections().iter().position(|s| s.id == *id)?;
            Some(format!("S{}", at + 1))
        }
    }
}

/// 区切りごとの場所のうち、文字のある所。区切りの無い議事録では空
pub fn places<'l, 's>(
    doc: &SessionDoc,
    lines: Lines<'l, 's>,
) -> Vec<(SummaryScope, Lines<'l, 's>)> {
    if doc.sections().is_empty() {
        return Vec::new();
    }
    let sections = doc.sections().iter();
    let sections = sections.map(|s| SummaryScope::Section { id: s.id.clone() });
    [SummaryScope::Head]
        .into_iter()
        .chain(sections)
        .map(|scope| (scope.clone(), lines_of(doc, lines, &scope)))
        .filter(|(_, lines)| !lines.is_empty())
        .collect()
}

/// 読んだ時と保存する時で、本文と区切りの位置が同じかを確かめる札。
///
/// 約束：題名・話者・区切りの題名・要約・メモを変えても変わらない
pub fn version_of(doc: &SessionDoc) -> String {
    let lines = spoken_lines(doc);
    let count = lines.len().to_string();
    let marks: Vec<(&str, String)> = doc
        .sections()
        .iter()
        .map(|s| (s.id.as_str(), s.at_sample.to_string()))
        .collect();
    let lines = lines
        .iter()
        .flat_map(|(l, t)| [l.id().as_str(), t.as_str()]);
    let marks = marks.iter().flat_map(|(id, at)| [*id, at.as_str()]);
    let whole = fingerprint([count.as_str()].into_iter().chain(lines).chain(marks));
    whole.chars().take(VERSION_CHARS).collect()
}

/// 本文を、行の切れ目で `most` 文字までの部分に分ける。
///
/// 約束：
///   - どの行も、ちょうど1つの部分に1回だけ出る。順番は録音の順
///   - 1行だけで `most` を超える時だけ、その行だけの長い部分になる
///   - 部分の頭には、どの区切りの話かをもう一度書く
pub fn split_body(doc: &SessionDoc, most: usize) -> Vec<String> {
    let lines = spoken_lines(doc);
    let speakers = plain_speakers(doc, &lines);
    let groups: Vec<(String, Lines)> = if doc.sections().is_empty() {
        vec![(String::new(), &lines[..])]
    } else {
        let places = places(doc, &lines).into_iter();
        places.map(|(s, l)| (heading(doc, &s), l)).collect()
    };
    let (mut parts, mut part, mut chars) = (Vec::new(), String::new(), 0);
    for (heading, lines) in groups {
        let (mut is_named, mut is_begun) = (false, false);
        for (line, text) in lines {
            let line = numbered_line(line_number(doc, line), speakers.get(line.id()), text);
            let name = |is_named: bool| match (is_named || heading.is_empty(), is_begun) {
                (true, _) => String::new(),
                (false, false) => format!("{heading}\n"),
                (false, true) => format!("{heading}（続き）\n"),
            };
            let mut added = name(is_named) + &line;
            if chars > 0 && chars + added.chars().count() > most {
                parts.push(std::mem::take(&mut part));
                chars = 0;
                added = name(false) + &line;
            }
            chars += added.chars().count();
            part.push_str(&added);
            (is_named, is_begun) = (true, true);
        }
    }
    if !part.is_empty() || parts.is_empty() {
        parts.push(part);
    }
    parts
}

fn heading(doc: &SessionDoc, scope: &SummaryScope) -> String {
    let place = place_name(doc, scope).unwrap_or_default();
    match scope {
        SummaryScope::Section { id } => {
            let section = doc.sections().iter().find(|s| s.id == *id);
            let title = section.map_or("", |s| s.title.as_str());
            format!("■ {place} {title}").trim_end().to_owned()
        }
        _ => format!("■ {place}（最初の区切りより前）"),
    }
}

/// 改行と見えない文字を空白に替え、続く空白を1つにする。空なら `None`
pub fn one_line(raw: &str) -> Option<String> {
    let plain: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let text = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
}
