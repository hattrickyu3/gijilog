//! 重要文の記録と、選ぶための材料（設計書 Phase 2 の 7.4節）。
//!
//! 自動の欄は端末の中の計算だけが書き、人の欄（残す・外す）は人だけが書く。本文には触れない。

use serde::{Deserialize, Serialize};

use super::fingerprint::fingerprint;
use super::section_hint::{section_hints, SectionMethod, TopicTurns};
use super::segment::EditEffect;
use super::sentences::{split_sentences, Sentence};
use super::session::SessionDoc;
use super::summary::{spoken_lines, text_fingerprint};
use super::topics::{
    pick_highlights, topic_turns, SentenceVectors, SpokenLine, TEXT_METHOD_VERSION,
    TURN_METHOD_VERSION,
};
use super::{DomainError, SegmentId, UnknownFields};

/// 抜き出した文1つ。`text` は、作った時のその行の表示の一部
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pick {
    pub segment_id: SegmentId,
    pub text: String,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 自動の欄。端末の中だけで、いつでも作り直せる
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoHighlights {
    pub picks: Vec<Pick>,
    pub model_sha256: String,
    pub method_version: u32,
    /// もとにした本文と区切りの指紋
    pub source_hash: String,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 人の欄。人が「残す」「外す」と決めた行1つ
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HighlightChoice {
    pub segment_id: SegmentId,
    pub keep: bool,
    pub edited_at: String,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Highlights {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<AutoHighlights>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub human: Vec<HighlightChoice>,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 画面と議事録.md に出す重要文1つ
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownHighlight {
    pub segment_id: SegmentId,
    pub at_sample: u64,
    pub text: String,
    /// 人が残すと決めた行か
    pub is_kept: bool,
}

/// 計算に渡す行1つ。文字のある行だけ
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextLine {
    pub id: SegmentId,
    pub start: u64,
    pub end: u64,
    pub text: String,
}

/// 計算に渡す物の全部。本文と、まとまりの切れ目
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextToRead {
    pub lines: Vec<TextLine>,
    /// まとまりの切れ目。区切りの位置。区切りが1つも無ければ「間と言い回し」の候補の位置。
    /// 話題の変わり目は使わない（重要文の質は、この分け方で測ってある。T-44 ③）
    pub cuts: Vec<u64>,
    pub source_hash: String,
    /// 聞き取れた行の並びの指紋
    pub lines_hash: String,
}

impl TextToRead {
    /// 計算する文。この順に、数字の列を作る
    pub fn sentences(&self) -> Vec<Sentence> {
        split_sentences(self.lines.iter().map(|line| line.text.as_str()))
    }

    /// 話題の変わり目を見つける。`vectors` は、`sentences()` と同じ順
    pub fn find_turns(
        &self,
        sentences: &[Sentence],
        vectors: &SentenceVectors,
        model_sha256: &str,
    ) -> TopicTurns {
        TopicTurns {
            at_samples: topic_turns(&self.spoken_lines(), sentences, vectors),
            model_sha256: model_sha256.to_owned(),
            method_version: TURN_METHOD_VERSION,
            lines_hash: self.lines_hash.clone(),
            unknown: UnknownFields::new(),
        }
    }

    /// 変わり目を選ぶ計算に渡す形
    pub fn spoken_lines(&self) -> Vec<SpokenLine> {
        let lines = self.lines.iter().map(|line| SpokenLine {
            start: line.start,
            end: line.end,
        });
        lines.collect()
    }

    /// まとまりごとに重要文を選ぶ。`vectors` は、`sentences()` と同じ順
    pub fn pick(
        &self,
        sentences: &[Sentence],
        vectors: &SentenceVectors,
        model_sha256: &str,
    ) -> AutoHighlights {
        let first_from = |cut: &u64| sentences.partition_point(|s| self.lines[s.line].start < *cut);
        let mut ends: Vec<usize> = self.cuts.iter().map(first_from).collect();
        ends.push(sentences.len());
        let mut start = 0;
        let mut picks = Vec::new();
        for end in ends {
            let chosen = pick_highlights(sentences, vectors, start..end);
            picks.extend(chosen.into_iter().map(|at| Pick {
                segment_id: self.lines[sentences[at].line].id.clone(),
                text: sentences[at].text.clone(),
                unknown: UnknownFields::new(),
            }));
            start = end;
        }
        AutoHighlights {
            picks,
            model_sha256: model_sha256.to_owned(),
            method_version: TEXT_METHOD_VERSION,
            source_hash: self.source_hash.clone(),
            unknown: UnknownFields::new(),
        }
    }
}

impl SessionDoc {
    pub fn highlights(&self) -> Option<&Highlights> {
        self.highlights.as_ref()
    }

    pub fn auto_highlights(&self) -> Option<&AutoHighlights> {
        self.highlights.as_ref()?.auto.as_ref()
    }

    /// 重要文を選ぶための材料
    pub fn text_to_read(&self) -> TextToRead {
        let lines = spoken_lines(self);
        let mut cuts: Vec<u64> = self.sections().iter().map(|s| s.at_sample).collect();
        if cuts.is_empty() {
            let hints = section_hints(self, SectionMethod::Pauses);
            cuts = hints.iter().map(|h| h.at_sample).collect();
        }
        let places: Vec<String> = cuts.iter().map(u64::to_string).collect();
        TextToRead {
            source_hash: fingerprint([text_fingerprint(&lines).as_str(), &places.join(",")]),
            lines: lines
                .into_iter()
                .map(|(line, text)| TextLine {
                    id: line.id().clone(),
                    start: line.range().start(),
                    end: line.range().end(),
                    text,
                })
                .collect(),
            cuts,
            lines_hash: self.heard_lines_hash(),
        }
    }

    /// 自動の欄が、今の本文・区切り・選び方で作ったものか
    pub fn has_fresh_highlights(&self) -> bool {
        self.auto_highlights().is_some_and(|auto| {
            auto.method_version == TEXT_METHOD_VERSION
                && auto.source_hash == self.text_to_read().source_hash
        })
    }

    /// 端末の中で選んだ結果を受け取る。人の欄は引数にも戻り値にも無い（P2）。
    ///
    /// 約束：
    ///   - 計算の間に本文か区切りが変わっていたら、何も変えずに断る
    ///   - 本文と1文字でも違う文が混ざっていたら、全部を断る
    ///   - 本文・区切り・人の決めたことには触れない
    pub fn apply_highlights(&mut self, auto: AutoHighlights) -> Result<EditEffect, DomainError> {
        self.require_ready()?;
        let now = self.text_to_read();
        if auto.source_hash != now.source_hash {
            return Err(DomainError::InvalidState(
                "計算の間に、本文か区切りが変わりました".into(),
            ));
        }
        let is_in_text = |pick: &Pick| {
            let line = now.lines.iter().find(|line| line.id == pick.segment_id);
            line.is_some_and(|line| !pick.text.is_empty() && line.text.contains(&pick.text))
        };
        if !auto.picks.iter().all(is_in_text) {
            return Err(DomainError::InvalidInput(
                "本文に無い文が、重要文に混ざっています".into(),
            ));
        }
        if self.auto_highlights() == Some(&auto) {
            return Ok(EditEffect::Unchanged);
        }
        self.highlights.get_or_insert_default().auto = Some(auto);
        self.bump();
        Ok(EditEffect::Changed)
    }

    /// 行を重要文に「残す」「外す」と人が決める。`None` なら、決めたことを取り消して自動に任せる
    pub fn choose_highlight(
        &mut self,
        id: &SegmentId,
        keep: Option<bool>,
        edited_at: String,
    ) -> Result<EditEffect, DomainError> {
        let line = self
            .segment(id)
            .ok_or_else(|| DomainError::NotFound(format!("行 {id}")))?;
        let has_text = self
            .effective_text(line)
            .is_some_and(|t| !t.trim().is_empty());
        if keep == Some(true) && !has_text {
            return Err(DomainError::InvalidInput(
                "文字の無い行は、重要な発言にできません".into(),
            ));
        }
        let chosen = self.highlights.iter().flat_map(|h| &h.human);
        let before = chosen
            .into_iter()
            .find(|c| c.segment_id == *id)
            .map(|c| c.keep);
        if before == keep {
            return Ok(EditEffect::Unchanged);
        }
        let highlights = self.highlights.get_or_insert_default();
        highlights.human.retain(|c| c.segment_id != *id);
        highlights.human.extend(keep.map(|keep| HighlightChoice {
            segment_id: id.clone(),
            keep,
            edited_at,
            unknown: UnknownFields::new(),
        }));
        if highlights.auto.is_none() && highlights.human.is_empty() && highlights.unknown.is_empty()
        {
            self.highlights = None;
        }
        self.bump();
        Ok(EditEffect::Changed)
    }

    /// 出す重要文。話した順。
    ///
    /// 約束：
    ///   - どの文も、今の表示の一部と1文字も違わない。本文が変わって合わなくなった文は出さない
    ///   - 人が外した行は出さない。人が残した行は、自動で選ばれていなければ行の全部を出す
    pub fn shown_highlights(&self) -> Vec<ShownHighlight> {
        let Some(highlights) = &self.highlights else {
            return Vec::new();
        };
        let choice = |id: &SegmentId| {
            let mut choices = highlights.human.iter();
            choices.find(|c| c.segment_id == *id).map(|c| c.keep)
        };
        let picks = highlights.auto.iter().flat_map(|auto| &auto.picks);
        let picks: Vec<&Pick> = picks.collect();
        let mut shown = Vec::new();
        for (line, text) in spoken_lines(self) {
            let keep = choice(line.id());
            if keep == Some(false) {
                continue;
            }
            let mut push = |text: &str| {
                shown.push(ShownHighlight {
                    segment_id: line.id().clone(),
                    at_sample: line.range().start(),
                    text: text.to_owned(),
                    is_kept: keep.is_some(),
                });
            };
            let of_line = picks.iter().filter(|p| p.segment_id == *line.id());
            let alive: Vec<_> = of_line.filter(|p| text.contains(&p.text)).collect();
            if keep.is_some() && alive.is_empty() {
                push(text.trim());
            }
            alive.iter().for_each(|pick| push(&pick.text));
        }
        shown
    }
}
