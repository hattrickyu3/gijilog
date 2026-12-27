//! Added for Gijilog (not part of the upstream Haas Voice sources).
//!
//! 文字 → トークンの変換（`tokenizer.rs` の逆向き）。公式実装 Haas-ASR（Apache-2.0、`e8764a8`）の
//! `ondevice/onnx/boosting.py` の `TextEncoder` を Rust に写した。
//!
//! 約束：
//!   - 語彙・点数・文字の整え方は、モデルのファイルに入っている語彙表だけから読む
//!   - 同じ文字からは必ず同じ並びができ、公式の `tokenizer.json` を使った結果と一致する（T-20）
//!   - 語彙表に無い文字は、バイトのトークンに割る（`spells_out` が false になる）

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};
use std::path::Path;

use crate::safetensors::SafetensorsArchive;
use crate::tokenizer::{read_varint, skip_field};
use crate::HaasError;

const WORD_START: &str = "\u{2581}";
const BPE: u64 = 2;

pub struct TextEncoder {
    pieces: Vec<String>,
    scores: Vec<f32>,
    /// ふつうの語。つなげてよいのはこれだけ
    normal: HashMap<Vec<u8>, u32>,
    /// 特別な語とバイトの語
    reserved: HashMap<Vec<u8>, u32>,
    unknown: u32,
    normalizer: Option<CharsMap>,
    add_dummy_prefix: bool,
    remove_extra_whitespaces: bool,
    escape_whitespaces: bool,
}

/// つなげる候補。点数が高いほど先、同じなら左が先
struct Merge {
    score: f32,
    left: usize,
    right: usize,
    bytes: usize,
}

impl Ord for Merge {
    fn cmp(&self, other: &Self) -> Ordering {
        self.score
            .total_cmp(&other.score)
            .then_with(|| other.left.cmp(&self.left))
            .then_with(|| other.right.cmp(&self.right))
            .then_with(|| other.bytes.cmp(&self.bytes))
    }
}
impl PartialOrd for Merge {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Merge {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Merge {}

fn bad(why: &str) -> HaasError {
    HaasError::InvalidFormat(why.to_owned())
}

/// 長さつきの項目の中身を切り出す
fn field_bytes<'a>(data: &'a [u8], pos: &mut usize) -> Result<&'a [u8], HaasError> {
    let len = read_varint(data, pos)? as usize;
    let end = pos.checked_add(len).filter(|end| *end <= data.len());
    let end = end.ok_or_else(|| bad("Truncated SentencePiece field"))?;
    let bytes = &data[*pos..end];
    *pos = end;
    Ok(bytes)
}

impl TextEncoder {
    /// モデルのファイルから、語彙表だけを読む。重みは読まない
    pub fn from_model_file(path: impl AsRef<Path>) -> Result<Self, HaasError> {
        Self::from_model_proto(SafetensorsArchive::open(path)?.vocab_bytes()?)
    }

    pub fn from_model_proto(data: &[u8]) -> Result<Self, HaasError> {
        let mut encoder = Self {
            pieces: Vec::new(),
            scores: Vec::new(),
            normal: HashMap::new(),
            reserved: HashMap::new(),
            unknown: u32::MAX,
            normalizer: None,
            // SentencePiece の既定の値
            add_dummy_prefix: true,
            remove_extra_whitespaces: true,
            escape_whitespaces: true,
        };
        let mut model_type = 1;
        let mut pos = 0;
        while pos < data.len() {
            let tag = read_varint(data, &mut pos)?;
            match (tag >> 3, tag & 7) {
                (1, 2) => encoder.read_piece(field_bytes(data, &mut pos)?)?,
                (2, 2) => model_type = read_model_type(field_bytes(data, &mut pos)?)?,
                (3, 2) => encoder.read_normalizer(field_bytes(data, &mut pos)?)?,
                (_, wire) => skip_field(data, &mut pos, wire)?,
            }
        }
        if model_type != BPE {
            return Err(bad("The vocabulary is not a BPE model"));
        }
        if encoder.unknown == u32::MAX {
            return Err(bad("The vocabulary has no unknown piece"));
        }
        Ok(encoder)
    }

