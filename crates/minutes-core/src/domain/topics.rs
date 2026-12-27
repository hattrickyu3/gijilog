//! 文ごとの数字の列から、話題の変わり目と重要文を選ぶ（設計書 Phase 2 の 7.3・7.4節）。
//! 計算だけを行い、ファイルにもモデルにも触らない。
//!
//! 話題の変わり目は「話題だけ」で選ぶ。間と言い回しは足さない（授業では害になることがあった。docs/MEASUREMENTS.md）。
//!
//! たとえると、地図の標高の線から谷を探す仕事。前後の話が似ていない所ほど、深い谷になる。

use super::sentences::{spoken_size, Sentence};
use super::time::SAMPLE_RATE;

/// 重要文の選び方の版。重要文の値か手順を変えたら増やす
pub const TEXT_METHOD_VERSION: u32 = 1;
/// 区切りの代表文の選び方の版。代表文か、もとになる重要文の値か手順を変えたら増やす
pub const QUOTE_METHOD_VERSION: u32 = 1;
/// 話題の変わり目の選び方の版。変わり目の値か手順を変えたら増やす。
/// 1 は、間と言い回しを足した形（T-44 で不合格。コミット 9f56e8f まで）
pub const TURN_METHOD_VERSION: u32 = 2;

/// 前と後ろを、それぞれこの長さだけ読んで比べる
const SPAN: u64 = 120 * SAMPLE_RATE;
/// 候補どうしと、録音の始まりとの間を、これ以上あける（Phase 1 の候補と同じ）
const APART: u64 = 120 * SAMPLE_RATE;
/// 候補は、録音のこの長さにつき1つまで
const ONE_PER: u64 = 270 * SAMPLE_RATE;
/// 切りすぎを抑える線。谷の深さの平均に、ばらつきの何倍を足した所まで捨てるか。
/// 正解つきの授業2本で、点を下げずに候補を減らせた控えめな値（docs/MEASUREMENTS.md）
const SHALLOW_BELOW: f32 = 0.25;

/// 重要文は、区切り1つにつきこの数まで
pub const MAX_PICKS: usize = 3;
/// 代表文は、区切り1つにつきこの数まで
pub const MAX_QUOTES: usize = 2;
/// これより小さい文は選ばない（日本語で10文字）
const SMALLEST_PICK: f32 = 5.0;
/// 大きさは、ここまでを数える（日本語で60文字）
const LARGEST_COUNTED: f32 = 30.0;
/// 選んだ文と似ている文を避ける強さ
const AVOID_LIKENESS: f32 = 0.3;
/// 選べる文がこの数あるごとに、選ぶ文を1つ増やす
const SENTENCES_PER_PICK: usize = 5;

/// 文字のある行1つの場所
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpokenLine {
    pub start: u64,
    pub end: u64,
}

/// 文ごとの列。録音の中での平均を引き、ばらつきをそろえてある。
///
/// 約束：列の数は文の数と同じで、長さは全部同じ
pub struct SentenceVectors {
    rows: Vec<Vec<f32>>,
    sizes: Vec<f32>,
}

impl SentenceVectors {
    /// `raw` は `sentences` と同じ順の、モデルの答え
    pub fn new(sentences: &[Sentence], raw: &[Vec<f32>]) -> Self {
        assert_eq!(sentences.len(), raw.len(), "文と列の数が違う");
        let sizes: Vec<f32> = sentences.iter().map(|s| spoken_size(&s.text)).collect();
        let width = raw.first().map_or(0, Vec::len);
        let total: f64 = sizes.iter().map(|s| f64::from(*s)).sum();
        let mut mean = vec![0.0_f64; width];
        for (row, size) in raw.iter().zip(&sizes) {
            add(&mut mean, row, f64::from(*size) / total.max(1e-9));
        }
        let count = raw.len().max(1) as f64;
        let mut spread = vec![0.0_f64; width];
        for row in raw {
            for ((sum, value), mean) in spread.iter_mut().zip(row).zip(&mean) {
                *sum += (f64::from(*value) - mean).powi(2) / count;
            }
        }
        let even = |row: &Vec<f32>| {
            let values = row.iter().zip(mean.iter().zip(&spread));
            values
                .map(|(v, (mean, spread))| {
                    ((f64::from(*v) - mean) / spread.sqrt().max(1e-6)) as f32
                })
                .collect()
        };
        Self {
            rows: raw.iter().map(even).collect(),
            sizes,
        }
    }

    fn width(&self) -> usize {
        self.rows.first().map_or(0, Vec::len)
    }
}

fn add(sum: &mut [f64], row: &[f32], weight: f64) {
    for (sum, value) in sum.iter_mut().zip(row) {
        *sum += f64::from(*value) * weight;
    }
}

