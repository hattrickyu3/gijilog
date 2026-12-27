//! AI から届いた頼みごとの中身を確かめる。値を返すだけ（設計書 MCP の 3.5節）。
//!
//! 約束：形の違う所を黙って削らない。どこが違うかを、AI が自分で直せる言葉で返す。
//! 返す文に、届いた文字や本文を写さない

use serde_json::{Map, Value};

use super::passage::{line_number, one_line, place_name, places, plain_speakers, UNKNOWN, WHOLE};
use crate::domain::ai_writes::SpeakerIdea;
use crate::domain::segment::MAX_SPEAKER_CHARS;
use crate::domain::session::SessionDoc;
use crate::domain::summary::{spoken_lines, text_fingerprint, SummaryPoint, SummaryScope};
use crate::domain::UnknownFields;

pub const MAX_POINT_CHARS: usize = 500;
/// 画面に出せる長さ。AI には20文字までと頼む
pub const MAX_TITLE_IDEA_CHARS: usize = 40;
const MAX_WHOLE_POINTS: usize = 7;
const MAX_PLACE_POINTS: usize = 3;
const MAX_PLACES: usize = 50;
const MAX_SPEAKERS: usize = 20;

/// 名前つきの値の集まり。`at` は、間違いを知らせる時の場所（例：`summaries の2番目の `）
pub struct Fields<'v> {
    values: &'v Map<String, Value>,
    at: String,
}

impl<'v> Fields<'v> {
    /// 約束：`known` に無い名前があれば断る
    pub fn new(raw: &'v Value, at: &str, known: &[&str]) -> Result<Self, String> {
        let values = raw
            .as_object()
            .ok_or_else(|| format!("{at}中身は、名前と値の組にしてください"))?;
        if values.keys().any(|name| !known.contains(&name.as_str())) {
            let known = known.join("・");
            return Err(format!(
                "{at}中身に、使えない名前があります。使えるのは {known} だけです"
            ));
        }
        Ok(Self {
            values,
            at: at.to_owned(),
        })
    }

    fn wrong(&self, name: &str, wanted: &str) -> String {
        format!("{}{name} は{wanted}にしてください", self.at)
    }

    pub fn has(&self, name: &str) -> bool {
        self.values.get(name).is_some_and(|value| !value.is_null())
    }

    /// 無いか null なら `None`
    pub fn optional_text(&self, name: &str) -> Result<Option<&'v str>, String> {
        match self.values.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text)),
            Some(_) => Err(self.wrong(name, "文字")),
        }
    }

    pub fn text(&self, name: &str) -> Result<&'v str, String> {
        self.optional_text(name)?
            .ok_or_else(|| format!("{}{name} がありません", self.at))
    }

    pub fn optional_count(&self, name: &str) -> Result<Option<usize>, String> {
        match self.values.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(raw) => {
                let count = raw.as_u64().and_then(|n| usize::try_from(n).ok());
                let count = count.filter(|n| *n >= 1);
                Ok(Some(count.ok_or_else(|| self.wrong(name, "1以上の整数"))?))
            }
        }
    }

    /// `least` 個以上 `most` 個まで
    pub fn list(&self, name: &str, least: usize, most: usize) -> Result<&'v [Value], String> {
        let list = self.values.get(name).and_then(Value::as_array);
        let list = list.ok_or_else(|| self.wrong(name, "並び"))?;
        if (least..=most).contains(&list.len()) {
            Ok(list)
        } else {
            let wanted = format!("{least}〜{most}個（今は{}個）", list.len());
            Err(self.wrong(name, &wanted))
        }
    }
}

/// 確かめ終えた要約1か所ぶん
#[derive(Debug, Clone, PartialEq)]
pub struct CheckedSummary {
    pub place: String,
    pub scope: SummaryScope,
    pub title_idea: Option<String>,
    pub points: Vec<SummaryPoint>,
    /// その場所の本文の指紋と文字数
    pub source_hash: String,
    pub chars: u64,
}

/// `save_summary` の `summaries` を、今の本文と合わせて確かめる。
///
/// 約束：
///   - 1か所でも違えば、全部を断る
///   - 項目は、全体が1〜7個、区切りが1〜3個。どれも空でなく500文字まで
///   - `lines` の番号は、その場所の本文に実際にある行だけ。空は受け取る（「根拠の行なし」になる）
pub fn check_summaries(doc: &SessionDoc, args: &Fields) -> Result<Vec<CheckedSummary>, String> {
    let lines = spoken_lines(doc);
    let mut known = places(doc, &lines);
    if !lines.is_empty() {
        known.insert(0, (SummaryScope::Whole, &lines));
    }
    let named = |(scope, _): &(SummaryScope, _)| place_name(doc, scope).unwrap_or_default();
    let mut checked: Vec<CheckedSummary> = Vec::new();
    let raw = args.list("summaries", 1, MAX_PLACES)?;
    for (order, raw) in raw.iter().enumerate() {
        let at = format!("summaries の{}番目の ", order + 1);
        let fields = Fields::new(raw, &at, &["place", "title", "points"])?;
        let place = fields.text("place")?;
        let found = known.iter().find(|known| named(known) == place);
        let (scope, lines) = found.ok_or_else(|| {
            let known: Vec<String> = known.iter().map(named).collect();
            format!("{at}place は、{} のどれかにしてください", known.join("・"))
        })?;
        if checked.iter().any(|c| c.scope == *scope) {
            return Err(format!(
                "{at}place が、ほかと同じです。1か所につき1つにしてください"
            ));
        }
        let most = if place == WHOLE {
            MAX_WHOLE_POINTS
        } else {
            MAX_PLACE_POINTS
        };
        let title_idea = fields.optional_text("title")?.and_then(one_line);
        if title_idea
            .as_ref()
            .is_some_and(|t| t.chars().count() > MAX_TITLE_IDEA_CHARS)
        {
            return Err(format!("{at}title が長すぎます。20文字までにしてください"));
        }
        let points = fields.list("points", 1, most)?.iter().enumerate();
        let points = points.map(|(order, raw)| {
            let at = format!("{at}points の{}番目の ", order + 1);
            check_point(doc, lines, raw, &at)
        });
        checked.push(CheckedSummary {
            place: place.to_owned(),
            scope: scope.clone(),
            title_idea,
            points: points.collect::<Result<_, _>>()?,
            source_hash: text_fingerprint(lines),
            chars: lines
                .iter()
                .map(|(_, text)| text.chars().count() as u64)
                .sum(),
        });
    }
    Ok(checked)
}

