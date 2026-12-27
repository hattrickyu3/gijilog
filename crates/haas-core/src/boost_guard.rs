//! Added for Gijilog (not part of the upstream Haas Voice sources).
//!
//! 見張り：ふつうの結果と、加点した結果を比べ、登録した語が丸ごと現れた違いだけを採る。
//! 公式実装 Haas-ASR（Apache-2.0、`e8764a8`）の `ondevice/onnx/boosting.py` の `Vocabulary.find`・
//! `guarded`・`has_speech` を Rust に写した。文字の比べ方は、Python の `difflib.SequenceMatcher` と同じ。
//!
//! 公式と違う所：
//!   - ふつうの結果のその場所が、すでに別の登録語なら変えない（それを含む、より長い登録語になる時は変える）
//!   - 音に無理のある語は採らない（`Strains`）。公式の見張りは文字だけを見るので、「アンテナ」と話した所が、
//!     登録した「アンプル」になっても通ってしまう
//!   - 採った後の文でも、その語が丸ごと残ることを確かめる（前後の文字とつながって崩れるなら採らない）
//!   - 読みで当たった所は書き換えない。表記と大文字・全角だけが違う所は、登録した表記にそろえる

use std::collections::HashMap;

use crate::boost::{kana_as_katakana, VocabularyWord};

/// 話し声とみなす、0.03秒ごとの音の大きさの下限
const SPEECH_RMS: f32 = 0.012;
const SPEECH_FRAME: usize = 480;
const PUNCTUATION: &str = "、。？！?!,.";
/// ふつうの結果に何も無い所へ、語だけを丸ごと足せる長さ
const MAX_WHOLE_INSERT: usize = 2;
const MAX_EXTRA_BOOSTED: usize = 3;
const MAX_EXTRA_PLAIN: usize = 4;

/// 無理の度合い：加点なしなら選んでいた文字と、選んだ文字との点数の差。
/// 語の中に、これを超える文字が1つでもあれば採らない。決め方は docs/MEASUREMENTS.md
pub const MAX_STRAIN: f32 = 3.5;

/// 加点した結果の、文字のかたまりごとの無理の度合い。
///
/// 約束：（終わりの位置, 度合い）が前から順に並ぶ。位置は文字の番号
#[derive(Debug, Clone, Default)]
pub struct Strains(pub Vec<(usize, f32)>);

impl Strains {
    /// `start` から `end` までの文字に関わる、最も大きな度合い
    fn worst_in(&self, start: usize, end: usize) -> f32 {
        let mut from = 0;
        let mut worst = 0.0f32;
        for (to, strain) in &self.0 {
            if from < end && *to > start {
                worst = worst.max(*strain);
            }
            from = *to;
        }
        worst
    }
}

/// 全角の英数字と記号を半角に、大文字を小文字にする
fn fold(c: char) -> char {
    let c = match c {
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
        '\u{3000}' => return ' ',
        _ => c,
    };
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(one), None) => one,
        _ => c,
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Script {
    Latin,
    Digit,
    Kana,
    Kanji,
    Other(char),
}

fn script(c: char) -> Script {
    match c {
        'a'..='z' | 'A'..='Z' => Script::Latin,
        _ if c.is_numeric() => Script::Digit,
        '\u{3040}'..='\u{309f}' | '\u{30a0}'..='\u{30ff}' => Script::Kana,
        '\u{3400}'..='\u{9fff}' | '々' => Script::Kanji,
        _ => Script::Other(c),
    }
}
fn is_latin(c: char) -> bool {
    script(c) == Script::Latin
}
fn is_katakana(c: char) -> bool {
    ('\u{30a1}'..='\u{30fa}').contains(&c)
}
fn continues_katakana(c: char) -> bool {
    is_katakana(c) || c == 'ー'
}
/// `end` の直前が、カタカナ語の途中か（のばす音は、その前の文字で決める）
fn ends_in_katakana(chars: &[char], end: usize) -> bool {
    let before = chars[..end].iter().rev().find(|c| **c != 'ー');
    before.is_some_and(|c| is_katakana(*c))
}

