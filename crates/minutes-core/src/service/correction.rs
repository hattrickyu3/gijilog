//! 辞書と一括修正の受け口（設計書 5.6・7.4）。
//!
//! 辞書を変えるのも、一括修正を当てるのも、人が頼んだ時だけ。候補は見せるだけで、勝手には入れない。

use serde::{Deserialize, Serialize};

use super::library::line;
use super::{locked, store_error, MinutesService};
use crate::actor::{app_error, CorrectionReply, ReapplyReply};
use crate::correction::book::{DictionaryBook, EntryDraft};
use crate::correction::rules::{preview, CorrectionPreview, Replacement};
use crate::correction::suggest::{
    changes_by_hand, suggest_for_line, CorrectionSuggestion, WordChange,
};
use crate::domain::session::{DictionaryEntry, Scope, SessionDoc};
use crate::domain::time::SampleRange;
use crate::domain::view::AppError;
use crate::domain::{DomainError, EntryId, RuleId, SegmentId};
use crate::engine::haas::SpellingCheck;
use crate::engine::vocabulary::MIN_WORD_CHARS;
use crate::store::courses::normalize_course_name;

/// 辞書を読めないまま録音を始めた時の知らせの印
pub const DICTIONARY_UNREADABLE_CODE: &str = "DICTIONARY_UNREADABLE";
const UNKNOWN_COURSE: &str = "（名前の分からない授業）";

/// 辞書の1語（画面に渡す形）
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct DictionaryEntryView {
    pub id: String,
    /// 正しい表記
    pub surface: String,
    pub readings: Vec<String>,
    /// 認識が実際に書いた誤り
    pub variants: Vec<String>,
    /// この授業だけで使う。null は全体
    pub course_name: Option<String>,
    pub enabled: bool,
    /// 聞き取りにも使うと決めてあるか
    pub for_listening: bool,
    /// 聞き取りで実際に使える言葉か
    pub listening: ListeningUse,
    pub created_at: String,
}

/// 辞書の言葉が、聞き取りで使えるか。使えなくても、置き換えには使う
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum ListeningUse {
    Usable,
    /// 表記も読みも短すぎる
    TooShort,
    /// 聞き取りモデルの知らない文字が入っている
    UnknownLetters,
}

/// 登録・直しの依頼
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct DictionaryEntryInput {
    /// null なら新しく足す
    pub id: Option<String>,
    pub surface: String,
    pub readings: Vec<String>,
    pub variants: Vec<String>,
    pub course_name: Option<String>,
    pub enabled: bool,
    pub for_listening: bool,
}

/// 「辞書に入れませんか」の候補
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct DictionaryCandidate {
    pub from: String,
    pub to: String,
    /// 人が同じように直した行の数
    pub lines: usize,
}

/// 一括修正を当てる範囲。両端の行を含む
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct LineSpan {
    pub first_segment_id: String,
    pub last_segment_id: String,
}

impl MinutesService {
    // ---- 辞書 ----

    /// 登録した順
    pub fn dictionary_entries(&self) -> Result<Vec<DictionaryEntryView>, AppError> {
        let book = self.read_dictionary()?;
        Ok(book.entries().iter().map(|e| self.entry_view(e)).collect())
    }

    /// 言葉を足す、または直す。録音中の議事録にはすぐ効く
    pub fn save_dictionary_entry(
        &self,
        input: &DictionaryEntryInput,
    ) -> Result<DictionaryEntryView, AppError> {
        let id = match &input.id {
            Some(id) => EntryId::new(id.as_str()).map_err(app_error)?,
            None => self.new_entry_id()?,
        };
        let draft = |scope: Scope| {
            EntryDraft::new(
                &input.surface,
                &input.readings,
                &input.variants,
                scope,
                input.enabled,
            )
            .map(|draft| draft.for_listening(input.for_listening))
            .map_err(app_error)
        };
        // 言葉がだめなら、授業を足す前に断る
        draft(Scope::Global)?;
        let course_name =
            normalize_course_name(input.course_name.as_deref().unwrap_or("")).map_err(app_error)?;
        let now = self.ports.actor.clock.now_rfc3339();
        let entry = self.change_dictionary(|book| {
            let kept = book.entry(&id);
            if input.id.is_some() && kept.is_none() {
                return Err(app_error(DomainError::NotFound("辞書の言葉".into())));
            }
            let scope = match (kept, course_name) {
                // 範囲を変えていなければ、そのまま（授業の名前が分からなくなっていても）
                (Some(kept), name) if self.scope_name(&kept.scope) == name => kept.scope.clone(),
                (_, Some(name)) => Scope::Course {
                    id: self.course_named(&name)?,
                },
                (_, None) => Scope::Global,
            };
            book.upsert(id, draft(scope)?, &now).map_err(app_error)
        })?;
        Ok(self.entry_view(&entry))
    }

