//! T-20・T-22 と、公式実装との突き合わせ。
//!
//! 正解データ `testdata/official_boosting.json` は、公式の Python 実装を動かして作った
//! （出どころはファイルの `source`。文の一部は FLEURS の日本語の文、CC BY 4.0）。

use super::*;
use crate::boost::{default_strength, BoostTree, Vocabulary};
use crate::text_encoder::TextEncoder;
use serde_json::Value;

fn official() -> Value {
    serde_json::from_str(include_str!("../testdata/official_boosting.json")).unwrap()
}

/// 語彙表はモデルのファイルの中にある。モデルが無い所では `None`（`lib.rs` の既存のテストと同じ扱い）
fn encoder() -> Option<TextEncoder> {
    let models = concat!(env!("CARGO_MANIFEST_DIR"), "/../../models/");
    ["haas-ja-ternary.safetensors", "haas-ja-q4.safetensors"]
        .iter()
        .map(|name| format!("{models}{name}"))
        .find(|path| std::path::Path::new(path).exists())
        .map(|path| TextEncoder::from_model_file(path).unwrap())
        .or_else(|| {
            println!("モデルが無いので確かめていません");
            None
        })
}

fn word(surface: &str, readings: &[&str]) -> VocabularyWord {
    VocabularyWord {
        surface: surface.into(),
        readings: readings.iter().map(|r| r.to_string()).collect(),
    }
}
/// 音に無理が無いとした時に、採る文字
fn choose(finder: &WordFinder, plain: &str, boosted: &str) -> String {
    finder.choose(plain, boosted, &Strains::default())
}
fn chars(text: &str) -> Vec<char> {
    text.chars().collect()
}
fn ids(value: &Value) -> Vec<u32> {
    let numbers = value.as_array().unwrap().iter();
    numbers.map(|v| v.as_u64().unwrap() as u32).collect()
}
fn official_words(data: &Value) -> Vec<VocabularyWord> {
    let words = data["words"].as_array().unwrap().iter();
    words
        .map(|w| VocabularyWord {
            surface: w[0].as_str().unwrap().into(),
            readings: serde_json::from_value(w[1].clone()).unwrap(),
        })
        .collect()
}

#[test]
fn t20_encodes_1000_words_exactly_like_the_official_code() {
    let Some(encoder) = encoder() else { return };
    let data = official();
    let words = data["encoded"].as_array().unwrap();
    assert_eq!(words.len(), 1000);
    for case in words {
        let text = case[0].as_str().unwrap();
        assert_eq!(encoder.encode(text), ids(&case[1]), "{text}");
        let forms: Vec<Vec<u32>> = case[2].as_array().unwrap().iter().map(ids).collect();
        assert_eq!(encoder.word_forms(text), forms, "{text}");
    }
}

#[test]
fn the_bonus_tree_walks_exactly_like_the_official_code() {
    let Some(encoder) = encoder() else { return };
    let data = official();
    let vocabulary = Vocabulary::new(&official_words(&data), &encoder).unwrap();
    let tree = vocabulary.tree();
    let mut bonus = vec![0.0f32; tree.vocab_size()];
    for walk in data["walks"].as_array().unwrap() {
        let mut state = BoostTree::START;
        for step in walk.as_array().unwrap() {
            let mut expected = vec![step[0].as_f64().unwrap() as f32; bonus.len()];
            for special in step[1].as_array().unwrap() {
                let token = special[0].as_u64().unwrap() as usize;
                expected[token] = special[1].as_f64().unwrap() as f32;
            }
            tree.bonuses(state, &mut bonus);
            let close = bonus
                .iter()
                .zip(&expected)
                .all(|(a, b)| (a - b).abs() < 1e-4);
            assert!(close, "加点が公式と違います");
            state = tree.next_state(state, step[2].as_u64().unwrap() as u32);
        }
    }
}