/// 向きの近さ（-1〜1）。長さ0の列とは 0
fn likeness(a: &[f64], b: &[f64]) -> f32 {
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let length = (dot(a, a) * dot(b, b)).sqrt();
    if length < 1e-12 {
        0.0
    } else {
        (dot(a, b) / length) as f32
    }
}

/// 行ごとに、そこで話題がどれだけ変わったか。0以上。谷の深さのばらつきを1にそろえる
fn topic_depths(
    lines: &[SpokenLine],
    sentences: &[Sentence],
    vectors: &SentenceVectors,
) -> Vec<f32> {
    // 頭からの合計を持っておくと、どの範囲の合計も引き算1回で出る
    let mut totals = vec![vec![0.0_f64; vectors.width()]; lines.len() + 1];
    for (sentence, (row, size)) in sentences
        .iter()
        .zip(vectors.rows.iter().zip(&vectors.sizes))
    {
        add(&mut totals[sentence.line + 1], row, f64::from(*size));
    }
    for at in 1..totals.len() {
        let (before, rest) = totals.split_at_mut(at);
        for (sum, previous) in rest[0].iter_mut().zip(&before[at - 1]) {
            *sum += previous;
        }
    }
    let between = |from: usize, to: usize| -> Vec<f64> {
        totals[to]
            .iter()
            .zip(&totals[from])
            .map(|(a, b)| a - b)
            .collect()
    };
    let first_at = |time: u64| lines.partition_point(|line| line.start < time);
    let closeness: Vec<f32> = (0..lines.len())
        .map(|at| {
            let here = lines[at].start;
            let before = between(first_at(here.saturating_sub(SPAN)), at);
            let after = between(at, first_at(here + SPAN));
            if at == 0 {
                1.0
            } else {
                likeness(&before, &after)
            }
        })
        .collect();
    let highest = |range: &[f32]| range.iter().copied().fold(f32::MIN, f32::max);
    let mut depths: Vec<f32> = (0..lines.len())
        .map(|at| {
            if at == 0 {
                return 0.0;
            }
            let here = lines[at].start;
            let left = highest(&closeness[first_at(here.saturating_sub(2 * SPAN))..=at]);
            let right = highest(&closeness[at..first_at(here + 2 * SPAN).max(at + 1)]);
            (left - closeness[at]) + (right - closeness[at])
        })
        .collect();
    let real: Vec<f32> = depths.iter().copied().filter(|d| *d > 0.0).collect();
    let count = real.len().max(1) as f32;
    let mean = real.iter().sum::<f32>() / count;
    let spread = (real.iter().map(|d| (d - mean).powi(2)).sum::<f32>() / count).sqrt();
    depths.iter_mut().for_each(|d| *d /= spread.max(1e-6));
    if spread < 1e-6 {
        depths.fill(0.0);
    }
    depths
}

/// これより浅い谷は、話題の変わり目とみなさない。深さは0以上で、ばらつきは1にそろえてある
fn shallow_line(depths: &[f32]) -> f32 {
    let real: Vec<f32> = depths.iter().copied().filter(|d| *d > 0.0).collect();
    real.iter().sum::<f32>() / real.len().max(1) as f32 + SHALLOW_BELOW
}

/// 話題の変わり目を選ぶ。返すのは行の始まりの位置。時刻の順。
/// 話題の谷が深い順に取り、近すぎるものと浅いものを除く。
///
/// 約束：
///   - 同じ入力なら、いつも同じ答え
///   - どれも行の始まりで、録音の始まりとも互いとも120秒以上離れている。4分半につき1つまで（短くても1つは出しうる）
///   - `topic_turns_before_thinning` の答えの一部で、増えることも、場所が変わることもない
pub fn topic_turns(
    lines: &[SpokenLine],
    sentences: &[Sentence],
    vectors: &SentenceVectors,
) -> Vec<u64> {
    let depths = topic_depths(lines, sentences, vectors);
    let shallow = shallow_line(&depths);
    deepest_apart(lines, &depths, shallow)
}

/// 切りすぎを抑える前の変わり目。抑えた効き目を測る道具だけが使う
pub fn topic_turns_before_thinning(
    lines: &[SpokenLine],
    sentences: &[Sentence],
    vectors: &SentenceVectors,
) -> Vec<u64> {
    deepest_apart(lines, &topic_depths(lines, sentences, vectors), 0.0)
}

