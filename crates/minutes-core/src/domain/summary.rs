//! 要約の記録（設計書 Phase 2 の 7.5節）。
//!
//! P2 と同じ形で、自動の欄（`AutoSummary`）と人の欄（`HumanSummary`）を分けて持つ。
//! 自動の欄を書く関数は、人の欄を引数にも戻り値にも持たない。本文には触れない。

use serde::{Deserialize, Serialize};

use super::fingerprint::fingerprint;
use super::segment::{EditEffect, Segment};
use super::session::{SessionDoc, SessionState};
use super::{DomainError, SectionId, SegmentId, UnknownFields};

pub const MAX_SUMMARY_CHARS: usize = 10_000;

/// どこの要約か
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum SummaryScope {
    /// 全体
    Whole,
    /// 最初の区切りより前
    Head,
    /// 区切り1つ
    Section {
        #[cfg_attr(feature = "export-types", ts(type = "string"))]
        id: SectionId,
    },
}

impl SummaryScope {
    pub fn is_section(&self, wanted: &SectionId) -> bool {
        matches!(self, Self::Section { id } if id == wanted)
    }
}

/// 要約の1項目
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SummaryPoint {
    pub text: String,
    /// もとになった行。必ず実際にある行。内容が正しい保証ではない。無ければ空
    pub evidence: Vec<SegmentId>,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 自動の欄。つないだ AI（前の版では、鍵で頼んだ AI）が作ったもの
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoSummary {
    pub points: Vec<SummaryPoint>,
    /// 題名の案。全体の案は、名前がまだ無い議事録の題名になる。区切りの案は、使うかどうかを人が決める
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_idea: Option<String>,
    /// 作った会社とモデル
    pub provider: String,
    pub model: String,
    /// もとにした本文の指紋。今の本文と違えば「古い要約」
    pub source_hash: String,
    pub sent_chars: u64,
    pub created_at: String,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 人の欄。人が直した要約
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HumanSummary {
    pub text: String,
    pub edited_at: String,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 1か所ぶんの要約。人の欄があれば、そちらを出す
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub scope: SummaryScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<AutoSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human: Option<HumanSummary>,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

impl Summary {
    /// 出す文字。項目ごとに1つ。人が直してあれば、行ごとに1つ
    pub fn shown_lines(&self) -> Vec<&str> {
        match (&self.human, &self.auto) {
            (Some(human), _) => human
                .text
                .lines()
                .filter(|l| !l.trim().is_empty())
                .collect(),
            (None, Some(auto)) => auto.points.iter().map(|p| p.text.as_str()).collect(),
            (None, None) => Vec::new(),
        }
    }
}

/// 前の版で、外へ文字を送った記録。**読むためだけに残す**（前の議事録を開けるように）。新しくは書かない
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SentRecord {
    /// 始めた時刻
    pub at: String,
    pub provider: String,
    pub model: String,
    /// 送った材料の文字数の合計（やり直した分も数える）
    pub chars: u64,
    pub requests: u32,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 文字のある行だけの、（行, 表示する文字）
pub fn spoken_lines(doc: &SessionDoc) -> Vec<(&Segment, String)> {
    let corrector = doc.corrector();
    let lines = doc.segments().iter();
    lines
        .filter_map(|line| Some((line, corrector.shown_text(line)?)))
        .filter(|(_, text)| !text.trim().is_empty())
        .collect()
}

/// その場所の本文。`lines` は `spoken_lines` の結果
pub fn lines_of<'l, 's>(
    doc: &SessionDoc,
    lines: &'l [(&'s Segment, String)],
    scope: &SummaryScope,
) -> &'l [(&'s Segment, String)] {
    let sections = doc.sections();
    let from = |at: usize| match sections.get(at) {
        Some(section) => lines.partition_point(|(l, _)| l.range().start() < section.at_sample),
        None => lines.len(),
    };
    match scope {
        SummaryScope::Whole => lines,
        SummaryScope::Head => &lines[..from(0)],
        SummaryScope::Section { id } => match sections.iter().position(|s| s.id == *id) {
            Some(at) => &lines[from(at)..from(at + 1)],
            None => &[],
        },
    }
}

/// 本文の指紋。話者の付け替えや題名の変更では変わらない
pub fn text_fingerprint(lines: &[(&Segment, String)]) -> String {
    fingerprint(
        lines
            .iter()
            .flat_map(|(line, text)| [line.id().as_str(), text.as_str()]),
    )
}

