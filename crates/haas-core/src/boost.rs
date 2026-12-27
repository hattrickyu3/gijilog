//! Added for Gijilog (not part of the upstream Haas Voice sources).
//!
//! 語彙ブースト：登録した語の続きになる文字へ、少し加点する。公式実装 Haas-ASR（Apache-2.0、
//! `e8764a8`）の `ondevice/onnx/boosting.py` の `Vocabulary` と `BoostingTree` を Rust に写した。
//!
//! 公式と違う所：
//!   - 3文字未満の語と、語彙表の文字で書けない語は使わない（誤って当たりやすい／選ばれることが無い）
//!   - 読みで当たった所を、正しい表記には直さない。表記の直しは、呼ぶ側の辞書が受け持つ

use std::collections::VecDeque;

use crate::boost_guard::WordFinder;
use crate::text_encoder::TextEncoder;

/// これより短い語は使わない（文字の数）
pub const MIN_WORD_CHARS: usize = 3;
const CONTEXT_SCORE: f64 = 1.0;
const DEPTH_SCALING: f64 = 0.5;
const ROOT: usize = 0;

/// 登録する1語：正しい表記と、かなの読み
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VocabularyWord {
    pub surface: String,
    pub readings: Vec<String>,
}

/// 語の数に合わせた加点の強さ。20語まで 2.0、500語から 1.25、その間はなめらかに下がる
pub fn default_strength(word_count: usize) -> f32 {
    if word_count <= 20 {
        return 2.0;
    }
    let t = (word_count as f64 / 20.0).ln() / (500.0f64 / 20.0).ln();
    let raw = (2.0 - 0.75 * t.min(1.0)).max(1.25);
    ((raw * 100.0 + 0.5).floor() / 100.0) as f32
}

/// 聞き取りの横に置く単語帳。
///
/// 約束：
///   - 使える語が1つも無ければ作れない（`None`）。その時は、ふつうの聞き取りを使う
///   - 作った後は変わらない。同じ語からは、いつも同じ加点になる
pub struct Vocabulary {
    word_count: usize,
    tree: BoostTree,
    finder: WordFinder,
}

impl Vocabulary {
    pub fn new(words: &[VocabularyWord], encoder: &TextEncoder) -> Option<Self> {
        Self::with_strength(words, encoder, None)
    }

    /// `strength` は計測用。`None` なら語の数から決める
    pub fn with_strength(
        words: &[VocabularyWord],
        encoder: &TextEncoder,
        strength: Option<f32>,
    ) -> Option<Self> {
        let usable: Vec<VocabularyWord> = words
            .iter()
            .filter_map(|word| usable_part(word, encoder))
            .collect();
        if usable.is_empty() {
            return None;
        }
        let mut spellings: Vec<String> = Vec::new();
        let mut add = |spelling: String| {
            let spelling = spelling.to_lowercase();
            if !spellings.contains(&spelling) {
                spellings.push(spelling);
            }
        };
        for word in &usable {
            for reading in &word.readings {
                add(reading.clone());
                add(kana_as_katakana(reading));
            }
            if is_usable(&word.surface, encoder) {
                add(word.surface.clone());
            }
        }
        let sequences: Vec<Vec<u32>> = spellings
            .iter()
            .flat_map(|spelling| encoder.word_forms(spelling))
            .collect();
        let strength = strength.unwrap_or_else(|| default_strength(usable.len()));
        Some(Self {
            word_count: usable.len(),
            tree: BoostTree::new(&sequences, strength, encoder.vocab_size()),
            finder: WordFinder::new(&usable),
        })
    }

    /// 実際に使っている語の数
    pub fn word_count(&self) -> usize {
        self.word_count
    }
    pub(crate) fn tree(&self) -> &BoostTree {
        &self.tree
    }
    pub(crate) fn finder(&self) -> &WordFinder {
        &self.finder
    }
}

/// 聞き取りで使える綴りか
pub fn is_usable(spelling: &str, encoder: &TextEncoder) -> bool {
    spelling.chars().filter(|c| !c.is_whitespace()).count() >= MIN_WORD_CHARS
        && encoder.spells_out(&spelling.to_lowercase())
}

/// 使える綴りだけを残した語。1つも無ければ `None`。
/// 表記が使えず読みだけが使える時も、表記は「どの語か」を表すために残す
fn usable_part(word: &VocabularyWord, encoder: &TextEncoder) -> Option<VocabularyWord> {
    let readings: Vec<String> = word
        .readings
        .iter()
        .filter(|reading| is_usable(reading, encoder))
        .cloned()
        .collect();
    (!readings.is_empty() || is_usable(&word.surface, encoder)).then(|| VocabularyWord {
        surface: word.surface.clone(),
        readings,
    })
}

