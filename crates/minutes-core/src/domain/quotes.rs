//! 区切りの代表文（設計書 Phase 2 の 7.4.1節）。区切りから次の区切りまでの中から、内容を最もよく表す文を抜き出す。
//!
//! たとえると、章の見出しの下に、その章の本文から一番「らしい」一文を書き写しておくこと。
//! 書き写すだけで、言い換えも題名も作らない。区切りの候補にも、認めるかを決める手がかりとして付ける。

use serde::{Deserialize, Serialize};

use super::fingerprint::fingerprint;
use super::highlights::{Pick, TextToRead};
use super::section_hint::{section_hints, SectionMethod};
use super::segment::EditEffect;
use super::sentences::Sentence;
use super::session::SessionDoc;
use super::summary::{spoken_lines, text_fingerprint};
use super::topics::{pick_quotes, SentenceVectors, QUOTE_METHOD_VERSION};
use super::{DomainError, UnknownFields};

/// 区切りか候補1つの代表文。どの区切りのものかは、位置で決まる
/// （候補を認めて区切りになっても、位置は同じなので引き継げる）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SectionQuote {
    pub at_sample: u64,
    /// 1〜2文。話した順
    pub picks: Vec<Pick>,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 代表文の記録。端末の中の計算だけが書き、いつでも作り直せる
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SectionQuotes {
    pub quotes: Vec<SectionQuote>,
    pub model_sha256: String,
    pub method_version: u32,
    /// もとにした本文と、区切り・候補の位置の指紋
    pub source_hash: String,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 代表文を付ける範囲1つ。`start` 以上 `end` 未満に始まる行
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct QuotePlace {
    start: u64,
    end: u64,
}

/// 代表文を付ける範囲の全部
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotePlaces {
    places: Vec<QuotePlace>,
    pub source_hash: String,
}

impl QuotePlaces {
    /// 範囲ごとに代表文を選ぶ。`vectors` は、`text.sentences()` と同じ順
    pub fn pick(
        &self,
        text: &TextToRead,
        sentences: &[Sentence],
        vectors: &SentenceVectors,
        model_sha256: &str,
    ) -> SectionQuotes {
        let first_from = |at: u64| sentences.partition_point(|s| text.lines[s.line].start < at);
        let quote = |place: &QuotePlace| {
            let chosen = pick_quotes(
                sentences,
                vectors,
                first_from(place.start)..first_from(place.end),
            );
            SectionQuote {
                at_sample: place.start,
                picks: chosen
                    .into_iter()
                    .map(|at| Pick {
                        segment_id: text.lines[sentences[at].line].id.clone(),
                        text: sentences[at].text.clone(),
                        unknown: UnknownFields::new(),
                    })
                    .collect(),
                unknown: UnknownFields::new(),
            }
        };
        SectionQuotes {
            quotes: self.places.iter().map(quote).collect(),
            model_sha256: model_sha256.to_owned(),
            method_version: QUOTE_METHOD_VERSION,
            source_hash: self.source_hash.clone(),
            unknown: UnknownFields::new(),
        }
    }
}

impl SessionDoc {
    pub fn section_quotes(&self) -> Option<&SectionQuotes> {
        self.section_quotes.as_ref()
    }

    /// 代表文を付ける範囲。`method` は、今出している候補の選び方。
    ///
    /// 約束：
    ///   - 区切りの範囲は、次の区切りまで。まだ認めていない候補では分けない
    ///   - 候補の範囲は、次の区切りか次の候補まで
    pub fn quote_places(&self, method: SectionMethod) -> QuotePlaces {
        let sections: Vec<u64> = self.sections().iter().map(|s| s.at_sample).collect();
        let hints = section_hints(self, method);
        let hints: Vec<u64> = hints.iter().map(|h| h.at_sample).collect();
        let next = |all: &[u64], at: u64| {
            let later = all.iter().copied().filter(|other| *other > at);
            later.min().unwrap_or(u64::MAX)
        };
        let of_section = sections.iter().map(|at| QuotePlace {
            start: *at,
            end: next(&sections, *at),
        });
        let of_hint = hints.iter().map(|at| QuotePlace {
            start: *at,
            end: next(&sections, *at).min(next(&hints, *at)),
        });
        let mut places: Vec<QuotePlace> = of_section.chain(of_hint).collect();
        places.sort_by_key(|place| place.start);
        let ranges: Vec<String> = places
            .iter()
            .map(|place| format!("{}-{}", place.start, place.end))
            .collect();
        QuotePlaces {
            source_hash: fingerprint([
                text_fingerprint(&spoken_lines(self)).as_str(),
                &ranges.join(","),
            ]),
            places,
        }
    }

    /// 代表文が、今の本文・区切り・候補・選び方で作ったものか。区切りも候補も無ければ、作るものは無い
    pub fn has_fresh_section_quotes(&self, method: SectionMethod) -> bool {
        let now = self.quote_places(method);
        now.places.is_empty()
            || self.section_quotes().is_some_and(|quotes| {
                quotes.method_version == QUOTE_METHOD_VERSION
                    && quotes.source_hash == now.source_hash
            })
    }

    /// 端末の中で選んだ代表文を受け取る。
    ///
    /// 約束：
    ///   - 計算の間に本文・区切り・候補が変わっていたら、何も変えずに断る
    ///   - 本文と1文字でも違う文か、範囲の外の文が混ざっていたら、全部を断る
    ///   - 本文・区切り・題名・人の決めたことには触れない
    pub fn apply_section_quotes(
        &mut self,
        quotes: SectionQuotes,
        method: SectionMethod,
    ) -> Result<EditEffect, DomainError> {
        self.require_ready()?;
        let now = self.quote_places(method);
        if quotes.source_hash != now.source_hash {
            return Err(DomainError::InvalidState(
                "計算の間に、本文か区切りが変わりました".into(),
            ));
        }
        let lines = spoken_lines(self);
        let is_in_place = |quote: &SectionQuote| {
            let place = now.places.iter().find(|p| p.start == quote.at_sample);
            place.is_some_and(|place| {
                quote.picks.iter().all(|pick| {
                    let line = lines.iter().find(|(line, _)| *line.id() == pick.segment_id);
                    line.is_some_and(|(line, text)| {
                        (place.start..place.end).contains(&line.range().start())
                            && !pick.text.is_empty()
                            && text.contains(&pick.text)
                    })
                })
            })
        };
        if !quotes.quotes.iter().all(is_in_place) {
            return Err(DomainError::InvalidInput(
                "その区切りの本文に無い文が、代表文に混ざっています".into(),
            ));
        }
        if self.section_quotes() == Some(&quotes) {
            return Ok(EditEffect::Unchanged);
        }
        self.section_quotes = Some(quotes);
        self.bump();
        Ok(EditEffect::Changed)
    }

    /// 出す代表文。（区切りか候補の位置, 文）。文の無い所は入らない。
    ///
    /// 約束：どの文も、今の表示の一部と1文字も違わない。本文や区切りが変わって、
    /// 合わなくなった文と、その区切りの外に出た文は出さない（新しく選び直すまで、何も付かない）
    pub fn shown_section_quotes(&self) -> Vec<(u64, Vec<String>)> {
        let Some(quotes) = self.section_quotes() else {
            return Vec::new();
        };
        let lines = spoken_lines(self);
        let shown = quotes.quotes.iter().map(|quote| {
            let later = self.sections().iter().map(|s| s.at_sample);
            let end = later.filter(|at| *at > quote.at_sample).min();
            let range = quote.at_sample..end.unwrap_or(u64::MAX);
            let is_alive = |pick: &&Pick| {
                lines.iter().any(|(line, text)| {
                    *line.id() == pick.segment_id
                        && range.contains(&line.range().start())
                        && text.contains(&pick.text)
                })
            };
            let texts = quote.picks.iter().filter(is_alive);
            (quote.at_sample, texts.map(|p| p.text.clone()).collect())
        });
        shown
            .filter(|(_, texts): &(u64, Vec<String>)| !texts.is_empty())
            .collect()
    }
}