impl SessionDoc {
    pub fn summaries(&self) -> &[Summary] {
        &self.summaries
    }
    pub fn summary_of(&self, scope: &SummaryScope) -> Option<&Summary> {
        self.summaries.iter().find(|s| s.scope == *scope)
    }
    pub fn sent_texts(&self) -> &[SentRecord] {
        &self.sent_texts
    }

    /// 自動の要約を、まとめて1つの変更として受け取る。人の欄は引数にも戻り値にも無い（P2）。
    ///
    /// 約束：
    ///   - 止めて仕上がった議事録だけ。もう無い区切りの分が1つでもあれば、全部を断る
    ///   - 本文・区切り・人が直した要約・自分のメモには触れない
    ///   - 全体の要約に題名の案があれば、議事録の題名にする。ただし、人が付けた題名には触れない
    pub fn apply_summaries(
        &mut self,
        autos: Vec<(SummaryScope, AutoSummary)>,
    ) -> Result<(), DomainError> {
        self.require_ready()?;
        let is_known = |scope: &SummaryScope| match scope {
            SummaryScope::Section { id } => self.sections().iter().any(|s| s.id == *id),
            _ => true,
        };
        if !autos.iter().all(|(scope, _)| is_known(scope)) {
            return Err(DomainError::NotFound("要約を付ける区切り".into()));
        }
        let whole = autos.iter().find(|(s, _)| *s == SummaryScope::Whole);
        if let Some(idea) = whole.and_then(|(_, auto)| auto.title_idea.clone()) {
            self.adopt_title_idea(&idea)?;
        }
        for (scope, auto) in autos {
            match self.summaries.iter_mut().find(|s| s.scope == scope) {
                Some(summary) => summary.auto = Some(auto),
                None => self.summaries.push(Summary {
                    scope,
                    auto: Some(auto),
                    human: None,
                    unknown: UnknownFields::new(),
                }),
            }
        }
        self.bump();
        Ok(())
    }

    /// 要約を人が直す。
    ///
    /// 約束：もう要約がある所だけ。自動の欄は残す。空・長すぎ・改行のほかの見えない文字は断る
    pub fn edit_summary(
        &mut self,
        scope: &SummaryScope,
        text: &str,
        edited_at: String,
    ) -> Result<EditEffect, DomainError> {
        let text = text.replace("\r\n", "\n").trim().to_owned();
        let count = text.chars().count();
        if text.is_empty() {
            return Err(DomainError::InvalidInput(
                "要約を空にはできません。自動の要約に戻すには「元に戻す」を押してください".into(),
            ));
        }
        if count > MAX_SUMMARY_CHARS || text.chars().any(|c| c.is_control() && c != '\n') {
            return Err(DomainError::InvalidInput(format!(
                "要約は{MAX_SUMMARY_CHARS}文字まで、改行のほかの見えない文字なしにしてください（今は{count}文字）"
            )));
        }
        let summary = self.summary_mut(scope)?;
        if summary.shown_lines().join("\n") == text {
            return Ok(EditEffect::Unchanged);
        }
        summary.human = Some(HumanSummary {
            text,
            edited_at,
            unknown: UnknownFields::new(),
        });
        self.bump();
        Ok(EditEffect::Changed)
    }

    /// 人が直した要約を消して、自動の要約に戻す
    pub fn revert_summary(&mut self, scope: &SummaryScope) -> Result<EditEffect, DomainError> {
        if self.summary_mut(scope)?.human.take().is_none() {
            return Ok(EditEffect::Unchanged);
        }
        self.bump();
        Ok(EditEffect::Changed)
    }

    /// 要約と重要文は、録音を止めて仕上がった議事録だけに付ける
    pub fn require_ready(&self) -> Result<(), DomainError> {
        if self.state() == SessionState::Ready && !self.has_pending_recognition() {
            Ok(())
        } else {
            Err(DomainError::InvalidState(
                "録音と文字起こしが終わってから、もう一度押してください".into(),
            ))
        }
    }

    fn summary_mut(&mut self, scope: &SummaryScope) -> Result<&mut Summary, DomainError> {
        let mut summaries = self.summaries.iter_mut();
        summaries
            .find(|s| s.scope == *scope)
            .ok_or_else(|| DomainError::NotFound("ここには、まだ要約がありません".into()))
    }

    /// 区切りが消えた時に、その要約も消す
    pub(super) fn forget_summary_of(&mut self, id: &SectionId) {
        self.summaries
            .retain(|s| !matches!(&s.scope, SummaryScope::Section { id: of } if of == id));
    }
}
