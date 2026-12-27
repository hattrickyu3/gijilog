//! 行を文に分け、文の大きさを数える。値を返すだけ。

/// 文1つ。`text` は、行の表示の一部と1文字も違わない
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sentence {
    /// 何番目の行の文か
    pub line: usize,
    pub text: String,
}

/// 行を文に分ける。
///
/// 約束：どの文も、もとの行の中にそのままある。中身の無い文は作らない。前後の空白は含めない
pub fn split_sentences<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<Sentence> {
    let is_end = |c: char| matches!(c, '。' | '？' | '！' | '?' | '!' | '\n');
    let sentences = lines.into_iter().enumerate().flat_map(|(line, text)| {
        text.split_inclusive(is_end)
            .map(str::trim)
            .filter(|text| text.chars().any(char::is_alphanumeric))
            .map(move |text| Sentence {
                line,
                text: text.to_owned(),
            })
    });
    sentences.collect()
}

/// 文の大きさ。英数字の1語を1、かなや漢字の1文字を0.5と数える（日本語の2文字が、英語の1語くらい）。
/// 記号と空白は数えない
pub fn spoken_size(text: &str) -> f32 {
    let (mut size, mut in_word) = (0.0, false);
    for c in text.chars() {
        let is_word = c.is_ascii_alphanumeric() || (in_word && c == '\'');
        if is_word && !in_word {
            size += 1.0;
        } else if !is_word && c.is_alphanumeric() {
            size += 0.5;
        }
        in_word = is_word;
    }
    size
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_are_pieces_of_the_line() {
        let lines = [
            "はい。では、始めます。教科書は？",
            "",
            "。",
            "Let's go! 次\n最後",
        ];
        let found = split_sentences(lines);
        let texts: Vec<(usize, &str)> = found.iter().map(|s| (s.line, s.text.as_str())).collect();
        assert_eq!(
            texts,
            [
                (0, "はい。"),
                (0, "では、始めます。"),
                (0, "教科書は？"),
                (3, "Let's go!"),
                (3, "次"),
                (3, "最後"),
            ]
        );
        for sentence in &found {
            assert!(lines[sentence.line].contains(&sentence.text));
        }
    }

    #[test]
    fn size_counts_words_and_characters() {
        for (text, size) in [
            ("", 0.0),
            ("、。 ", 0.0),
            ("不等式", 1.5),
            ("Let's go now.", 3.0),
            ("AIの話", 2.0),
        ] {
            assert!((spoken_size(text) - size).abs() < 1e-6, "{text}");
        }
    }
}