    fn read_piece(&mut self, data: &[u8]) -> Result<(), HaasError> {
        let (mut text, mut score, mut kind) = (String::new(), 0.0f32, 1);
        let mut pos = 0;
        while pos < data.len() {
            let tag = read_varint(data, &mut pos)?;
            match (tag >> 3, tag & 7) {
                (1, 2) => {
                    text = std::str::from_utf8(field_bytes(data, &mut pos)?)
                        .map_err(|_| bad("Non-UTF8 piece"))?
                        .to_owned();
                }
                (2, 5) => {
                    let bytes = data.get(pos..pos + 4).and_then(|b| b.try_into().ok());
                    score = f32::from_le_bytes(bytes.ok_or_else(|| bad("Truncated score"))?);
                    pos += 4;
                }
                (3, 0) => kind = read_varint(data, &mut pos)?,
                (_, wire) => skip_field(data, &mut pos, wire)?,
            }
        }
        let id = self.pieces.len() as u32;
        let key = text.as_bytes().to_vec();
        match kind {
            1 => self.normal.insert(key, id),
            2 => {
                self.unknown = id;
                self.reserved.insert(key, id)
            }
            3 | 6 => self.reserved.insert(key, id),
            _ => return Err(bad("Unsupported piece type")),
        };
        self.pieces.push(text);
        self.scores.push(score);
        Ok(())
    }

    fn read_normalizer(&mut self, data: &[u8]) -> Result<(), HaasError> {
        let mut pos = 0;
        while pos < data.len() {
            let tag = read_varint(data, &mut pos)?;
            match (tag >> 3, tag & 7) {
                (2, 2) => {
                    let table = field_bytes(data, &mut pos)?;
                    if !table.is_empty() {
                        self.normalizer = Some(CharsMap::parse(table)?);
                    }
                }
                (3, 0) => self.add_dummy_prefix = read_varint(data, &mut pos)? != 0,
                (4, 0) => self.remove_extra_whitespaces = read_varint(data, &mut pos)? != 0,
                (5, 0) => self.escape_whitespaces = read_varint(data, &mut pos)? != 0,
                (_, wire) => skip_field(data, &mut pos, wire)?,
            }
        }
        Ok(())
    }

    pub fn vocab_size(&self) -> usize {
        self.pieces.len()
    }

    fn piece_id(&self, piece: &str) -> Option<u32> {
        let key = piece.as_bytes();
        self.reserved
            .get(key)
            .or_else(|| self.normal.get(key))
            .copied()
    }

    /// 全角・半角などをそろえ、空白を語の始まりの印に替える
    pub fn normalize(&self, text: &str) -> String {
        let mut rest = text;
        if self.remove_extra_whitespaces {
            rest = rest.trim_start_matches(' ');
        }
        if rest.is_empty() {
            return String::new();
        }
        let space = if self.escape_whitespaces {
            WORD_START
        } else {
            " "
        };
        let mut out = String::new();
        if self.add_dummy_prefix {
            out.push_str(space);
        }
        let mut after_space = self.remove_extra_whitespaces;
        while let Some(first) = rest.chars().next() {
            let mapped = self
                .normalizer
                .as_ref()
                .and_then(|map| map.longest_match(rest));
            let (consumed, replacement) =
                mapped.unwrap_or((first.len_utf8(), &rest[..first.len_utf8()]));
            let shown = if after_space {
                replacement.trim_start_matches(' ')
            } else {
                replacement
            };
            if !shown.is_empty() {
                out.push_str(&shown.replace(' ', space));
                after_space = shown.ends_with(' ');
            }
            if !self.remove_extra_whitespaces {
                after_space = false;
            }
            rest = &rest[consumed..];
        }
        if self.remove_extra_whitespaces {
            out.truncate(out.trim_end_matches(space).len());
        }
        out
    }

    pub fn encode(&self, text: &str) -> Vec<u32> {
        let normalized = self.normalize(text);
        // つなげた語は左に集め、右は空にする。next は次の語の場所
        let mut symbols: Vec<Vec<u8>> = normalized
            .chars()
            .map(|c| c.to_string().into_bytes())
            .collect();
        let count = symbols.len();
        let mut next: Vec<usize> = (1..=count).collect();
        let mut previous: Vec<Option<usize>> = (0..count).map(|i| i.checked_sub(1)).collect();
        let mut waiting = BinaryHeap::new();
        let offer =
            |waiting: &mut BinaryHeap<Merge>, symbols: &[Vec<u8>], left: usize, right: usize| {
                if right < count {
                    let merged = [symbols[left].as_slice(), symbols[right].as_slice()].concat();
                    if let Some(id) = self.normal.get(&merged) {
                        waiting.push(Merge {
                            score: self.scores[*id as usize],
                            left,
                            right,
                            bytes: merged.len(),
                        });
                    }
                }
            };
        for right in 1..count {
            offer(&mut waiting, &symbols, right - 1, right);
        }
        while let Some(merge) = waiting.pop() {
            let (left, right) = (merge.left, merge.right);
            let is_stale = symbols[left].is_empty()
                || symbols[right].is_empty()
                || symbols[left].len() + symbols[right].len() != merge.bytes;
            if is_stale {
                continue;
            }
            let moved = std::mem::take(&mut symbols[right]);
            symbols[left].extend(moved);
            next[left] = next[right];
            if next[right] < count {
                previous[next[right]] = Some(left);
            }
            if let Some(before) = previous[left] {
                offer(&mut waiting, &symbols, before, left);
            }
            offer(&mut waiting, &symbols, left, next[left]);
        }
        let mut ids = Vec::new();
        let mut at = 0;
        while at < count {
            let piece = &symbols[at];
            let known = self.reserved.get(piece).or_else(|| self.normal.get(piece));
            match known.filter(|id| **id != self.unknown) {
                Some(id) => ids.push(*id),
                None => ids.extend(piece.iter().map(|byte| {
                    let key = format!("<0x{byte:02X}>").into_bytes();
                    self.reserved.get(&key).copied().unwrap_or(self.unknown)
                })),
            }
            at = next[at];
        }
        ids
    }

