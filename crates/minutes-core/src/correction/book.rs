//! 利用者の辞書そのもの：登録・直し・削除と、「出さない」と決めた候補（設計書 5.6）。
//!
//! ファイルには触らない。保存は `store/dictionary.rs` が行う。

use serde::{Deserialize, Serialize};

use super::dictionary::to_katakana;
use super::suggest::WordChange;
use crate::domain::session::{DictionaryEntry, DictionarySnapshot, Scope};
use crate::domain::{CourseId, DomainError, EntryId, UnknownFields};

pub const DICTIONARY_SCHEMA_VERSION: u32 = 1;
pub const MAX_WORD_CHARS: usize = 50;
/// 1語に付けられる読み・誤りの例の、それぞれの数
pub const MAX_WORDS_PER_ENTRY: usize = 30;

/// 辞書の1語の中身。
///
/// 約束（いつでも）：
///   - 表記・読み・誤りの例は1〜50文字で、前後に空白が無く、改行などを含まない
///   - 読みはかなだけ。読みと誤りの例を合わせて1つ以上ある。同じものは2つ無い
///   - 誤りの例に、正しい表記そのものは入らない
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryDraft {
    surface: String,
    readings: Vec<String>,
    variants: Vec<String>,
    scope: Scope,
    enabled: bool,
    for_listening: bool,
}

impl EntryDraft {
    pub fn new(
        surface: &str,
        readings: &[String],
        variants: &[String],
        scope: Scope,
        enabled: bool,
    ) -> Result<Self, DomainError> {
        let surface = one_word("正しい表記", surface)?
            .ok_or_else(|| refused("正しい表記を入れてください"))?;
        let readings = words("読み", readings, to_katakana)?;
        if let Some(bad) = readings.iter().find(|r| !r.chars().all(is_kana)) {
            return Err(refused(&format!(
                "読みは、ひらがなかカタカナで入れてください（「{bad}」）"
            )));
        }
        let mut variants = words("誤りの例", variants, str::to_owned)?;
        variants.retain(|variant| *variant != surface);
        if readings.is_empty() && variants.is_empty() {
            return Err(refused(
                "読みか、誤りの例を1つは入れてください。無いと、どの文字を直すか分かりません",
            ));
        }
        Ok(Self {
            surface,
            readings,
            variants,
            scope,
            enabled,
            for_listening: true,
        })
    }

    /// 聞き取りの単語帳にも入れるか。決めなければ入れる
    pub fn for_listening(self, for_listening: bool) -> Self {
        Self {
            for_listening,
            ..self
        }
    }
}

fn refused(why: &str) -> DomainError {
    DomainError::InvalidInput(why.to_owned())
}

fn is_kana(c: char) -> bool {
    matches!(c, 'ぁ'..='ゖ' | 'ァ'..='ヺ' | 'ー' | '・' | ' ' | '　')
}

/// 前後の空白を除く。空なら `None`
fn one_word(name: &str, raw: &str) -> Result<Option<String>, DomainError> {
    let word = raw.trim();
    let count = word.chars().count();
    if count > MAX_WORD_CHARS || word.chars().any(char::is_control) {
        return Err(refused(&format!(
            "{name}は{MAX_WORD_CHARS}文字まで、改行なしにしてください（今は{count}文字）"
        )));
    }
    Ok((!word.is_empty()).then(|| word.to_owned()))
}

/// 空のものと、`key` が同じものを除く
fn words(
    name: &str,
    raw: &[String],
    key: impl Fn(&str) -> String,
) -> Result<Vec<String>, DomainError> {
    let mut kept: Vec<String> = Vec::new();
    for raw in raw {
        if let Some(word) = one_word(name, raw)? {
            if !kept.iter().any(|k| key(k) == key(&word)) {
                kept.push(word);
            }
        }
    }
    if kept.len() > MAX_WORDS_PER_ENTRY {
        return Err(refused(&format!(
            "{name}は1語につき{MAX_WORDS_PER_ENTRY}個までです（今は{}個）",
            kept.len()
        )));
    }
    Ok(kept)
}

/// 利用者が「出さない」と決めた候補
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DismissedChange {
    #[serde(flatten)]
    pub change: WordChange,
    pub dismissed_at: String,
}

