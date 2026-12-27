//! T-47：文の分け方と数字の列が、公式の部品（tokenizers と PyTorch 版の計算コード）と同じであること。
//!
//! 比べる文は、自作したものと、語の表からでたらめに作ったもの。
//! モデル（約126MBと約6MB）は Git に入れていないので、`models/` に置いてから、
//! `cargo test --release -p minutes-text-encoder -- --ignored` で確かめる。

use std::path::{Path, PathBuf};

use minutes_text_encoder::{NexteraBert, TextEncoderError, Vocabulary, VECTOR_SIZE};

const SAME_ENOUGH: f32 = 0.9999;

fn model_file(kind: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../models")
        .join(format!("nexterabert-v2-jaen-extratiny.{kind}"))
}

fn model() -> NexteraBert {
    NexteraBert::load(&model_file("safetensors"), &model_file("tokenizer.json"))
        .expect("models/ に、重みと語の表を置いてください")
}

fn testdata(name: &str) -> Vec<u8> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    std::fs::read(folder.join(name)).unwrap()
}

fn closeness(a: &[f32], b: &[f32]) -> f32 {
    let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
    dot(a, b) / (dot(a, a) * dot(b, b)).sqrt()
}

#[test]
#[ignore = "語の表（約6MB）が要る"]
fn t47_words_are_split_like_the_official_one() {
    let vocabulary = Vocabulary::load(&model_file("tokenizer.json")).unwrap();
    let cases: Vec<(String, Vec<u32>)> = serde_json::from_slice(&testdata("words.json")).unwrap();
    assert!(cases.len() > 400);
    for (text, expected) in cases {
        assert_eq!(vocabulary.split(&text), expected, "{text:?}");
    }
}

#[test]
#[ignore = "モデル（約132MB）が要る"]
fn t47_vectors_match_the_official_code() {
    let sentences: Vec<String> = serde_json::from_slice(&testdata("sentences.json")).unwrap();
    let bytes = testdata("official.f32");
    let (values, _) = bytes.as_chunks::<4>();
    let expected: Vec<f32> = values.iter().map(|b| f32::from_le_bytes(*b)).collect();
    assert_eq!(expected.len(), sentences.len() * VECTOR_SIZE);
    let mut model = model();
    for (sentence, expected) in sentences.iter().zip(expected.chunks(VECTOR_SIZE)) {
        let ours = model.describe(sentence).unwrap();
        let farthest = ours.iter().zip(expected).map(|(a, b)| (a - b).abs());
        let farthest = farthest.fold(0.0, f32::max);
        let closeness = closeness(&ours, expected);
        println!(
            "{}文字：近さ {closeness:.6}、一番大きい差 {farthest:.7}",
            sentence.chars().count()
        );
        assert!(closeness >= SAME_ENOUGH, "{closeness}");
    }
}

#[test]
#[ignore = "モデル（約132MB）が要る"]
fn any_text_gives_a_vector_of_the_same_length() {
    let mut model = model();
    for text in ["", " ", "\n", "🍵", "[CLS]", &"あ".repeat(1_000)] {
        let vector = model.describe(text).unwrap();
        assert_eq!(vector.len(), VECTOR_SIZE);
        assert!(vector.iter().all(|v| v.is_finite()));
    }
}

#[test]
fn a_missing_or_broken_model_is_an_error() {
    let broken = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let missing = Path::new("no-such-folder/x");
    for (weights, vocabulary) in [(missing, missing), (&*broken, &*broken)] {
        assert_eq!(
            NexteraBert::load(weights, vocabulary).err(),
            Some(TextEncoderError::ModelUnavailable)
        );
    }
}