/// かなだけの語ならカタカナにする。ほかの文字が混じれば、そのまま
pub(crate) fn kana_as_katakana(text: &str) -> String {
    if !text.chars().all(|c| ('\u{3040}'..='\u{30ff}').contains(&c)) {
        return text.to_owned();
    }
    text.chars()
        .map(|c| match c {
            '\u{3041}'..='\u{3096}' => char::from_u32(c as u32 + 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}

struct Node {
    token_score: f64,
    node_score: f64,
    is_end: bool,
    /// 足した順
    children: Vec<(u32, usize)>,
    /// 途中で外れた時に、次に見る場所
    fail: usize,
    is_root: bool,
}

impl Node {
    fn child(&self, token: u32) -> Option<usize> {
        self.children
            .iter()
            .find(|(known, _)| *known == token)
            .map(|(_, child)| *child)
    }
}

/// 登録した語の木。「どの語の、どこまで来たか」を1つの番号（状態）で表す。
///
/// 約束：加点は、登録した語の続きになる文字にだけ付く。語の途中で外れたら、
/// それまでに足した分を差し引く（全部の文字に同じだけ掛かる）
pub struct BoostTree {
    nodes: Vec<Node>,
    strength: f32,
    vocab_size: usize,
}

impl BoostTree {
    pub const START: usize = ROOT;

    fn new(sequences: &[Vec<u32>], strength: f32, vocab_size: usize) -> Self {
        let mut tree = Self {
            nodes: vec![Node {
                token_score: 0.0,
                node_score: 0.0,
                is_end: false,
                children: Vec::new(),
                fail: ROOT,
                is_root: true,
            }],
            strength,
            vocab_size,
        };
        for sequence in sequences {
            tree.add(sequence);
        }
        tree.link_fallbacks();
        tree
    }

    fn add(&mut self, tokens: &[u32]) {
        let mut at = ROOT;
        for (depth, token) in tokens.iter().enumerate() {
            let is_last = depth + 1 == tokens.len();
            let before = self.nodes[at].node_score;
            if let Some(child) = self.nodes[at].child(*token) {
                let node = &mut self.nodes[child];
                node.token_score = node.token_score.max(CONTEXT_SCORE);
                node.node_score = before + node.token_score;
                node.is_end |= is_last;
                at = child;
                continue;
            }
            let token_score = if depth == 0 {
                CONTEXT_SCORE
            } else {
                CONTEXT_SCORE * DEPTH_SCALING + ((depth + 1) as f64).ln()
            };
            let child = self.nodes.len();
            self.nodes.push(Node {
                token_score,
                node_score: before + token_score,
                is_end: is_last,
                children: Vec::new(),
                fail: ROOT,
                is_root: false,
            });
            self.nodes[at].children.push((*token, child));
            at = child;
        }
    }

    fn link_fallbacks(&mut self) {
        let mut queue: VecDeque<usize> = self.nodes[ROOT].children.iter().map(|c| c.1).collect();
        while let Some(at) = queue.pop_front() {
            for (token, child) in self.nodes[at].children.clone() {
                let mut fail = self.nodes[at].fail;
                while self.nodes[fail].child(token).is_none() && !self.nodes[fail].is_root {
                    fail = self.nodes[fail].fail;
                }
                self.nodes[child].fail = self.nodes[fail].child(token).unwrap_or(fail);
                queue.push_back(child);
            }
        }
    }

    /// 途中で外れた時に差し引く分。語を最後まで言い終えていれば、差し引かない
    fn give_back(&self, state: usize) -> f64 {
        let node = &self.nodes[state];
        if node.is_end {
            0.0
        } else {
            self.nodes[node.fail].node_score - node.node_score
        }
    }

    /// 今の状態から見た、文字ごとの加点を `bonus` に書く。長さは語彙の数
    pub fn bonuses(&self, state: usize, bonus: &mut [f32]) {
        let mut chain = Vec::new(); // 深い方から、（場所, そこまでに差し引いた分）
        let (mut at, mut taken_back) = (state, 0.0);
        while at != ROOT {
            chain.push((at, taken_back));
            taken_back += self.give_back(at);
            at = self.nodes[at].fail;
        }
        chain.push((ROOT, taken_back));
        bonus.fill(taken_back as f32 * self.strength);
        // 浅い方から書き、深い方（長く続いている語）で上書きする
        for (at, taken_back) in chain.into_iter().rev() {
            for (token, child) in &self.nodes[at].children {
                let score = taken_back + self.nodes[*child].token_score;
                if let Some(place) = bonus.get_mut(*token as usize) {
                    *place = score as f32 * self.strength;
                }
            }
        }
    }

    /// 文字を1つ選んだ後の状態
    pub fn next_state(&self, state: usize, token: u32) -> usize {
        let mut at = state;
        loop {
            if let Some(child) = self.nodes[at].child(token) {
                return child;
            }
            if at == ROOT {
                return ROOT;
            }
            at = self.nodes[at].fail;
        }
    }

    pub fn vocab_size(&self) -> usize {
        self.vocab_size
    }
}