/// 利用者の辞書（`dictionary.json` の中身）。
///
/// 約束（いつでも）：
///   - 語が増えるのは、人が頼んだ時（`upsert`・`learn`）だけ
///   - 同じ範囲（全体、または同じ授業）の中で、同じ表記は1つ。1つの読み・誤りの例の
///     置き換え先も1つなので、どちらに直すかが必ず決まる
///   - 失敗した操作は何も変えない
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DictionaryBook {
    schema_version: u32,
    entries: Vec<DictionaryEntry>,
    #[serde(default)]
    dismissed: Vec<DismissedChange>,
    #[serde(flatten)]
    unknown: UnknownFields,
}

impl Default for DictionaryBook {
    fn default() -> Self {
        Self {
            schema_version: DICTIONARY_SCHEMA_VERSION,
            entries: Vec::new(),
            dismissed: Vec::new(),
            unknown: UnknownFields::new(),
        }
    }
}

impl DictionaryBook {
    pub fn schema_version(&self) -> u32 {
        self.schema_version
    }
    pub fn entries(&self) -> &[DictionaryEntry] {
        &self.entries
    }
    pub fn entry(&self, id: &EntryId) -> Option<&DictionaryEntry> {
        self.entries.iter().find(|e| e.id == *id)
    }

    /// 語を足す。同じ ID の語があれば、中身を入れ替える
    pub fn upsert(
        &mut self,
        id: EntryId,
        draft: EntryDraft,
        now: &str,
    ) -> Result<DictionaryEntry, DomainError> {
        self.refuse_clash(&id, &draft)?;
        let place = self.entries.iter().position(|e| e.id == id);
        let kept = place.map(|index| self.entries[index].clone());
        let entry = DictionaryEntry {
            id,
            surface: draft.surface,
            readings: draft.readings,
            variants: draft.variants,
            scope: draft.scope,
            enabled: draft.enabled,
            for_listening: draft.for_listening,
            created_at: kept
                .as_ref()
                .map_or_else(|| now.to_owned(), |e| e.created_at.clone()),
            unknown: kept.map(|e| e.unknown).unwrap_or_default(),
        };
        match place {
            Some(index) => self.entries[index] = entry.clone(),
            None => self.entries.push(entry.clone()),
        }
        Ok(entry)
    }

    pub fn delete(&mut self, id: &EntryId) -> Result<(), DomainError> {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != *id);
        if self.entries.len() == before {
            return Err(DomainError::NotFound("辞書の言葉".into()));
        }
        Ok(())
    }

    /// 人が認めた候補を、全体の辞書に入れる。同じ表記の語があれば、誤りの例に足す
    pub fn learn(
        &mut self,
        change: &WordChange,
        new_id: EntryId,
        now: &str,
    ) -> Result<DictionaryEntry, DomainError> {
        let same = |e: &&DictionaryEntry| e.scope == Scope::Global && e.surface == change.to.trim();
        let known = self.entries.iter().find(same).cloned();
        if let Some(off) = known.as_ref().filter(|e| !e.enabled) {
            return Err(refused(&format!(
                "「{}」は、辞書でオフになっています。辞書の画面でオンにしてから入れてください",
                off.surface
            )));
        }
        let for_listening = known.as_ref().is_none_or(|e| e.for_listening);
        let (id, readings, mut variants) = match known {
            Some(entry) => (entry.id, entry.readings, entry.variants),
            None => (new_id, Vec::new(), Vec::new()),
        };
        variants.push(change.from.clone());
        let draft = EntryDraft::new(&change.to, &readings, &variants, Scope::Global, true)?
            .for_listening(for_listening);
        let entry = self.upsert(id, draft, now)?;
        self.dismissed.retain(|d| d.change != *change);
        Ok(entry)
    }

    /// 候補を、これからは出さない
    pub fn dismiss(&mut self, change: WordChange, now: &str) {
        if !self.is_dismissed(&change) {
            self.dismissed.push(DismissedChange {
                change,
                dismissed_at: now.to_owned(),
            });
        }
    }

    /// 「出さない」を取り消す
    pub fn restore(&mut self, change: &WordChange) {
        self.dismissed.retain(|d| d.change != *change);
    }

    /// 候補として出してよいか。「出さない」と決めたものと、もう登録してあるものは出さない
    pub fn can_offer(&self, change: &WordChange, course: Option<&CourseId>) -> bool {
        let is_known = |entry: &DictionaryEntry| {
            applies_to(&entry.scope, course)
                && entry.surface == change.to
                && has_word(entry, &change.from)
        };
        !self.is_dismissed(change) && !self.entries.iter().any(is_known)
    }

    fn is_dismissed(&self, change: &WordChange) -> bool {
        self.dismissed.iter().any(|d| d.change == *change)
    }

    fn refuse_clash(&self, id: &EntryId, draft: &EntryDraft) -> Result<(), DomainError> {
        let others = || {
            self.entries
                .iter()
                .filter(|e| e.id != *id && e.scope == draft.scope)
        };
        if let Some(same) = others().find(|e| e.surface == draft.surface) {
            return Err(refused(&format!(
                "「{}」は、もう登録されています。そちらを直してください",
                same.surface
            )));
        }
        for word in &draft.variants {
            if let Some(other) = others().find(|e| e.variants.contains(word)) {
                return Err(already_used(word, &other.surface));
            }
        }
        for word in &draft.readings {
            let sounds_same = |r: &String| to_katakana(r) == to_katakana(word);
            if let Some(other) = others().find(|e| e.readings.iter().any(sounds_same)) {
                return Err(already_used(word, &other.surface));
            }
        }
        Ok(())
    }
}