/// 登録語の、探すための形
struct Form {
    chars: Vec<char>,
    /// ここに空白が挟まっていてもよい（文字の種類が変わる所）
    gaps: Vec<usize>,
    word: usize,
    /// 正しい表記そのものか（読みではなく）
    is_surface: bool,
}

impl Form {
    fn new(spelling: &str, word: usize, is_surface: bool) -> Self {
        let mut chars: Vec<char> = Vec::new();
        let mut gaps = Vec::new();
        for c in spelling.chars() {
            if c.is_whitespace() {
                if !chars.is_empty() {
                    gaps.push(chars.len());
                }
                continue;
            }
            let c = fold(c);
            if chars.last().is_some_and(|last| script(*last) != script(c)) {
                gaps.push(chars.len());
            }
            chars.push(c);
        }
        Self {
            chars,
            gaps,
            word,
            is_surface,
        }
    }

    /// `start` から当たれば、終わりの位置。英単語やカタカナ語の途中には当てない
    fn matches_at(&self, text: &[char], start: usize) -> Option<usize> {
        let first = *self.chars.first()?;
        let last = *self.chars.last()?;
        if is_latin(first) && start > 0 && is_latin(text[start - 1]) {
            return None;
        }
        if is_katakana(first) && ends_in_katakana(text, start) {
            return None;
        }
        let mut at = start;
        for (index, c) in self.chars.iter().enumerate() {
            if self.gaps.contains(&index) {
                while text.get(at).is_some_and(|c| c.is_whitespace()) {
                    at += 1;
                }
            }
            if text.get(at) != Some(c) {
                return None;
            }
            at += 1;
        }
        let after = text.get(at).copied();
        if is_latin(last) && after.is_some_and(is_latin) {
            return None;
        }
        if ends_in_katakana(text, at) && after.is_some_and(continues_katakana) {
            return None;
        }
        Some(at)
    }
}

/// 文の中で見つかった登録語。位置は文字の番号
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoundWord {
    pub start: usize,
    pub end: usize,
    pub word: usize,
    is_surface: bool,
}

/// 登録語を文から探す道具。左から、当たる中で最も長い語を選ぶ
pub struct WordFinder {
    words: Vec<VocabularyWord>,
    /// 最初の文字ごとの形。長い順
    forms: HashMap<char, Vec<Form>>,
}

impl WordFinder {
    pub fn new(words: &[VocabularyWord]) -> Self {
        let mut all: Vec<Form> = Vec::new();
        let mut add = |form: Form| {
            if form.chars.is_empty() {
                return;
            }
            let same = |f: &&mut Form| f.word == form.word && f.chars == form.chars;
            match all.iter_mut().find(same) {
                Some(kept) => {
                    let is_surface = kept.is_surface || form.is_surface;
                    *kept = Form { is_surface, ..form };
                }
                None => all.push(form),
            }
        };
        for (index, word) in words.iter().enumerate() {
            for reading in &word.readings {
                add(Form::new(reading, index, false));
                add(Form::new(&kana_as_katakana(reading), index, false));
            }
            add(Form::new(&word.surface, index, true));
            add(Form::new(&kana_as_katakana(&word.surface), index, false));
        }
        all.sort_by_key(|form| std::cmp::Reverse(form.chars.len()));
        let mut forms: HashMap<char, Vec<Form>> = HashMap::new();
        for form in all {
            forms.entry(form.chars[0]).or_default().push(form);
        }
        Self {
            words: words.to_vec(),
            forms,
        }
    }

    pub fn find(&self, text: &[char]) -> Vec<FoundWord> {
        let folded: Vec<char> = text.iter().copied().map(fold).collect();
        let mut found = Vec::new();
        let mut at = 0;
        while at < folded.len() {
            let forms = self.forms.get(&folded[at]).into_iter().flatten();
            let hit = forms
                .filter_map(|form| form.matches_at(&folded, at).map(|end| (form, end)))
                .find(|(_, end)| *end > at);
            match hit {
                Some((form, end)) => {
                    found.push(FoundWord {
                        start: at,
                        end,
                        word: form.word,
                        is_surface: form.is_surface,
                    });
                    at = end;
                }
                None => at += 1,
            }
        }
        found
    }