    /// 語彙表の文字だけで書けるか。書けない語は、聞き取りで選ばれることが無い
    pub fn spells_out(&self, text: &str) -> bool {
        let ids = self.encode(text);
        let is_normal =
            |id: &u32| self.normal.get(self.pieces[*id as usize].as_bytes()) == Some(id);
        !ids.is_empty() && ids.iter().all(is_normal)
    }

    /// 文の途中に出る形と、語の始まりに出る形
    pub(crate) fn word_forms(&self, word: &str) -> Vec<Vec<u32>> {
        let ids = self.encode(word);
        let Some(first) = ids.first() else {
            return Vec::new();
        };
        let Some(rest) = self.pieces[*first as usize].strip_prefix(WORD_START) else {
            return vec![ids];
        };
        let inside: Option<Vec<u32>> = match self.piece_id(rest) {
            _ if rest.is_empty() => Some(Vec::new()),
            Some(id) => Some(vec![id]),
            None => rest
                .chars()
                .map(|c| self.piece_id(&c.to_string()))
                .collect(),
        };
        match inside {
            Some(mut inside) if inside.len() + ids.len() > 1 => {
                inside.extend(&ids[1..]);
                vec![inside, ids]
            }
            _ => vec![ids],
        }
    }
}

fn read_model_type(data: &[u8]) -> Result<u64, HaasError> {
    let mut found = 1;
    let mut pos = 0;
    while pos < data.len() {
        let tag = read_varint(data, &mut pos)?;
        match (tag >> 3, tag & 7) {
            (3, 0) => found = read_varint(data, &mut pos)?,
            (_, wire) => skip_field(data, &mut pos, wire)?,
        }
    }
    Ok(found)
}

/// SentencePiece の「文字のそろえ方」の表（Darts-clone の二重配列）
struct CharsMap {
    units: Vec<u32>,
    /// 置き換え先。0 で終わる文字列が並ぶ
    strings: Vec<u8>,
}

impl CharsMap {
    fn parse(table: &[u8]) -> Result<Self, HaasError> {
        let malformed = || bad("Malformed normalisation table");
        let head = table.get(..4).and_then(|b| b.try_into().ok());
        let size = u32::from_le_bytes(head.ok_or_else(malformed)?) as usize;
        let trie = table.get(4..4 + size).filter(|_| size.is_multiple_of(4));
        let trie = trie.ok_or_else(malformed)?;
        Ok(Self {
            units: trie
                .as_chunks::<4>()
                .0
                .iter()
                .map(|bytes| u32::from_le_bytes(*bytes))
                .collect(),
            strings: table[4 + size..].to_vec(),
        })
    }

    /// 先頭から最も長く当たる所の、（長さ, 置き換え先）
    fn longest_match(&self, text: &str) -> Option<(usize, &str)> {
        let offset = |unit: u32| ((unit >> 10) << ((unit & (1 << 9)) >> 6)) as usize;
        let mut at = offset(*self.units.first()?);
        let mut best = None;
        for (index, byte) in text.bytes().enumerate() {
            at ^= usize::from(byte);
            let Some(unit) = self.units.get(at).copied() else {
                break;
            };
            if unit & ((1 << 31) | 0xFF) != u32::from(byte) {
                break;
            }
            at ^= offset(unit);
            if (unit >> 8) & 1 == 1 {
                if let Some(leaf) = self.units.get(at) {
                    best = Some((index + 1, (leaf & ((1 << 31) - 1)) as usize));
                }
            }
        }
        let (length, start) = best?;
        // 表は文字の境目でだけ終わるはずだが、壊れた表で落ちないように確かめる
        let tail = self
            .strings
            .get(start..)
            .filter(|_| text.is_char_boundary(length))?;
        let end = tail.iter().position(|b| *b == 0).unwrap_or(tail.len());
        std::str::from_utf8(&tail[..end]).ok().map(|s| (length, s))
    }
}
