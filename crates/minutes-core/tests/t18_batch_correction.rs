//! T-18：一括修正。除外した行とロック済みの行が変わらない。取り消すと元に戻る。
//! `田中→田中さん` を当てても文字が増え続けない。

mod common;

use common::{doc_with_lines, finished, seconds, segment_id, shown, word, Random, NOW};
use minutes_core::correction::rules::{preview, Replacement};
use minutes_core::domain::session::SessionDoc;
use minutes_core::domain::time::SampleRange;
use minutes_core::domain::RuleId;

fn rule_id(n: u64) -> RuleId {
    RuleId::new(format!("6{n:025}")).unwrap()
}

fn rule(from: &str, to: &str, span: Option<SampleRange>) -> Replacement {
    Replacement::new(from, to, span).unwrap()
}

#[test]
fn t18_only_the_lines_shown_beforehand_change_and_undo_restores_them() {
    let mut doc = finished(doc_with_lines(&[
        "ハウスとハウス",
        "ハウスは人の行",
        "ハウスは外す行",
        "関係ない行",
    ]));
    doc.apply_human_edit(&segment_id(2), "ハウスのままにした", NOW.into())
        .unwrap();
    let before = doc.clone();
    let replacement = rule("ハウス", "Haas", None);

    let found = preview(&doc, &replacement);
    assert_eq!(doc, before, "下見は何も変えない");
    assert_eq!((found.open_places(), found.locked_places()), (3, 1));
    assert_eq!(found.locked[0].segment_id, segment_id(2).to_string());

    doc.add_rule(rule_id(1), &replacement, vec![segment_id(3)], NOW.into())
        .unwrap();
    assert_eq!(
        shown(&doc),
        [
            "HaasとHaas",
            "ハウスのままにした",
            "ハウスは外す行",
            "関係ない行"
        ]
    );
    assert_eq!(shown(&doc)[0], found.hits[0].after, "見せた通りになる");

    doc.remove_rule(&rule_id(1)).unwrap();
    assert_eq!(shown(&doc), shown(&before));
    assert_eq!(doc.segments(), before.segments());
    assert!(doc.remove_rule(&rule_id(1)).is_err(), "2度は取り消せない");
}

#[test]
fn t18_text_does_not_keep_growing() {
    let mut doc = finished(doc_with_lines(&["田中と田中さん"]));
    let replacement = rule("田中", "田中さん", None);
    doc.add_rule(rule_id(1), &replacement, vec![], NOW.into())
        .unwrap();
    for _ in 0..3 {
        assert_eq!(shown(&doc), ["田中さんと田中さん"]);
    }
    let json = serde_json::to_vec(&doc).unwrap();
    let read: SessionDoc = serde_json::from_slice(&json).unwrap();
    assert_eq!(shown(&read), ["田中さんと田中さん"]);
    let again = doc.clone();
    assert!(doc
        .add_rule(rule_id(2), &replacement, vec![], NOW.into())
        .is_err());
    assert_eq!(doc, again, "変わる所が無ければ、断って何も変えない");
}

#[test]
fn a_range_touches_only_the_lines_that_start_inside_it() {
    let mut doc = finished(doc_with_lines(&["ハウス", "ハウス", "ハウス", "ハウス"]));
    let middle = rule("ハウス", "Haas", Some(seconds(10, 30)));
    assert_eq!(preview(&doc, &middle).hits.len(), 2);
    doc.add_rule(rule_id(1), &middle, vec![], NOW.into())
        .unwrap();
    assert_eq!(shown(&doc), ["ハウス", "Haas", "Haas", "ハウス"]);
}

#[test]
fn rules_work_on_what_the_dictionary_made_visible_and_on_lines_to_come() {
    let mut doc = doc_with_lines(&["ハウスの話"]);
    doc.use_dictionary(&[word(1, "ハース", &["ハウス"])], NOW.into());
    let replacement = rule("ハース", "Haas", None);
    assert_eq!(preview(&doc, &replacement).hits[0].before, "ハースの話");
    doc.add_rule(rule_id(1), &replacement, vec![], NOW.into())
        .unwrap();
    let id = segment_id(2);
    doc.append_segment(
        id.clone(),
        seconds(10, 20),
        minutes_core::domain::segment::CutReason::Pause,
    )
    .unwrap();
    doc.start_next_recognition().unwrap();
    let heard = common::machine("次もハウス");
    doc.apply_recognition(
        &id,
        minutes_core::domain::segment::RecognitionOutcome::Text(heard),
    )
    .unwrap();
    assert_eq!(shown(&doc), ["Haasの話", "次もHaas"]);
}

/// でたらめな順で当てて、逆の順でなくても取り消しても、いつも「見せた通り」になる
#[test]
fn t18_preview_always_matches_and_undo_leaves_nothing_behind() {
    let words = ["あ", "ああ", "あい", "い", "いあ", ""];
    let lines = ["ああい", "いああい", "あいあいあ", "いい", "うえ"];
    for seed in 1..=300 {
        let mut random = Random::new(seed);
        let mut doc = finished(doc_with_lines(&lines));
        doc.apply_human_edit(&segment_id(2), "いああいあ", NOW.into())
            .unwrap();
        let start = shown(&doc);
        let mut added = Vec::new();
        for step in 0..12 {
            let mut pick = || words[random.between(0, 5) as usize];
            let Ok(replacement) = Replacement::new(pick(), pick(), None) else {
                continue;
            };
            let excluded = segment_id(random.between(1, 5));
            let before = shown(&doc);
            let found = preview(&doc, &replacement);
            let result = doc.add_rule(
                rule_id(step),
                &replacement,
                vec![excluded.clone()],
                NOW.into(),
            );
            let after = shown(&doc);
            for (index, segment) in doc.segments().iter().enumerate() {
                let id = segment.id();
                let hit = found.hits.iter().find(|h| h.segment_id == id.as_str());
                let wanted = match hit {
                    Some(hit) if *id != excluded && result.is_ok() => &hit.after,
                    _ => &before[index],
                };
                assert_eq!(&after[index], wanted, "種 {seed}・手順 {step}");
            }
            if result.is_ok() {
                added.push(rule_id(step));
            }
        }
        while !added.is_empty() {
            let index = random.between(0, added.len() as u64 - 1) as usize;
            doc.remove_rule(&added.remove(index)).unwrap();
        }
        assert_eq!(shown(&doc), start, "種 {seed}");
    }
}