    /// 採る文字を決める。
    ///
    /// 約束：
    ///   - `plain` と違う所には、返す文の中で必ず登録語が丸ごとある（違いは語の一部か、語に接した文字）
    ///   - `plain` に何も無ければ、何も足さない
    ///   - `plain` のその場所がすでに別の登録語なら、変えない（それを含む長い登録語になる時を除く）
    ///   - `strains` で `MAX_STRAIN` を超える語は採らない
    pub fn choose(&self, plain: &str, boosted: &str, strains: &Strains) -> String {
        if plain.is_empty() {
            return String::new();
        }
        let plain: Vec<char> = plain.chars().collect();
        let boosted: Vec<char> = boosted.chars().collect();
        let kept = if plain == boosted {
            plain
        } else {
            self.guarded(&plain, &boosted, Some(strains)).0
        };
        self.with_registered_spelling(&kept)
    }

    /// 大文字・小文字や全角・半角だけが違う所を、登録した表記にそろえる
    fn with_registered_spelling(&self, text: &[char]) -> String {
        let mut out = String::new();
        let mut done = 0;
        for hit in self.find(text).iter().filter(|hit| hit.is_surface) {
            out.extend(&text[done..hit.start]);
            out.push_str(&self.words[hit.word].surface);
            done = hit.end;
        }
        out.extend(&text[done..]);
        out
    }

    /// 採った後の文と、採った所の一覧。`strains` が無ければ、公式の見張りと同じ動きをする（突き合わせ用）
    fn guarded(
        &self,
        plain: &[char],
        boosted: &[char],
        strains: Option<&Strains>,
    ) -> (Vec<char>, Vec<Taken>) {
        let changes = opcodes(plain, boosted);
        let mut spans: Vec<Span> = self
            .find(boosted)
            .into_iter()
            .filter_map(|hit| {
                let mut touched = (0..changes.len()).filter(|k| changes[*k].touches(&hit));
                let first = touched.next()?;
                Some(Span {
                    first,
                    last: touched.next_back().unwrap_or(first),
                    hits: vec![hit],
                })
            })
            .collect();
        spans.sort_by_key(|span| span.first);
        let mut merged: Vec<Span> = Vec::new();
        for span in spans {
            match merged.last_mut().filter(|last| span.first <= last.last) {
                Some(last) => {
                    last.last = last.last.max(span.last);
                    last.hits.extend(span.hits);
                }
                None => merged.push(span),
            }
        }
        let accepted: Vec<Span> = merged
            .into_iter()
            .filter(|span| {
                let (before, after) = span.ranges(&changes);
                let sounds_right = |hit: &FoundWord| {
                    strains.is_none_or(|s| s.worst_in(hit.start, hit.end) <= MAX_STRAIN)
                };
                span.hits.iter().all(sounds_right)
                    && self.is_plausible(
                        &plain[before],
                        &boosted[after.clone()],
                        &after,
                        &span.hits,
                    )
            })
            .collect();
        if strains.is_some() {
            self.keep_whole_words(plain, boosted, &changes, accepted)
        } else {
            assemble(plain, boosted, &changes, &accepted)
        }
    }

    /// 公式には無い確かめ。採った後の文でも、採った語が丸ごと残り、ふつうの結果にあった別の登録語が
    /// 消えていないことを確かめる。崩れる所は採らない
    fn keep_whole_words(
        &self,
        plain: &[char],
        boosted: &[char],
        changes: &[Change],
        mut accepted: Vec<Span>,
    ) -> (Vec<char>, Vec<Taken>) {
        let plain_hits = self.find(plain);
        accepted.retain(|span| {
            let (before, _) = span.ranges(changes);
            plain_hits
                .iter()
                .filter(|hit| hit.start < before.end && hit.end > before.start)
                .all(|hit| {
                    self.is_still_there(&plain[hit.start..hit.end], hit, boosted, &span.hits)
                })
        });
        loop {
            let (out, taken) = assemble(plain, boosted, changes, &accepted);
            let out_hits = self.find(&out);
            let is_whole: Vec<bool> = accepted
                .iter()
                .zip(&taken)
                .map(|(span, place)| {
                    let (_, after) = span.ranges(changes);
                    span.hits.iter().all(|hit| {
                        out_hits.iter().any(|now| {
                            now.word == hit.word
                                && now.start + after.start == place.after.start + hit.start
                                && now.end + after.start == place.after.start + hit.end
                        })
                    })
                })
                .collect();
            if is_whole.iter().all(|whole| *whole) {
                let lost = plain_hits.iter().any(|hit| {
                    !self.is_still_there(&plain[hit.start..hit.end], hit, &out, &out_hits)
                });
                return if lost {
                    (plain.to_vec(), Vec::new())
                } else {
                    (out, taken)
                };
            }
            let mut whole = is_whole.into_iter();
            accepted.retain(|_| whole.next().unwrap_or(false));
        }
    }