#[test]
fn the_guard_decides_exactly_like_the_official_code() {
    let data = official();
    let finder = WordFinder::new(&official_words(&data));
    for case in data["guards"].as_array().unwrap() {
        let (plain, boosted) = (case[0].as_str().unwrap(), case[1].as_str().unwrap());
        let found: Vec<Value> = finder
            .find(&chars(boosted))
            .iter()
            .map(|hit| serde_json::json!([hit.start, hit.end, finder.words[hit.word].surface]))
            .collect();
        assert_eq!(&Value::from(found), &case[3], "{boosted}");
        let chosen: String = finder
            .guarded(&chars(plain), &chars(boosted), None)
            .0
            .iter()
            .collect();
        assert_eq!(chosen, case[2].as_str().unwrap(), "{plain} / {boosted}");
    }
}

#[test]
fn strength_falls_from_2_to_1_25_like_the_official_code() {
    for pair in official()["strength"].as_array().unwrap() {
        let count = pair[0].as_u64().unwrap() as usize;
        let expected = pair[1].as_f64().unwrap() as f32;
        assert!(
            (default_strength(count) - expected).abs() < 1e-6,
            "{count}語"
        );
    }
}

/// 種を決めた乱数（xorshift）
struct Random(u64);
impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % limit
    }
    fn sentence(&mut self, atoms: &[&str]) -> String {
        let count = self.below(8);
        (0..count).map(|_| atoms[self.below(atoms.len())]).collect()
    }
}

/// T-22：でたらめな入力でも、採った違いは必ず登録語を丸ごと含む。別の登録語は壊さない
#[test]
fn t22_every_accepted_change_contains_a_whole_registered_word() {
    let words = [
        word("品質管理バランス", &["ひんしつかんりばらんす"]),
        word("カタルーニャ語", &[]),
        word("Haasモデル", &["ハースモデル"]),
        word("バルセロナ", &[]),
    ];
    let finder = WordFinder::new(&words);
    let atoms = [
        "品質管理バランス",
        "品質管理バス",
        "カタルーニャ語",
        "カタルメ語",
        "haasモデル",
        "Ｈａａｓモデル",
        "ハースモデル",
        "バルセロナ",
        "バルセアナ",
        "ひんしつかんりばらんす",
        "スペイン",
        "と",
        "は",
        "、",
        "。",
        "1,000",
        "3.5",
        "ー",
        " ",
        "a",
        "",
        "\u{3099}",
        "👍",
        "ん",
    ];
    let mut random = Random(20261225);
    let mut accepted = 0;
    for _ in 0..20_000 {
        let plain = random.sentence(&atoms);
        let boosted = random.sentence(&atoms);
        if plain.is_empty() {
            assert_eq!(choose(&finder, &plain, &boosted), "");
            continue;
        }
        let (before, other) = (chars(&plain), chars(&boosted));
        // およそ20文字に1つ、上限を超える無理の度合いを混ぜる
        let mut strain = |_| {
            if random.below(20) == 0 {
                MAX_STRAIN + 1.0
            } else {
                0.0
            }
        };
        let strains: Vec<f32> = other.iter().map(&mut strain).collect();
        let strains = Strains(
            strains
                .into_iter()
                .enumerate()
                .map(|(i, s)| (i + 1, s))
                .collect(),
        );
        let (after, taken) = finder.guarded(&before, &other, Some(&strains));
        let hits = finder.find(&after);
        let shown: String = after.iter().collect();
        let mut done = (0, 0);
        for place in &taken {
            accepted += 1;
            assert!(
                hits.iter()
                    .any(|hit| hit.start <= place.after.end && hit.end >= place.after.start),
                "登録語の無い違いを採った：{plain} / {boosted} → {shown}"
            );
            // 採った所の外は、ふつうの結果と1文字も違わない
            assert_eq!(
                before[done.0..place.before.start],
                after[done.1..place.after.start]
            );
            done = (place.before.end, place.after.end);
        }
        assert_eq!(before[done.0..], after[done.1..]);
        // ふつうの結果にあった登録語は、1つも失われない
        for old in finder.find(&before) {
            assert!(
                hits.iter().any(|hit| hit.word == old.word),
                "登録語が消えた：{plain} / {boosted} → {shown}"
            );
        }
        // 加点側に登録語が無ければ、何も変えない
        if finder.find(&other).is_empty() {
            assert_eq!(after, before);
        }
    }
    assert!(accepted > 500, "試した違いが少なすぎる：{accepted}");
}

