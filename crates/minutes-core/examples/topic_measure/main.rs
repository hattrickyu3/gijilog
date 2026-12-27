//! 区切りの候補と重要文の質を測るための入口（T-44、docs/MEASUREMENTS.md）。アプリと同じ計算をそのまま使い、
//! 選んだ物だけを書き出す。正解との比べ方は、測る側の台本に任せる。
//!
//!   topic_measure split <録音.json>                          … 文に分けて出す（文ごとの列を、まとめて計算するため）
//!   topic_measure choose <録音.json> <列.f32>                … 変わり目と重要文を選んで出す
//!   topic_measure session <session.json> <重み> <語の表>     … 録り終えた議事録1件から、区切りの候補を出す
//!   topic_measure quotes <session.json> <重み> <語の表>      … 候補を全部認めた時の代表文を、方式ごとに出す
//!
//! 録音.json は `[{ "id", "lines": [[始まり秒, 終わり秒, 文字], ...], "cuts": [区切りの秒, ...] }]`。
//! 列.f32 は、split で出た文の順に256個ずつ並べた数。`cuts` は重要文を選ぶ時の区切り。
//! `turnsBefore` は、切りすぎを抑える前の変わり目。

use std::fs;
use std::path::Path;

use minutes_core::domain::section_hint::{section_hints, SectionMethod};
use minutes_core::domain::sentences::{split_sentences, Sentence};
use minutes_core::domain::session::SessionDoc;
use minutes_core::domain::time::{samples_to_ms, SAMPLE_RATE};
use minutes_core::domain::topics::{
    pick_highlights, topic_turns, topic_turns_before_thinning, SentenceVectors, SpokenLine,
};
use minutes_core::domain::SectionId;
use minutes_text_encoder::NexteraBert;
use serde::Deserialize;
use serde_json::{json, Value};

const WIDTH: usize = 256;

#[derive(Deserialize)]
struct Recording {
    id: String,
    lines: Vec<(f64, f64, String)>,
    cuts: Vec<f64>,
}

fn samples(seconds: f64) -> u64 {
    (seconds.max(0.0) * SAMPLE_RATE as f64).round() as u64
}

fn seconds(places: &[u64]) -> Vec<f64> {
    let places = places.iter();
    places.map(|at| *at as f64 / SAMPLE_RATE as f64).collect()
}

fn sentences_of(recording: &Recording) -> Vec<Sentence> {
    split_sentences(recording.lines.iter().map(|line| line.2.as_str()))
}

fn choose(recording: &Recording, vectors: &mut std::slice::Iter<'_, [f32; WIDTH]>) -> Value {
    let sentences = sentences_of(recording);
    let raw: Vec<Vec<f32>> = vectors
        .take(sentences.len())
        .map(|row| row.to_vec())
        .collect();
    let lines: Vec<SpokenLine> = recording
        .lines
        .iter()
        .map(|(start, end, _)| SpokenLine {
            start: samples(*start),
            end: samples(*end),
        })
        .collect();
    let vectors = SentenceVectors::new(&sentences, &raw);
    let first_from =
        |second: f64| sentences.partition_point(|s| recording.lines[s.line].0 < second);
    let starts = [0.0].into_iter().chain(recording.cuts.iter().copied());
    let ends = recording.cuts.iter().copied().chain([f64::MAX]);
    let picks: Vec<Vec<Value>> = starts
        .zip(ends)
        .map(|(start, end)| {
            let within = first_from(start)..first_from(end);
            let picked = pick_highlights(&sentences, &vectors, within);
            let show = |at: usize| json!([sentences[at].line, sentences[at].text]);
            picked.into_iter().map(show).collect()
        })
        .collect();
    json!({
        "id": recording.id,
        "turns": seconds(&topic_turns(&lines, &sentences, &vectors)),
        "turnsBefore": seconds(&topic_turns_before_thinning(&lines, &sentences, &vectors)),
        "picks": picks,
    })
}