fn check_point(
    doc: &SessionDoc,
    lines: super::passage::Lines,
    raw: &Value,
    at: &str,
) -> Result<SummaryPoint, String> {
    let fields = Fields::new(raw, at, &["text", "lines"])?;
    let text = one_line(fields.text("text")?).ok_or_else(|| format!("{at}text が空です"))?;
    let count = text.chars().count();
    if count > MAX_POINT_CHARS {
        return Err(format!(
            "{at}text が長すぎます。{MAX_POINT_CHARS}文字までにしてください（今は{count}文字）"
        ));
    }
    let mut evidence = Vec::new();
    for raw in fields.list("lines", 0, usize::MAX)? {
        let number = raw
            .as_i64()
            .ok_or_else(|| format!("{at}lines は、行の番号（整数）の並びにしてください"))?;
        let found = lines
            .iter()
            .find(|(line, _)| i64::from(line_number(doc, line)) == number);
        let (line, _) = found
            .ok_or_else(|| format!("{at}lines の {number} は、この場所の本文に無い行の番号です"))?;
        if !evidence.contains(line.id()) {
            evidence.push(line.id().clone());
        }
    }
    Ok(SummaryPoint {
        text,
        evidence,
        unknown: UnknownFields::new(),
    })
}

/// 確かめ終えた、話者1人ぶんの名前
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedSpeaker {
    /// AI に見えている呼び方（話者1など）
    pub label: String,
    pub idea: SpeakerIdea,
}

/// `save_summary` の `speakers` を、今の本文と合わせて確かめる。
///
/// 約束：
///   - 1人でも違えば、全部を断る
///   - `line` は、今もその話者の行。読んだ後に番号がずれていたら断る（別の人に名前を付けない）
///   - 名前は1〜50文字。「話者3」「不明」のような、番号や印と紛れる名前は断る
pub fn check_speakers(doc: &SessionDoc, args: &Fields) -> Result<Vec<CheckedSpeaker>, String> {
    let lines = spoken_lines(doc);
    let labels = plain_speakers(doc, &lines);
    let mut checked: Vec<CheckedSpeaker> = Vec::new();
    let raw = args.list("speakers", 1, MAX_SPEAKERS)?;
    for (order, raw) in raw.iter().enumerate() {
        let at = format!("speakers の{}番目の ", order + 1);
        let fields = Fields::new(raw, &at, &["speaker", "name", "line"])?;
        let label = fields.text("speaker")?;
        if label == UNKNOWN || !labels.values().any(|known| known == label) {
            return Err(format!(
                "{at}speaker は、read_minutes の本文に出た「話者1」のような呼び方にしてください"
            ));
        }
        if checked.iter().any(|c| c.label == label) {
            return Err(format!(
                "{at}speaker が、ほかと同じです。1人につき1つにしてください"
            ));
        }
        let name = one_line(fields.text("name")?).ok_or_else(|| format!("{at}name が空です"))?;
        if name.chars().count() > MAX_SPEAKER_CHARS {
            return Err(format!(
                "{at}name が長すぎます。{MAX_SPEAKER_CHARS}文字までにしてください"
            ));
        }
        if is_placeholder(&name) {
            return Err(format!(
                "{at}name は、番号や「不明」ではなく、人の名前か役割にしてください"
            ));
        }
        let number = fields
            .optional_count("line")?
            .ok_or_else(|| format!("{at}line がありません"))?;
        let mut spoken = lines.iter().map(|(line, _)| *line);
        let line = spoken
            .find(|line| line_number(doc, line) as usize == number)
            .filter(|line| labels.get(line.id()).is_some_and(|known| known == label))
            .ok_or_else(|| {
                format!("{at}line は、その話者の行の番号ではありません。read_minutes で読み直してください")
            })?;
        checked.push(CheckedSpeaker {
            label: label.to_owned(),
            idea: SpeakerIdea {
                line: line.id().clone(),
                name,
            },
        });
    }
    Ok(checked)
}

/// 自動の番号や「分からない」の印と紛れる名前か
fn is_placeholder(name: &str) -> bool {
    let after = name.strip_prefix("話者").map(str::trim);
    name == UNKNOWN
        || after.is_some_and(|rest| rest == UNKNOWN || rest.chars().all(char::is_numeric))
}