fn deepest_apart(lines: &[SpokenLine], depths: &[f32], shallow: f32) -> Vec<u64> {
    let mut found: Vec<(f32, u64)> = lines
        .iter()
        .zip(depths)
        .filter(|(line, depth)| line.start >= APART && **depth > 0.0 && **depth >= shallow)
        .map(|(line, depth)| (*depth, line.start))
        .collect();
    found.sort_by(|(a, x), (b, y)| b.total_cmp(a).then(x.cmp(y)));
    let length = lines.iter().map(|line| line.end).max().unwrap_or(0);
    let most = usize::try_from((length + ONE_PER / 2) / ONE_PER)
        .unwrap_or(usize::MAX)
        .max(1);
    let mut chosen: Vec<u64> = Vec::new();
    for (_, at) in found {
        if chosen.len() < most && chosen.iter().all(|c| c.abs_diff(at) >= APART) {
            chosen.push(at);
        }
    }
    chosen.sort_unstable();
    chosen
}

/// 1つのまとまり（`within` の文）から、重要文を選ぶ。返すのは文の番号。話した順。
///
/// 約束：1〜3文。選べる文（日本語で10文字以上）が無ければ空。同じ文字の文を2つ選ばない
pub fn pick_highlights(
    sentences: &[Sentence],
    vectors: &SentenceVectors,
    within: std::ops::Range<usize>,
) -> Vec<usize> {
    most_typical(sentences, vectors, within, SMALLEST_PICK, MAX_PICKS)
}

/// 1つの区切り（`within` の文）から、代表文を選ぶ。選び方は重要文と同じで、上から2つまでに絞ったもの。
///
/// 約束：1〜2文。短い文しか無ければ、その中から1文。空になるのは、文が1つも無い時だけ
pub fn pick_quotes(
    sentences: &[Sentence],
    vectors: &SentenceVectors,
    within: std::ops::Range<usize>,
) -> Vec<usize> {
    let chosen = most_typical(
        sentences,
        vectors,
        within.clone(),
        SMALLEST_PICK,
        MAX_QUOTES,
    );
    if chosen.is_empty() {
        return most_typical(sentences, vectors, within, 0.0, 1);
    }
    chosen
}