/// アプリと同じ道（本文の取り出し → 文の計算 → 変わり目の記録 → 候補）を、そのまま通す
fn candidates(mut doc: SessionDoc, weights: &Path, words: &Path) -> Value {
    let mut reader = NexteraBert::load(weights, words).expect("文を読むモデル");
    let text = doc.text_to_read();
    let sentences = text.sentences();
    let read = |s: &Sentence| reader.describe(&s.text).expect("文の計算");
    let raw: Vec<Vec<f32>> = sentences.iter().map(read).collect();
    let vectors = SentenceVectors::new(&sentences, &raw);
    let before = topic_turns_before_thinning(&text.spoken_lines(), &sentences, &vectors);
    let shown = |doc: &SessionDoc, method| -> Vec<u64> {
        let hints = section_hints(doc, method);
        hints.iter().map(|hint| hint.at_sample).collect()
    };
    let pauses = shown(&doc, SectionMethod::Pauses);
    doc.apply_topic_turns(text.find_turns(&sentences, &vectors, ""))
        .expect("変わり目の記録");
    let starts: Vec<u64> = text.lines.iter().map(|line| line.start).collect();
    json!({
        "lineStarts": seconds(&starts),
        "pauses": seconds(&pauses),
        "turnsBefore": seconds(&before),
        "turns": seconds(&shown(&doc, SectionMethod::Topic)),
    })
}

/// 候補を全部認めた時の、（始まりの秒, 代表文）。どちらの方式も
fn quotes(doc: &SessionDoc, weights: &Path, words: &Path) -> Value {
    let mut reader = NexteraBert::load(weights, words).expect("文を読むモデル");
    let sentences = doc.text_to_read().sentences();
    let read = |s: &Sentence| reader.describe(&s.text).expect("文の計算");
    let raw: Vec<Vec<f32>> = sentences.iter().map(read).collect();
    let vectors = SentenceVectors::new(&sentences, &raw);
    let of_method = |method| -> Vec<Value> {
        let mut doc = doc.clone();
        let turns = doc.text_to_read().find_turns(&sentences, &vectors, "");
        doc.apply_topic_turns(turns).expect("変わり目の記録");
        for (n, hint) in section_hints(&doc, method).iter().enumerate() {
            let id = SectionId::new(format!("{n:026}")).expect("区切りの番号");
            doc.accept_section_hint(id, samples_to_ms(hint.at_sample), method)
                .expect("候補を認める");
        }
        let text = doc.text_to_read();
        let places = doc.quote_places(method);
        let made = places.pick(&text, &sentences, &vectors, "");
        doc.apply_section_quotes(made, method)
            .expect("代表文の記録");
        assert!(doc.has_fresh_section_quotes(method));
        let shown = doc.shown_section_quotes().into_iter();
        shown
            .map(|(at, texts)| json!([at / SAMPLE_RATE, texts]))
            .collect()
    };
    json!({
        "topic": of_method(SectionMethod::Topic),
        "pauses": of_method(SectionMethod::Pauses),
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let input = fs::read(&args[1]).expect("入力のファイル");
    let recordings =
        || -> Vec<Recording> { serde_json::from_slice(&input).expect("録音.json の形") };
    let out = match args[0].as_str() {
        "split" => {
            let texts = |r: &Recording| -> Vec<String> {
                sentences_of(r).into_iter().map(|s| s.text).collect()
            };
            json!(recordings().iter().map(texts).collect::<Vec<_>>())
        }
        "choose" => {
            let bytes = fs::read(&args[2]).expect("列.f32");
            let numbers: Vec<f32> = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect();
            let (rows, _) = numbers.as_chunks::<WIDTH>();
            let mut rows = rows.iter();
            let chosen: Vec<Value> = recordings().iter().map(|r| choose(r, &mut rows)).collect();
            assert!(rows.next().is_none(), "列が余った");
            json!(chosen)
        }
        "session" => {
            let doc = serde_json::from_slice(&input).expect("session.json の形");
            candidates(doc, Path::new(&args[2]), Path::new(&args[3]))
        }
        "quotes" => {
            let doc = serde_json::from_slice(&input).expect("session.json の形");
            quotes(&doc, Path::new(&args[2]), Path::new(&args[3]))
        }
        other => panic!("split か choose か session か quotes を渡してください（{other}）"),
    };
    println!("{out}");
}
