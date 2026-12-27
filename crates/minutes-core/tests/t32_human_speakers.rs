//! T-32：人が決めた話者が残ること。整理と人の操作がどの順で来ても、人の欄は機械に変えられない。

mod common;

use std::collections::BTreeMap;

use common::{doc_with_lines, machine, seconds, segment_id, Random, NOW};
use minutes_core::domain::segment::{EditEffect, RecognitionOutcome};
use minutes_core::domain::session::SessionDoc;
use minutes_core::domain::speakers::{SpeakerStage, SpeakerTurn};
use minutes_core::domain::UnknownFields;

const LINES: u64 = 12;

fn turns(numbers: &[u32]) -> Vec<SpeakerTurn> {
    (0_u64..)
        .zip(numbers)
        .filter(|(_, number)| **number > 0)
        .map(|(n, number)| SpeakerTurn {
            range: seconds(n * 10, n * 10 + 10),
            speaker: *number,
            unknown: UnknownFields::new(),
        })
        .collect()
}

fn doc_with(numbers: &[u32]) -> SessionDoc {
    let texts: Vec<String> = (0..numbers.len()).map(|n| format!("文{n}")).collect();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let mut doc = doc_with_lines(&texts);
    doc.begin_speakers("m").unwrap();
    doc.apply_speakers(turns(numbers), SpeakerStage::Provisional, "m")
        .unwrap();
    doc
}

fn labels(doc: &SessionDoc) -> Vec<String> {
    let book = doc.speaker_book();
    let shown = doc.segments().iter().map(|line| book.shown(line));
    shown.map(|s| s.map_or("-".into(), |s| s.label)).collect()
}

fn name(doc: &mut SessionDoc, line: u64, name: &str) -> EditEffect {
    doc.name_speaker(&segment_id(line), name, NOW.into())
        .unwrap()
}

#[test]
fn a_name_goes_to_all_lines_of_the_number_and_survives_new_numbers() {
    let mut doc = doc_with(&[1, 2, 1, 2, 0]);
    assert_eq!(name(&mut doc, 2, "鈴木"), EditEffect::Changed);
    assert_eq!(labels(&doc), ["話者1", "鈴木", "話者1", "鈴木", "-"]);
    assert_eq!(name(&mut doc, 4, "鈴木"), EditEffect::Unchanged);
    // 番号が入れ替わり、行も増えた
    doc.apply_speakers(turns(&[2, 1, 2, 1, 1]), SpeakerStage::Settled, "m")
        .unwrap();
    assert_eq!(labels(&doc), ["話者2", "鈴木", "話者2", "鈴木", "鈴木"]);
    assert_eq!(name(&mut doc, 5, ""), EditEffect::Changed);
    assert_eq!(labels(&doc), ["話者2", "話者1", "話者2", "話者1", "話者1"]);
    assert!(doc.speakers_human().is_empty());
}

/// 1人が2つに割れたら、多く含む方だけが名前を受け継ぐ。両方に同じ名前を付ければ、1人として扱える
#[test]
fn a_split_leaves_the_name_on_the_larger_part() {
    let mut doc = doc_with(&[1, 1, 1, 1, 1]);
    name(&mut doc, 1, "田中先生");
    doc.apply_speakers(turns(&[1, 1, 2, 2, 2]), SpeakerStage::Settled, "m")
        .unwrap();
    let names = ["話者1", "話者1", "田中先生", "田中先生", "田中先生"];
    assert_eq!(labels(&doc), names);
    name(&mut doc, 1, "田中先生");
    assert_eq!(labels(&doc), ["田中先生"; 5]);
    // 片方の名前だけを変えても、もう片方は変わらない
    name(&mut doc, 1, "鈴木");
    assert_eq!(labels(&doc)[..3], ["鈴木", "鈴木", "田中先生"]);
}

/// 2人が1つに混ざったら、多く含む方の名前が出る。もう片方の名前も記録には残る
#[test]
fn a_merge_shows_the_larger_name_and_keeps_the_other() {
    let mut doc = doc_with(&[1, 1, 1, 2, 2]);
    name(&mut doc, 1, "田中先生");
    name(&mut doc, 4, "鈴木");
    doc.apply_speakers(turns(&[1, 1, 1, 1, 1]), SpeakerStage::Provisional, "m")
        .unwrap();
    assert_eq!(labels(&doc), ["田中先生"; 5]);
    assert_eq!(doc.speakers_human().len(), 2);
    let mut apart = doc.clone();
    apart
        .apply_speakers(turns(&[1, 1, 1, 2, 2]), SpeakerStage::Settled, "m")
        .unwrap();
    assert_eq!(labels(&apart)[3], "鈴木", "分かれ直せば、また出る");
    // 混ざったまま外したら、隠れていた名前が急に出てこない
    name(&mut doc, 1, "");
    assert_eq!(labels(&doc), ["話者1"; 5]);
}