/// まとまりの中心に近く、短すぎない文を、点の高い順に選ぶ。返すのは文の番号。話した順
fn most_typical(
    sentences: &[Sentence],
    vectors: &SentenceVectors,
    within: std::ops::Range<usize>,
    smallest: f32,
    limit: usize,
) -> Vec<usize> {
    let mut center = vec![0.0_f64; vectors.width()];
    for at in within.clone() {
        add(&mut center, &vectors.rows[at], f64::from(vectors.sizes[at]));
    }
    let wide = |at: usize| -> Vec<f64> { vectors.rows[at].iter().map(|v| f64::from(*v)).collect() };
    let mut open: Vec<(usize, f32)> = within
        .filter(|at| vectors.sizes[*at] >= smallest)
        .map(|at| {
            let size = vectors.sizes[at].min(LARGEST_COUNTED).sqrt();
            (at, likeness(&wide(at), &center) * size)
        })
        .collect();
    let most = open.len().div_ceil(SENTENCES_PER_PICK).min(limit);
    let mut chosen: Vec<usize> = Vec::new();
    while chosen.len() < most {
        let value = |(at, score): &(usize, f32)| {
            let alike = chosen.iter().map(|c| likeness(&wide(*at), &wide(*c)));
            score - AVOID_LIKENESS * alike.fold(0.0, f32::max)
        };
        // 同じ点なら、先に話した文
        let best = open
            .iter()
            .map(|candidate| (candidate.0, value(candidate)))
            .reduce(|best, next| if next.1 > best.1 { next } else { best });
        let Some((best, _)) = best else { break };
        chosen.push(best);
        open.retain(|(at, _)| sentences[*at].text != sentences[best].text);
    }
    chosen.sort_unstable();
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::sentences::split_sentences;

    /// 10秒ごとに1行。列は、話題ごとに違う向き
    fn talk(topics: &[(usize, [f32; 3])]) -> (Vec<SpokenLine>, Vec<Sentence>, Vec<Vec<f32>>) {
        let (mut lines, mut texts, mut raw) = (Vec::new(), Vec::new(), Vec::new());
        for (count, direction) in topics {
            for n in 0..*count {
                let start = lines.len() as u64 * 10 * SAMPLE_RATE;
                let wobble = (lines.len() * 7 % 5) as f32 * 0.02;
                raw.push(direction.iter().map(|v| v + wobble).collect());
                lines.push(SpokenLine {
                    start,
                    end: start + 10 * SAMPLE_RATE,
                });
                texts.push(format!("{n}番目に話した、十分に長い文です。"));
            }
        }
        let sentences = split_sentences(texts.iter().map(String::as_str));
        (lines, sentences, raw)
    }

    fn turns_of(topics: &[(usize, [f32; 3])]) -> Vec<u64> {
        let (lines, sentences, raw) = talk(topics);
        topic_turns(&lines, &sentences, &SentenceVectors::new(&sentences, &raw))
    }

    const A: [f32; 3] = [1.0, 0.0, 0.0];
    const B: [f32; 3] = [0.0, 1.0, 0.0];
    const C: [f32; 3] = [0.0, 0.0, 1.0];

    #[test]
    fn a_change_of_topic_is_found_where_it_changes() {
        let turns = turns_of(&[(30, A), (30, B), (30, C)]);
        assert_eq!(turns, [300 * SAMPLE_RATE, 600 * SAMPLE_RATE]);
    }

    #[test]
    fn turns_keep_apart_from_each_other_and_from_the_start() {
        let turns = turns_of(&[(11, A), (6, B), (12, C), (11, A), (40, B)]);
        assert!(!turns.is_empty());
        assert!(turns.iter().all(|at| *at >= APART));
        assert!(turns.windows(2).all(|w| w[1] - w[0] >= APART));
    }

    #[test]
    fn thinning_only_takes_away_shallow_turns() {
        // はっきりした変わり目2つと、同じ話の中の小さな揺れ
        let (lines, sentences, mut raw) = talk(&[(40, A), (40, B), (40, C)]);
        for (at, row) in raw.iter_mut().enumerate() {
            row[at / 13 % 3] += 0.15;
        }
        let vectors = SentenceVectors::new(&sentences, &raw);
        let before = topic_turns_before_thinning(&lines, &sentences, &vectors);
        let after = topic_turns(&lines, &sentences, &vectors);
        assert!(after.len() < before.len(), "{before:?} → {after:?}");
        assert!(after.iter().all(|at| before.contains(at)));
        for real in [400, 800] {
            assert!(after.contains(&(real * SAMPLE_RATE)), "{after:?}");
        }
    }

    #[test]
    fn a_long_quiet_does_not_move_the_turns() {
        let (mut lines, sentences, raw) = talk(&[(30, A), (30, B)]);
        let vectors = SentenceVectors::new(&sentences, &raw);
        let plain = topic_turns(&lines, &sentences, &vectors);
        for line in &mut lines[..45] {
            line.end = line.start + SAMPLE_RATE;
        }
        assert_eq!(topic_turns(&lines, &sentences, &vectors), plain);
    }

    #[test]
    fn nothing_or_almost_nothing_gives_no_turns() {
        assert!(turns_of(&[]).is_empty());
        assert!(turns_of(&[(1, A)]).is_empty());
        assert!(turns_of(&[(11, A)]).is_empty(), "2分より短い");
    }

    #[test]
    fn picks_are_few_distinct_and_long_enough() {
        for (count, expected) in [(0, 0), (1, 1), (5, 1), (6, 2), (11, 3), (60, 3)] {
            let (_, sentences, raw) = talk(&[(count, A)]);
            let picks = pick_highlights(
                &sentences,
                &SentenceVectors::new(&sentences, &raw),
                0..count,
            );
            assert_eq!(picks.len(), expected, "{count}文");
            assert!(picks.is_sorted());
        }
        let same = ["同じことを何度も言っている文です。"; 20];
        let sentences = split_sentences(same);
        let raw = vec![vec![1.0, 0.5]; 20];
        let vectors = SentenceVectors::new(&sentences, &raw);
        assert_eq!(pick_highlights(&sentences, &vectors, 0..20).len(), 1);
        let short = split_sentences(["はい。そうですね。いいです。"]);
        let raw = vec![vec![1.0, 0.5]; short.len()];
        let vectors = SentenceVectors::new(&short, &raw);
        assert!(pick_highlights(&short, &vectors, 0..short.len()).is_empty());
    }

    #[test]
    fn quotes_are_one_or_two_of_the_same_choice() {
        for (count, expected) in [(0, 0), (1, 1), (5, 1), (6, 2), (60, 2)] {
            let (_, sentences, raw) = talk(&[(count, A)]);
            let vectors = SentenceVectors::new(&sentences, &raw);
            let quotes = pick_quotes(&sentences, &vectors, 0..count);
            assert_eq!(quotes.len(), expected, "{count}文");
            assert!(quotes.is_sorted());
            let picks = pick_highlights(&sentences, &vectors, 0..count);
            assert!(quotes.iter().all(|q| picks.contains(q)), "重要文の一部");
        }
        // 短い文だけの区切りにも、1文は付く
        let short = split_sentences(["はい。そうですね。いいです。"]);
        let raw = vec![vec![1.0, 0.5]; short.len()];
        let vectors = SentenceVectors::new(&short, &raw);
        assert_eq!(pick_quotes(&short, &vectors, 0..short.len()).len(), 1);
    }
}