fn already_used(word: &str, surface: &str) -> DomainError {
    refused(&format!(
        "「{word}」は、もう「{surface}」に直すことになっています。どちらかにしてください"
    ))
}

fn has_word(entry: &DictionaryEntry, word: &str) -> bool {
    entry.variants.iter().any(|v| v == word)
        || entry
            .readings
            .iter()
            .any(|r| to_katakana(r) == to_katakana(word))
}

fn applies_to(scope: &Scope, course: Option<&CourseId>) -> bool {
    match scope {
        Scope::Global => true,
        Scope::Course { id } => course == Some(id),
    }
}

/// 議事録に当てる辞書の写しを取る。
///
/// 約束：入るのは、オンの語のうち、全体のものと、その議事録の授業のものだけ
pub fn snapshot_for(
    entries: &[DictionaryEntry],
    course: Option<&CourseId>,
    taken_at: String,
) -> DictionarySnapshot {
    DictionarySnapshot {
        taken_at,
        entries: entries
            .iter()
            .filter(|e| e.enabled && applies_to(&e.scope, course))
            .cloned()
            .collect(),
        unknown: UnknownFields::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2026-12-24T10:30:00+09:00";

    fn id(n: u32) -> EntryId {
        EntryId::new(format!("{n:026}")).unwrap()
    }
    fn course(n: u32) -> CourseId {
        CourseId::new(format!("{n:026}")).unwrap()
    }
    fn own(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| (*w).to_owned()).collect()
    }
    fn draft(
        surface: &str,
        readings: &[&str],
        variants: &[&str],
    ) -> Result<EntryDraft, DomainError> {
        EntryDraft::new(surface, &own(readings), &own(variants), Scope::Global, true)
    }
    fn change(from: &str, to: &str) -> WordChange {
        WordChange {
            from: from.into(),
            to: to.into(),
        }
    }

    #[test]
    fn entry_limits() {
        let max = "ア".repeat(MAX_WORD_CHARS);
        assert!(draft(&max, &[&max], &[]).is_ok());
        assert!(draft(&format!("{max}ア"), &["ア"], &[]).is_err());
        assert!(draft("Haas", &[&format!("{max}ア")], &[]).is_err());
        assert!(draft(" ", &["ハース"], &[]).is_err(), "表記が空");
        assert!(draft("Haas", &[], &[" "]).is_err(), "直す文字が無い");
        assert!(draft("Haas", &[], &["Haas"]).is_err(), "表記と同じだけ");
        assert!(draft("Haas", &["葉須"], &[]).is_err(), "読みに漢字");
        assert!(draft("Haas", &[], &["一\n二"]).is_err());
        let many: Vec<String> = (0..=MAX_WORDS_PER_ENTRY)
            .map(|n| format!("誤{n}"))
            .collect();
        let with = |words: &[String]| EntryDraft::new("Haas", &[], words, Scope::Global, true);
        assert!(with(&many[1..]).is_ok() && with(&many).is_err());

        let tidy = draft(" Haas ", &["ハース", "はーす", ""], &[" ハウス ", "ハウス"]).unwrap();
        assert_eq!(tidy.surface, "Haas");
        assert_eq!(tidy.readings, ["ハース"]);
        assert_eq!(tidy.variants, ["ハウス"]);
    }

    #[test]
    fn one_word_never_has_two_destinations_in_the_same_scope() {
        let mut book = DictionaryBook::default();
        book.upsert(id(1), draft("Haas", &["ハース"], &["ハウス"]).unwrap(), NOW)
            .unwrap();
        let before = book.clone();
        for clash in [
            draft("Haas", &["ハアス"], &[]),
            draft("house", &["はーす"], &[]),
            draft("house", &[], &["ハウス"]),
        ] {
            assert!(book.upsert(id(2), clash.unwrap(), NOW).is_err());
        }
        assert_eq!(book, before, "断られたら何も変えない");

        // 授業の辞書なら、同じ読みを別の表記にできる
        let mut in_course = draft("house", &["ハース"], &[]).unwrap();
        in_course.scope = Scope::Course { id: course(9) };
        book.upsert(id(2), in_course, NOW).unwrap();

        // 自分自身とはぶつからない。作った時刻は残る
        let changed = book
            .upsert(id(1), draft("Haas", &["ハース"], &[]).unwrap(), "後")
            .unwrap();
        assert_eq!(changed.created_at, NOW);
        assert_eq!(book.entries().len(), 2);
        assert!(book.delete(&id(3)).is_err());
        book.delete(&id(1)).unwrap();
        assert!(book.entry(&id(1)).is_none());
    }

    #[test]
    fn only_accepted_changes_get_in_and_dismissed_ones_stay_out() {
        let mut book = DictionaryBook::default();
        let good = change("ハウス", "Haas");
        let bad = change("テレビ", "Haas");
        assert!(book.can_offer(&good, None) && book.entries().is_empty());

        book.dismiss(bad.clone(), NOW);
        book.dismiss(bad.clone(), NOW);
        assert_eq!(book.dismissed.len(), 1);
        assert!(!book.can_offer(&bad, None));
        assert!(book.entries().is_empty(), "断っても登録はされない");

        book.learn(&good, id(1), NOW).unwrap();
        assert!(!book.can_offer(&good, None), "登録済みは出さない");
        book.learn(&change("ハーズ", "Haas"), id(2), NOW).unwrap();
        assert_eq!(book.entries().len(), 1, "同じ表記には足す");
        assert_eq!(book.entries()[0].variants, ["ハウス", "ハーズ"]);

        // 考え直して入れたら、「出さない」は消える
        book.learn(&bad, id(3), NOW).unwrap();
        assert!(book.dismissed.is_empty());
        assert!(book.learn(&change("ハウス", "house"), id(4), NOW).is_err());

        book.dismiss(good.clone(), NOW);
        book.restore(&good);
        assert!(book.dismissed.is_empty());
    }

    #[test]
    fn learning_does_not_turn_a_word_back_on() {
        let mut book = DictionaryBook::default();
        let mut off = draft("Haas", &["ハース"], &[]).unwrap();
        off.enabled = false;
        book.upsert(id(1), off, NOW).unwrap();
        let before = book.clone();
        assert!(book.learn(&change("ハウス", "Haas"), id(2), NOW).is_err());
        assert_eq!(book, before);
    }

    #[test]
    fn a_snapshot_takes_only_what_applies_to_the_session() {
        let mut book = DictionaryBook::default();
        let add = |book: &mut DictionaryBook, n: u32, scope: Scope, enabled: bool| {
            let words = own(&[&format!("誤{n}")]);
            let draft = EntryDraft::new(&format!("語{n}"), &[], &words, scope, enabled).unwrap();
            book.upsert(id(n), draft, NOW).unwrap();
        };
        add(&mut book, 1, Scope::Global, true);
        add(&mut book, 2, Scope::Global, false);
        add(&mut book, 3, Scope::Course { id: course(8) }, true);
        add(&mut book, 4, Scope::Course { id: course(9) }, true);
        let taken = |c: Option<&CourseId>| -> Vec<String> {
            let snapshot = snapshot_for(book.entries(), c, NOW.into());
            snapshot.entries.into_iter().map(|e| e.surface).collect()
        };
        assert_eq!(taken(None), ["語1"]);
        assert_eq!(taken(Some(&course(8))), ["語1", "語3"]);
    }

    #[test]
    fn fields_from_a_newer_app_survive() {
        let mut book = DictionaryBook::default();
        book.learn(&change("ハウス", "Haas"), id(1), NOW).unwrap();
        book.dismiss(change("テレビ", "Haas"), NOW);
        let mut json = serde_json::to_value(&book).unwrap();
        json["later"] = 1.into();
        json["entries"][0]["source"] = "learned".into();
        let mut read: DictionaryBook = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(&read).unwrap(), json);
        read.learn(&change("ハーズ", "Haas"), id(2), NOW).unwrap();
        let after = serde_json::to_value(&read).unwrap();
        assert_eq!(after["entries"][0]["source"], "learned");
    }
}