#[test]
fn a_misheard_word_is_replaced_and_the_rest_stays_plain() {
    let finder = WordFinder::new(&[word("品質管理バランス", &[])]);
    let chosen = choose(
        &finder,
        "これが品質管理バスです。今日は良い天気。",
        "これが品質管理バランスです。今日は酔い天気。",
    );
    assert_eq!(chosen, "これが品質管理バランスです。今日は良い天気。");
}

/// 「アンテナ」と話した所を、登録した「アンプル」にしない。境目ちょうどは採る
#[test]
fn a_word_that_does_not_fit_the_sound_is_not_taken() {
    let finder = WordFinder::new(&[word("アンプル", &[])]);
    let (plain, boosted) = ("新しいアンテナを付ける", "新しいアンプルを付ける");
    // 新しい｜アン｜プ｜ル｜を付ける
    let with = |strain: f32| Strains(vec![(3, 9.0), (5, 0.0), (6, strain), (7, 0.1), (11, 9.0)]);
    assert_eq!(finder.choose(plain, boosted, &with(MAX_STRAIN)), boosted);
    assert_eq!(
        finder.choose(plain, boosted, &with(MAX_STRAIN + 0.1)),
        plain
    );
}

#[test]
fn another_registered_word_is_never_replaced() {
    let words = [word("カタルーニャ", &[]), word("カタロニア", &[])];
    let finder = WordFinder::new(&words);
    let plain = "カタロニアの話";
    assert_eq!(choose(&finder, plain, "カタルーニャの話"), plain);
}

#[test]
fn a_registered_word_can_grow_into_a_longer_registered_word() {
    let finder = WordFinder::new(&[word("品質管理", &[]), word("品質管理バランス", &[])]);
    assert_eq!(
        choose(&finder, "品質管理バスの例", "品質管理バランスの例"),
        "品質管理バランスの例"
    );
}

#[test]
fn words_do_not_match_inside_a_longer_word() {
    let finder = WordFinder::new(&[word("バイアス", &[]), word("art", &[])]);
    assert!(finder.find(&chars("バイアスロン")).is_empty());
    assert!(finder.find(&chars("smart")).is_empty());
    assert_eq!(finder.find(&chars("バイアスとart")).len(), 2);
}

#[test]
fn width_and_case_follow_the_registered_spelling_but_readings_stay() {
    let finder = WordFinder::new(&[word("Haasモデル", &["ハースモデル"])]);
    assert_eq!(
        choose(&finder, "ｈａａｓモデル", "ｈａａｓモデル"),
        "Haasモデル"
    );
    assert_eq!(
        choose(&finder, "ハースモデル", "ハースモデル"),
        "ハースモデル"
    );
}

#[test]
fn short_or_unwritable_words_are_not_used() {
    let Some(encoder) = encoder() else { return };
    assert!(Vocabulary::new(&[], &encoder).is_none());
    assert!(Vocabulary::new(&[word("閾値", &[]), word("A I", &[])], &encoder).is_none());
    assert!(Vocabulary::new(&[word("𠮷野家店", &[])], &encoder).is_none());
    assert_eq!(
        Vocabulary::new(&[word("閾値", &["いきち"])], &encoder)
            .unwrap()
            .word_count(),
        1
    );
}

#[test]
fn silence_is_not_speech() {
    assert!(!has_speech(&[]));
    assert!(!has_speech(&[0.0; 16_000]));
    assert!(!has_speech(&[0.0119; 4_800]));
    assert!(has_speech(&[0.013; 4_800]));
}

/// 壊れた語彙表でも、落ちずにエラーになる
#[test]
fn a_broken_vocabulary_table_is_an_error_not_a_crash() {
    assert!(TextEncoder::from_model_proto(&[]).is_err());
    let mut random = Random(7);
    for _ in 0..2_000 {
        let length = random.below(64);
        let bytes: Vec<u8> = (0..length).map(|_| random.below(256) as u8).collect();
        let _ = TextEncoder::from_model_proto(&bytes);
    }
}