#[test]
fn a_line_without_a_number_cannot_name_a_group() {
    let mut doc = doc_with(&[1, 0]);
    let before = doc.clone();
    let mut try_name = |line, name: &str| doc.name_speaker(&segment_id(line), name, NOW.into());
    assert!(try_name(2, "鈴木").is_err());
    assert!(try_name(99, "鈴木").is_err());
    assert!(try_name(1, "一\n二").is_err());
    assert!(try_name(1, &"名".repeat(51)).is_err());
    assert_eq!(doc, before);
}

/// 人の操作と機械の結果を、でたらめな順で当てる
#[test]
fn t32_no_order_of_events_changes_what_people_decided() {
    for seed in 0..300 {
        let mut random = Random::new(seed);
        let mut doc = doc_with(&[1; LINES as usize]);
        let mut texts: BTreeMap<u64, String> = BTreeMap::new();
        let mut speakers: BTreeMap<u64, String> = BTreeMap::new();
        for step in 0..40 {
            let line = random.between(1, LINES);
            let id = segment_id(line);
            let rev = doc.rev();
            match random.between(0, 4) {
                0 => {
                    let text = format!("人の文字{step}");
                    doc.apply_human_edit(&id, &text, NOW.into()).unwrap();
                    texts.insert(line, text);
                }
                1 => {
                    let who = format!("行の人{step}");
                    doc.set_speaker(&id, &who, NOW.into()).unwrap();
                    speakers.insert(line, who);
                }
                2 => {
                    let who = format!("束の人{step}");
                    if doc.name_speaker(&id, &who, NOW.into()).is_ok() {
                        // 名前を付けた行に、すぐその名前が出る（行に付けた名前がある行は別）
                        let wanted = speakers.get(&line).unwrap_or(&who);
                        assert_eq!(labels(&doc)[line as usize - 1], *wanted, "seed {seed}");
                    }
                }
                _ => {
                    let human = doc.speakers_human().to_vec();
                    let numbers: Vec<u32> =
                        (0..LINES).map(|_| random.between(0, 3) as u32).collect();
                    doc.apply_speakers(turns(&numbers), SpeakerStage::Provisional, "m")
                        .unwrap();
                    assert_eq!(
                        doc.speakers_human(),
                        human,
                        "seed {seed}：機械は人の欄に触れない"
                    );
                }
            }
            assert!(doc.rev() <= rev + 1);
            for (line, text) in &texts {
                let segment = doc.segment(&segment_id(*line)).unwrap();
                assert_eq!(segment.human().unwrap().text(), text, "seed {seed}");
            }
            for (line, who) in &speakers {
                let segment = doc.segment(&segment_id(*line)).unwrap();
                assert_eq!(segment.speaker(), Some(who.as_str()), "seed {seed}");
            }
        }
        doc.check_invariants().unwrap();
        let json = serde_json::to_string(&doc).unwrap();
        let again: SessionDoc = serde_json::from_str(&json).unwrap();
        assert_eq!(again, doc, "書いて読み直しても同じ");
    }
}

/// 話者分別を使わない議事録の記録は、前の版と同じ形。使った記録の知らない項目も残す
#[test]
fn the_record_keeps_its_shape_and_unknown_fields() {
    let plain = serde_json::to_value(doc_with_lines(&["文"])).unwrap();
    assert!(plain.get("speakersAuto").is_none() && plain.get("speakersHuman").is_none());
    assert_eq!(plain["schemaVersion"], 1);

    let mut doc = doc_with(&[1, 1]);
    name(&mut doc, 1, "田中先生");
    let mut json = serde_json::to_value(&doc).unwrap();
    json["speakersAuto"]["later"] = "a".into();
    json["speakersAuto"]["turns"][0]["later"] = "b".into();
    json["speakersHuman"][0]["later"] = "c".into();
    let mut read: SessionDoc = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), json);
    read.start_next_recognition();
    let retry = RecognitionOutcome::Text(machine("遅れて来た文字"));
    assert!(read.apply_recognition(&segment_id(1), retry).is_err());
    assert_eq!(serde_json::to_value(&read).unwrap(), json);
}