    pub fn delete_dictionary_entry(&self, entry_id: &str) -> Result<(), AppError> {
        let id = EntryId::new(entry_id).map_err(app_error)?;
        self.change_dictionary(|book| book.delete(&id).map_err(app_error))
    }

    /// この議事録で人が直した言葉のうち、まだ辞書に無く、断られてもいないもの
    pub fn dictionary_candidates(
        &self,
        session_id: &str,
    ) -> Result<Vec<DictionaryCandidate>, AppError> {
        let doc = self.read_doc(session_id)?;
        let book = self.read_dictionary()?;
        Ok(changes_by_hand(&doc)
            .into_iter()
            .filter(|(change, _)| book.can_offer(change, doc.course_id()))
            .map(|(WordChange { from, to }, lines)| DictionaryCandidate { from, to, lines })
            .collect())
    }

    /// 人が認めた候補を、辞書に入れる
    pub fn accept_candidate(&self, change: &WordChange) -> Result<DictionaryEntryView, AppError> {
        let id = self.new_entry_id()?;
        let now = self.ports.actor.clock.now_rfc3339();
        let entry =
            self.change_dictionary(|book| book.learn(change, id, &now).map_err(app_error))?;
        Ok(self.entry_view(&entry))
    }

    /// 候補を断る。どの議事録でも、同じ候補はもう出さない
    pub fn dismiss_candidate(&self, change: WordChange) -> Result<(), AppError> {
        let now = self.ports.actor.clock.now_rfc3339();
        self.change_dictionary(|book| {
            book.dismiss(change, &now);
            Ok(())
        })
    }

    /// 「出さない」を取り消す
    pub fn restore_candidate(&self, change: &WordChange) -> Result<(), AppError> {
        self.change_dictionary(|book| {
            book.restore(change);
            Ok(())
        })
    }

    /// 今の辞書を、この議事録に当て直す
    pub fn reapply_dictionary(&self, session_id: &str) -> Result<ReapplyReply, AppError> {
        let handle = self.writer(session_id)?;
        handle.use_dictionary(self.dictionary_words()?)
    }

    pub(super) fn dictionary_words(&self) -> Result<Vec<DictionaryEntry>, AppError> {
        Ok(self.read_dictionary()?.entries().to_vec())
    }

    /// 始まる録音に、今の辞書を渡す。読めなければ知らせて、辞書なしで録音を続ける
    pub(super) fn give_dictionary(&self, doc: &mut SessionDoc) {
        match self.read_dictionary() {
            Ok(book) => {
                let now = self.ports.actor.clock.now_rfc3339();
                doc.use_dictionary(book.entries(), now);
            }
            Err(error) => self.warn(
                DICTIONARY_UNREADABLE_CODE,
                format!(
                    "辞書を読めないので、辞書を使わずに録音しています。{}",
                    error.message
                ),
                Some(doc.id().to_string()),
            ),
        }
    }

    /// 辞書か授業が変わったことを、動いている議事録に伝える。録音の途中のものだけが従う。
    ///
    /// 約束：渡すのは、伝える順番が来た時の最新の辞書（古い辞書で上書きしない）
    pub(super) fn tell_dictionary(&self) {
        let running = locked(&self.running);
        if running.recording.is_none() {
            return;
        }
        if let Ok(book) = self.read_dictionary() {
            for session in running.sessions.values() {
                session.handle().follow_dictionary(book.entries().to_vec());
            }
        }
    }

    fn read_dictionary(&self) -> Result<DictionaryBook, AppError> {
        locked(&self.dictionary).load().map_err(store_error)
    }

    /// 辞書を変えて保存する。書けてから成功を返し、失敗したら辞書は前のまま
    fn change_dictionary<T>(
        &self,
        change: impl FnOnce(&mut DictionaryBook) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let result = {
            let store = locked(&self.dictionary);
            let before = store.load().map_err(store_error)?;
            let mut book = before.clone();
            let result = change(&mut book)?;
            if book != before {
                store.save(&book).map_err(store_error)?;
            }
            result
        };
        self.tell_dictionary();
        Ok(result)
    }

    fn new_entry_id(&self) -> Result<EntryId, AppError> {
        EntryId::new(self.ports.actor.ids.next_id()).map_err(app_error)
    }

    fn scope_name(&self, scope: &Scope) -> Option<String> {
        match scope {
            Scope::Global => None,
            Scope::Course { id } => Some(
                self.courses
                    .name_of(id)
                    .unwrap_or_else(|| UNKNOWN_COURSE.into()),
            ),
        }
    }