    /// 前にあった登録語が、`hits` にも同じ語か、それを含むより長い語として残っているか
    fn is_still_there(
        &self,
        spelled: &[char],
        old: &FoundWord,
        text: &[char],
        hits: &[FoundWord],
    ) -> bool {
        let spelled: Vec<char> = spelled.iter().copied().map(fold).collect();
        hits.iter().any(|hit| {
            let now: Vec<char> = text[hit.start..hit.end].iter().copied().map(fold).collect();
            hit.word == old.word || now.windows(spelled.len()).any(|part| part == spelled)
        })
    }

    /// 話した長さから見て、ありそうな置き換えか
    fn is_plausible(
        &self,
        before: &[char],
        after: &[char],
        place: &std::ops::Range<usize>,
        hits: &[FoundWord],
    ) -> bool {
        let swallows_a_pause =
            has_inner_punctuation(before) && !after.iter().any(|c| PUNCTUATION.contains(*c));
        let appears_from_nothing = before.is_empty()
            && after.len() > MAX_WHOLE_INSERT
            && hits
                .iter()
                .any(|h| h.start >= place.start && h.end <= place.end);
        let is_too_long = after.len() > spoken_length(before) + MAX_EXTRA_BOOSTED;
        let read_aloud: usize = hits
            .iter()
            .map(|hit| {
                let readings = self.words[hit.word].readings.iter();
                let longest = readings.map(|r| r.chars().count()).max().unwrap_or(0);
                longest.max(hit.end - hit.start)
            })
            .sum();
        let room = after.len().max(read_aloud).max(spoken_length(after));
        let is_too_short = before.len() > room + MAX_EXTRA_PLAIN;
        !swallows_a_pause && !appears_from_nothing && !is_too_long && !is_too_short
    }
}

/// まとめて採る・採らないを決める、続いた違い
struct Span {
    first: usize,
    last: usize,
    hits: Vec<FoundWord>,
}

impl Span {
    /// ふつうの結果での範囲と、加点した結果での範囲
    fn ranges(&self, changes: &[Change]) -> (std::ops::Range<usize>, std::ops::Range<usize>) {
        let (from, to) = (&changes[self.first], &changes[self.last]);
        (from.plain.0..to.plain.1, from.boosted.0..to.boosted.1)
    }
}

/// 採った1か所：ふつうの結果での範囲と、採った後の文での範囲
#[derive(Debug, Clone, PartialEq, Eq)]
struct Taken {
    before: std::ops::Range<usize>,
    after: std::ops::Range<usize>,
}

/// `accepted` の所だけ加点した結果を使った文と、採った所の一覧
fn assemble(
    plain: &[char],
    boosted: &[char],
    changes: &[Change],
    accepted: &[Span],
) -> (Vec<char>, Vec<Taken>) {
    let mut out = Vec::new();
    let mut taken = Vec::new();
    let mut done = 0;
    for span in accepted {
        let (before, after) = span.ranges(changes);
        out.extend(&plain[done..before.start]);
        let start = out.len();
        out.extend(&boosted[after]);
        taken.push(Taken {
            before: before.clone(),
            after: start..out.len(),
        });
        done = before.end;
    }
    out.extend(&plain[done..]);
    (out, taken)
}

fn has_inner_punctuation(text: &[char]) -> bool {
    text.windows(3).any(|w| {
        let is_number = ".,".contains(w[1]) && w[0].is_ascii_digit() && w[2].is_ascii_digit();
        PUNCTUATION.contains(w[1]) && !is_number
    })
}

