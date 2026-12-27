//! つないだ AI が保存する物（要約・題名・話者の名前）を、議事録に1つの変更として入れる。
//!
//! 約束：人の欄（人が付けた話者の名前・人が直した要約・本文・メモ）は、引数にも戻り値にも無く、変えない

use std::collections::BTreeSet;

use super::segment::normalize_speaker;
use super::session::SessionDoc;
use super::speakers::SpeakerName;
use super::summary::{AutoSummary, SummaryScope};
use super::{DomainError, SegmentId, UnknownFields};

/// AI が話者1人に付けたい名前
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeakerIdea {
    /// その話者の行。番号は付け替わることがあるので、行で指す
    pub line: SegmentId,
    pub name: String,
}

impl SessionDoc {
    /// 約束：
    ///   - 止めて仕上がった議事録だけ。1つでもだめなら、全部を断って何も変えない
    ///   - 何か変われば `rev` は1つだけ進む。何も変わらなければ進まない
    ///   - 人が名前を付けた話者は変えない。前に AI が付けた名前は、新しい名前に替わる
    ///
    /// 返すのは、`names` のそれぞれを使ったか（人の名前があって使わなかった所が `false`）
    pub fn apply_from_ai(
        &mut self,
        autos: Vec<(SummaryScope, AutoSummary)>,
        names: &[SpeakerIdea],
        named_at: &str,
    ) -> Result<Vec<bool>, DomainError> {
        self.require_ready()?;
        let mut next = self.clone();
        if !autos.is_empty() {
            next.apply_summaries(autos)?;
        }
        let used = next.put_ai_names(names, named_at)?;
        if next.rev() == self.rev() && next.speakers_ai != self.speakers_ai {
            next.bump();
        }
        *self = next;
        Ok(used)
    }

    /// 話者に名前を付ける。`rev` は進めない。
    ///
    /// 約束：同じ人として見えている番号には、全部に付ける。その中に人の付けた名前が1つでもあれば、
    /// どれも変えない
    fn put_ai_names(
        &mut self,
        ideas: &[SpeakerIdea],
        named_at: &str,
    ) -> Result<Vec<bool>, DomainError> {
        // 途中の名前で相手を取り違えないよう、付ける番号を全部決めてから変える
        let book = self.speaker_book();
        let mut used = Vec::new();
        let mut wanted: Vec<(u32, String)> = Vec::new();
        for idea in ideas {
            let name = normalize_speaker(&idea.name)?
                .ok_or_else(|| DomainError::InvalidInput("話者の名前が空です".into()))?;
            let line = self
                .segment(&idea.line)
                .ok_or_else(|| DomainError::NotFound(format!("行 {}", idea.line)))?;
            let shown = book.written(line).ok_or_else(|| {
                DomainError::InvalidState("この行は、誰の声か分かっていません".into())
            })?;
            let is_same = |s: &_| book.written(s).is_some_and(|w| w.label == shown.label);
            let same = self.segments().iter().filter(|s| is_same(s));
            let (by_line, by_voice): (Vec<_>, Vec<_>) = same.partition(|s| s.speaker().is_some());
            let numbers: BTreeSet<u32> =
                by_voice.iter().filter_map(|s| book.number_of(s)).collect();
            let is_free =
                by_line.is_empty() && numbers.iter().all(|n| book.person_name_of(*n).is_none());
            used.push(is_free);
            if is_free {
                wanted.extend(numbers.into_iter().map(|n| (n, name.clone())));
            }
        }
        wanted.retain(|(number, name)| book.name_of(*number) != Some(name));
        let mut index = 0;
        self.speakers_ai.retain(|_| {
            index += 1;
            !wanted.iter().any(|(n, _)| book.is_ai_about(index - 1, *n))
        });
        for (number, name) in wanted {
            let lines = self.segments().iter();
            let evidence = lines
                .filter(|s| book.number_of(s) == Some(number))
                .map(|s| s.id().clone())
                .collect();
            self.speakers_ai.push(SpeakerName {
                name,
                evidence,
                edited_at: named_at.to_owned(),
                unknown: UnknownFields::new(),
            });
        }
        Ok(used)
    }
}