    fn entry_view(&self, entry: &DictionaryEntry) -> DictionaryEntryView {
        DictionaryEntryView {
            id: entry.id.to_string(),
            surface: entry.surface.clone(),
            readings: entry.readings.clone(),
            variants: entry.variants.clone(),
            course_name: self.scope_name(&entry.scope),
            enabled: entry.enabled,
            for_listening: entry.for_listening,
            listening: self.listening_use(entry),
            created_at: entry.created_at.clone(),
        }
    }

    /// 表記か読みのどれか1つでも使えれば、使える言葉とする。
    /// モデルがまだ無ければ、文字の数だけで決める
    fn listening_use(&self, entry: &DictionaryEntry) -> ListeningUse {
        let spellings = || std::iter::once(&entry.surface).chain(&entry.readings);
        let is_long =
            |word: &&String| word.chars().filter(|c| !c.is_whitespace()).count() >= MIN_WORD_CHARS;
        if !spellings().any(|word| is_long(&word)) {
            return ListeningUse::TooShort;
        }
        let can_write =
            self.with_spelling_check(|check| spellings().any(|word| check.can_listen_for(word)));
        match can_write {
            Some(false) => ListeningUse::UnknownLetters,
            Some(true) | None => ListeningUse::Usable,
        }
    }

    /// 選んでいるモデルの文字の表で調べる。モデルが使えなければ `None`
    fn with_spelling_check<T>(&self, look: impl FnOnce(&SpellingCheck) -> T) -> Option<T> {
        let variant = locked(&self.settings).model_variant;
        let mut spelling = locked(&self.spelling);
        if spelling.as_ref().is_none_or(|(kept, _)| *kept != variant) {
            let model = self.known_model(variant).ok()?;
            let path = self.models.verified_path(&model.file()).ok()?;
            *spelling = Some((variant, SpellingCheck::load(&path).ok()?));
        }
        spelling.as_ref().map(|(_, check)| look(check))
    }

    // ---- 一括修正 ----

    /// 直したばかりの1行から、ほかの行も直す提案を作る
    pub fn suggest_corrections(
        &self,
        session_id: &str,
        segment_id: &str,
    ) -> Result<Vec<CorrectionSuggestion>, AppError> {
        Ok(suggest_for_line(
            &self.read_doc(session_id)?,
            &line(segment_id)?,
        ))
    }

    /// 当てたらどこが変わるかを調べる。議事録は変えない
    pub fn preview_correction(
        &self,
        session_id: &str,
        from: &str,
        to: &str,
        span: Option<&LineSpan>,
    ) -> Result<CorrectionPreview, AppError> {
        let doc = self.read_doc(session_id)?;
        let replacement = Replacement::new(from, to, samples_of(&doc, span)?).map_err(app_error)?;
        Ok(preview(&doc, &replacement))
    }

    /// 一括修正を当てる。返す数は、実際に変わった行と所の数
    pub fn apply_correction(
        &self,
        session_id: &str,
        from: &str,
        to: &str,
        span: Option<&LineSpan>,
        excluded: &[String],
    ) -> Result<CorrectionReply, AppError> {
        let handle = self.writer(session_id)?;
        let samples = samples_of(&handle.copy()?, span)?;
        let replacement = Replacement::new(from, to, samples).map_err(app_error)?;
        let excluded: Vec<SegmentId> = excluded
            .iter()
            .map(|id| line(id))
            .collect::<Result<_, _>>()?;
        handle.add_rule(replacement, excluded)
    }

    /// 一括修正を取り消す
    pub fn remove_correction(&self, session_id: &str, rule_id: &str) -> Result<u64, AppError> {
        let id = RuleId::new(rule_id).map_err(app_error)?;
        self.writer(session_id)?.remove_rule(&id)
    }

    /// 読むだけの写し。書き手がいればそこから、いなければファイルから
    fn read_doc(&self, session_id: &str) -> Result<SessionDoc, AppError> {
        match self.live(session_id) {
            Some(handle) => handle.copy(),
            None => Ok(self.load(session_id)?.doc),
        }
    }
}

/// 両端の行から、音の範囲を求める。逆の順に渡されても同じ範囲になる
fn samples_of(doc: &SessionDoc, span: Option<&LineSpan>) -> Result<Option<SampleRange>, AppError> {
    let Some(span) = span else {
        return Ok(None);
    };
    let range_of = |raw: &str| {
        let id = line(raw)?;
        doc.segment(&id)
            .map(|segment| segment.range())
            .ok_or_else(|| app_error(DomainError::NotFound(format!("行 {id}"))))
    };
    let (a, b) = (
        range_of(&span.first_segment_id)?,
        range_of(&span.last_segment_id)?,
    );
    SampleRange::new(a.start().min(b.start()), a.end().max(b.end()))
        .map(Some)
        .map_err(app_error)
}