/// 声に出した時のおよその長さ（英字は3、漢字は2、ほかは1と数える）
fn spoken_length(text: &[char]) -> usize {
    text.iter()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | 'Ａ'..='Ｚ' | 'ａ'..='ｚ' => 3,
            _ if script(*c) == Script::Kanji => 2,
            _ => 1,
        })
        .sum()
}

/// 音の中に、話し声とみなせる大きさの所があるか
pub fn has_speech(wave: &[f32]) -> bool {
    wave.chunks(SPEECH_FRAME).any(|frame| {
        let energy: f32 = frame.iter().map(|v| v * v).sum();
        (energy / SPEECH_FRAME as f32).sqrt() >= SPEECH_RMS
    })
}

// ---- 2つの文字列の違い（Python の difflib と同じ決まり） ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Change {
    is_equal: bool,
    plain: (usize, usize),
    boosted: (usize, usize),
}

impl Change {
    fn touches(&self, hit: &FoundWord) -> bool {
        let (i1, i2) = self.plain;
        let (j1, j2) = self.boosted;
        if self.is_equal {
            false
        } else if j1 < j2 {
            hit.start < j2 && hit.end > j1
        } else {
            // 消えただけの所：語の中か、語に接した1文字
            (hit.start < j1 && j1 < hit.end) || (i2 - i1 <= 1 && (j1 == hit.start || j1 == hit.end))
        }
    }
}

fn opcodes(a: &[char], b: &[char]) -> Vec<Change> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    for (next_i, next_j, size) in matching_blocks(a, b) {
        if i < next_i || j < next_j {
            out.push(Change {
                is_equal: false,
                plain: (i, next_i),
                boosted: (j, next_j),
            });
        }
        if size > 0 {
            out.push(Change {
                is_equal: true,
                plain: (next_i, next_i + size),
                boosted: (next_j, next_j + size),
            });
        }
        (i, j) = (next_i + size, next_j + size);
    }
    out
}

/// 同じ所の一覧。最後に長さ0の終わりの印が付く
fn matching_blocks(a: &[char], b: &[char]) -> Vec<(usize, usize, usize)> {
    let mut places: HashMap<char, Vec<usize>> = HashMap::new();
    for (j, c) in b.iter().enumerate() {
        places.entry(*c).or_default().push(j);
    }
    let mut waiting = vec![(0, a.len(), 0, b.len())];
    let mut found = Vec::new();
    while let Some((a_low, a_high, b_low, b_high)) = waiting.pop() {
        let (i, j, size) = longest_match(a, &places, (a_low, a_high), (b_low, b_high));
        if size > 0 {
            found.push((i, j, size));
            waiting.push((a_low, i, b_low, j));
            waiting.push((i + size, a_high, j + size, b_high));
        }
    }
    found.sort_unstable();
    let mut merged: Vec<(usize, usize, usize)> = Vec::new();
    for (i, j, size) in found {
        match merged.last_mut() {
            Some(last) if last.0 + last.2 == i && last.1 + last.2 == j => last.2 += size,
            _ => merged.push((i, j, size)),
        }
    }
    merged.push((a.len(), b.len(), 0));
    merged
}

/// 最も長く同じ所。同じ長さなら `a` で先、次に `b` で先のもの
fn longest_match(
    a: &[char],
    places: &HashMap<char, Vec<usize>>,
    (a_low, a_high): (usize, usize),
    (b_low, b_high): (usize, usize),
) -> (usize, usize, usize) {
    let mut best = (a_low, b_low, 0);
    let mut lengths: HashMap<usize, usize> = HashMap::new(); // b の位置ごとの、続いている長さ
    for (i, c) in a.iter().enumerate().take(a_high).skip(a_low) {
        let mut next = HashMap::new();
        let here = places.get(c).into_iter().flatten().copied();
        for j in here.filter(|j| (b_low..b_high).contains(j)) {
            let before = j.checked_sub(1).and_then(|j| lengths.get(&j));
            let size = before.copied().unwrap_or(0) + 1;
            next.insert(j, size);
            if size > best.2 {
                best = (i + 1 - size, j + 1 - size, size);
            }
        }
        lengths = next;
    }
    best
}

#[cfg(test)]
#[path = "boost_guard_tests.rs"]
mod tests;
