//! 議事録を言葉で探す。値を返すだけ。

use super::passage::{line_number, Lines};
use crate::domain::session::SessionDoc;

const MAX_HITS: usize = 3;
const MAX_HIT_CHARS: usize = 80;
/// 当たった言葉の前に残す文字の数
const LEAD_CHARS: usize = 20;

/// 半角カタカナ（U+FF61〜U+FF9F）と同じ並びの全角
const WIDE_KANA: &str =
    "。「」、・ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン゛゜";

/// 探す言葉。
///
/// 約束：空白で区切った言葉が全部、題名・授業名・本文のどこかに入っている議事録にだけ当たる。
/// 全角と半角、大文字と小文字は同じとみなす。言葉が無ければ、どれにも当たる
pub struct Search {
    words: Vec<Vec<char>>,
}

impl Search {
    pub fn new(query: &str) -> Self {
        let query: String = fold(query).into_iter().map(|(c, _)| c).collect();
        let words = query.split_whitespace();
        Self {
            words: words.map(|w| w.chars().collect()).collect(),
        }
    }

    /// 当たらなければ `None`。当たれば、言葉のある行の番号と、その前後の文字（3行まで）
    pub fn hits(
        &self,
        doc: &SessionDoc,
        course: Option<&str>,
        lines: Lines,
    ) -> Option<Vec<(u32, String)>> {
        let mut is_found = vec![false; self.words.len()];
        let mut look = |text: &str| -> Option<usize> {
            let folded = fold(text);
            let mut first: Option<usize> = None;
            for (word, is_found) in self.words.iter().zip(&mut is_found) {
                let at = (0..folded.len()).find(|at| starts_with(&folded[*at..], word));
                if let Some(at) = at {
                    *is_found = true;
                    first = Some(first.map_or(folded[at].1, |f| f.min(folded[at].1)));
                }
            }
            first
        };
        look(doc.title());
        look(course.unwrap_or_default());
        let mut hits = Vec::new();
        for (line, text) in lines {
            if let Some(at) = look(text) {
                if hits.len() < MAX_HITS {
                    hits.push((line_number(doc, line), around(text, at)));
                }
            }
        }
        is_found.iter().all(|found| *found).then_some(hits)
    }
}

fn starts_with(folded: &[(char, usize)], word: &[char]) -> bool {
    folded.len() >= word.len() && folded.iter().zip(word).all(|((c, _), w)| c == w)
}

/// `at` 文字目の前後を、80文字までで切り出す
fn around(text: &str, at: usize) -> String {
    let count = text.chars().count();
    let from = if count <= MAX_HIT_CHARS {
        0
    } else {
        at.saturating_sub(LEAD_CHARS)
    };
    let part: String = text.chars().skip(from).take(MAX_HIT_CHARS).collect();
    part.replace('\n', " ")
}

/// 比べるための形にする。返すのは（文字, もとの何文字目か）
fn fold(text: &str) -> Vec<(char, usize)> {
    let mut folded: Vec<(char, usize)> = Vec::new();
    let wide: Vec<char> = WIDE_KANA.chars().collect();
    for (at, c) in text.chars().enumerate() {
        let last = folded.last().map(|(c, _)| *c);
        match c {
            '\u{FF01}'..='\u{FF5E}' => {
                let plain = char::from_u32(c as u32 - 0xFEE0).unwrap_or(c);
                folded.push((plain.to_ascii_lowercase(), at));
            }
            // 半角の濁点と半濁点は、前の文字と1つにする
            '\u{FF9E}' | '\u{FF9F}' if last.is_some_and(|l| voiced(l, c).is_some()) => {
                let (before, _) = folded.last_mut().expect("前の文字がある");
                *before = voiced(*before, c).unwrap_or(*before);
            }
            '\u{FF61}'..='\u{FF9F}' => folded.push((wide[c as usize - 0xFF61], at)),
            _ => folded.extend(c.to_lowercase().map(|c| (c, at))),
        }
    }
    folded
}

/// 濁点か半濁点の付いた文字。付かない文字なら `None`
fn voiced(kana: char, mark: char) -> Option<char> {
    let step = match (kana, mark) {
        ('ウ', '\u{FF9E}') => return Some('ヴ'),
        (c, '\u{FF9E}') if "カキクケコサシスセソタチツテトハヒフヘホ".contains(c) => {
            1
        }
        (c, '\u{FF9F}') if "ハヒフヘホ".contains(c) => 2,
        _ => return None,
    };
    char::from_u32(kana as u32 + step)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_and_case_do_not_matter() {
        let plain = |text: &str| -> String { fold(text).into_iter().map(|(c, _)| c).collect() };
        for (a, b) in [
            ("ＡＢｃ１２", "abC12"),
            ("ﾃﾞｰﾀﾍﾞｰｽ", "データベース"),
            ("ﾊﾟｿｺﾝ", "パソコン"),
            ("ｳﾞｧｲｵﾘﾝ", "ヴァイオリン"),
            ("｢ﾝ｣", "「ン」"),
        ] {
            assert_eq!(plain(a), plain(b), "{a}");
        }
        assert_eq!(plain("ｱﾞ"), "ア゛", "付かない濁点は、そのまま残す");
        assert_ne!(plain("ハ"), plain("バ"));
    }

    #[test]
    fn a_long_line_is_cut_around_the_word() {
        let text = format!("{}ここ{}", "前".repeat(100), "後".repeat(100));
        let cut = around(&text, 100);
        assert_eq!(cut.chars().count(), 80);
        assert!(cut.contains("ここ"));
        assert_eq!(around("短い\n行", 0), "短い 行");
    }
}
