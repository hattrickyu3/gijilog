//! 文を語の番号に分ける。公式の `tokenizer.json`（Unigram 方式）と同じ結果を出す。

use std::collections::HashMap;
use std::path::Path;

use serde::Deserialize;

use crate::model::TextEncoderError;

/// 空白の代わりに使う印
const SPACE_MARK: char = '\u{2581}';
/// 表に無い文字は、一番低い点数からさらにこれだけ引く（公式の値）
const UNKNOWN_PENALTY: f64 = 10.0;

#[derive(Deserialize)]
struct TokenizerFile {
    model: UnigramModel,
    added_tokens: Vec<AddedToken>,
}

#[derive(Deserialize)]
struct UnigramModel {
    vocab: Vec<(String, f64)>,
}

#[derive(Deserialize)]
struct AddedToken {
    id: u32,
    content: String,
}

/// 語の表。
///
/// 約束：
///   - 同じ文からは、いつも同じ番号が出る。どんな文字でも失敗しない
///   - 文の中に `[CLS]` などの印と同じ文字があっても、印ではなく文字として扱う
pub struct Vocabulary {
    words: HashMap<Box<str>, (u32, f64)>,
    longest: usize,
    unknown_score: f64,
    /// 表に無い文字を、UTF-8 の1バイトずつで表す時の番号
    bytes: Box<[u32; 256]>,
    pub(crate) start: u32,
    pub(crate) end: u32,
}

impl Vocabulary {
    pub fn load(path: &Path) -> Result<Self, TextEncoderError> {
        let text = std::fs::read(path).map_err(|_| TextEncoderError::ModelUnavailable)?;
        let file: TokenizerFile =
            serde_json::from_slice(&text).map_err(|_| TextEncoderError::ModelUnavailable)?;
        Self::from_file(file).ok_or(TextEncoderError::ModelUnavailable)
    }

    fn from_file(file: TokenizerFile) -> Option<Self> {
        let mark = |name: &str| {
            let mut marks = file.added_tokens.iter();
            marks.find(|t| t.content == name).map(|t| t.id)
        };
        let (start, end) = (mark("[CLS]")?, mark("[SEP]")?);
        let mut words = HashMap::with_capacity(file.model.vocab.len());
        let (mut longest, mut lowest) = (0, f64::INFINITY);
        for (id, (word, score)) in file.model.vocab.into_iter().enumerate() {
            longest = longest.max(word.chars().count());
            lowest = lowest.min(score);
            words.insert(word.into_boxed_str(), (u32::try_from(id).ok()?, score));
        }
        let mut bytes = Box::new([0; 256]);
        for (byte, id) in bytes.iter_mut().enumerate() {
            *id = words.get(format!("<0x{byte:02X}>").as_str())?.0;
        }
        Some(Self {
            words,
            longest,
            unknown_score: lowest - UNKNOWN_PENALTY,
            bytes,
            start,
            end,
        })
    }

    /// 文を番号の並びにする。文の始まりと終わりの印は付けない
    pub fn split(&self, text: &str) -> Vec<u32> {
        let mut ids = Vec::new();
        let mut piece = String::new();
        // 前後の空白を除き、続いた空白（半角）は1つにする。空白ごとに分けて、別々に数える
        let mut after_space = false;
        for c in text.trim().chars() {
            if c == ' ' && after_space {
                continue;
            }
            after_space = c == ' ';
            if c == ' ' || c == SPACE_MARK {
                self.split_piece(&piece, &mut ids);
                piece.clear();
                piece.push(SPACE_MARK);
            } else {
                piece.push(c);
            }
        }
        self.split_piece(&piece, &mut ids);
        ids
    }

    /// 点数の合計が一番高くなる分け方を選ぶ
    fn split_piece(&self, piece: &str, ids: &mut Vec<u32>) {
        let mut ends: Vec<usize> = piece.char_indices().map(|(at, _)| at).collect();
        ends.push(piece.len());
        let count = ends.len() - 1;
        // その位置までの一番良い（合計, 最後の語の始まり, 最後の語の番号。表に無ければ None）
        let mut best: Vec<(f64, usize, Option<u32>)> =
            vec![(f64::NEG_INFINITY, 0, None); count + 1];
        best[0].0 = 0.0;
        for from in 0..count {
            let so_far = best[from].0;
            let mut has_single = false;
            for to in from + 1..=count.min(from + self.longest) {
                let Some((id, score)) = self.words.get(&piece[ends[from]..ends[to]]) else {
                    continue;
                };
                has_single |= to == from + 1;
                if so_far + score > best[to].0 {
                    best[to] = (so_far + score, from, Some(*id));
                }
            }
            if !has_single && so_far + self.unknown_score > best[from + 1].0 {
                best[from + 1] = (so_far + self.unknown_score, from, None);
            }
        }
        let mut words = Vec::new();
        let mut at = count;
        while at > 0 {
            let (_, from, id) = best[at];
            words.push((from, at, id));
            at = from;
        }
        for (from, to, id) in words.into_iter().rev() {
            match id {
                Some(id) => ids.push(id),
                None => ids.extend(
                    piece.as_bytes()[ends[from]..ends[to]]
                        .iter()
                        .map(|byte| self.bytes[usize::from(*byte)]),
                ),
            }
        }
    }
}
