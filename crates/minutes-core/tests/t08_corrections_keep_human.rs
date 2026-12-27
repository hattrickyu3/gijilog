//! T-08（辞書と一括修正の分）：辞書・一括修正を行っても、ロック済みの行の表示と `human` が変わらない。
//! 復旧の分は `t08_recovery_keeps_human.rs`。

mod common;

use common::{doc_with_lines, segment_id, shown, word, Random, NOW};
use minutes_core::correction::rules::Replacement;
use minutes_core::domain::session::SessionDoc;
use minutes_core::domain::RuleId;
use minutes_core::markdown::render_markdown;

fn rule_id(n: u64) -> RuleId {
    RuleId::new(format!("6{n:025}")).unwrap()
}

fn rule(from: &str, to: &str) -> Replacement {
    Replacement::new(from, to, None).unwrap()
}

#[test]
fn t08_dictionary_and_rules_do_not_touch_locked_lines() {
    let mut doc = doc_with_lines(&["ハウスの話", "ハウスの話", "ハウスの話"]);
    // 人が、辞書にも一括修正にも当たる言葉を残したまま直した行と、空にした行
    doc.apply_human_edit(&segment_id(1), "ハウスとハースの話", NOW.into())
        .unwrap();
    doc.apply_human_edit(&segment_id(2), "", NOW.into())
        .unwrap();
    let humans = |doc: &SessionDoc| -> Vec<_> {
        doc.segments().iter().map(|s| s.human().cloned()).collect()
    };
    let machines = |doc: &SessionDoc| -> Vec<_> {
        doc.segments()
            .iter()
            .map(|s| s.machine().cloned())
            .collect()
    };
    let before = (humans(&doc), machines(&doc));

    doc.use_dictionary(&[word(1, "ハース", &["ハウス"])], NOW.into());
    assert_eq!(shown(&doc), ["ハウスとハースの話", "", "ハースの話"]);
    doc.add_rule(rule_id(1), &rule("ハース", "Haas"), vec![], NOW.into())
        .unwrap();
    assert_eq!(shown(&doc), ["ハウスとハースの話", "", "Haasの話"]);
    assert_eq!(
        (humans(&doc), machines(&doc)),
        before,
        "どちらの欄も書かない"
    );
    let markdown = render_markdown(&doc, None);
    assert!(markdown.contains("ハウスとハースの話") && markdown.contains("Haasの話"));

    // 認識結果に戻したら、その時の辞書と一括修正が効く
    doc.revert_to_machine(&segment_id(1)).unwrap();
    assert_eq!(shown(&doc)[0], "Haasの話");
}

/// どんな順番で行っても、人の行は最後に人が書いた文字のまま。ほかの行は認識の原文から決まる
#[test]
fn t08_holds_in_any_order() {
    let words = ["ハウス", "ハース", "Haas", "田中", "田中さん", "経営額"];
    for seed in 1..=300 {
        let mut random = Random::new(seed);
        let mut doc =
            doc_with_lines(&["ハウスと田中", "経営額と田中さん", "ハウスハース", "無関係"]);
        let mut written: Vec<Option<String>> = vec![None; 4];
        let mut rules = Vec::new();
        for step in 0..30 {
            let line = random.between(1, 4);
            let pick = |random: &mut Random| words[random.between(0, 5) as usize];
            let machine_before: Vec<_> = doc
                .segments()
                .iter()
                .map(|s| s.machine().cloned())
                .collect();
            match random.between(0, 4) {
                0 => {
                    let text = format!("人{step}{}", pick(&mut random));
                    doc.apply_human_edit(&segment_id(line), &text, NOW.into())
                        .unwrap();
                    written[line as usize - 1] = Some(text);
                }
                1 => {
                    doc.revert_to_machine(&segment_id(line)).unwrap();
                    written[line as usize - 1] = None;
                }
                2 => {
                    let entry = word(1, pick(&mut random), &[pick(&mut random)]);
                    doc.use_dictionary(&[entry], NOW.into());
                }
                3 => {
                    if let Ok(new) = Replacement::new(pick(&mut random), pick(&mut random), None) {
                        doc.add_rule(rule_id(step), &new, vec![], NOW.into())
                            .unwrap();
                        rules.push(rule_id(step));
                    }
                }
                _ => {
                    if let Some(id) = rules.pop() {
                        doc.remove_rule(&id).unwrap();
                    }
                }
            }
            let shown = shown(&doc);
            for (index, segment) in doc.segments().iter().enumerate() {
                assert_eq!(
                    segment.human().map(|h| h.text()),
                    written[index].as_deref(),
                    "種 {seed}・手順 {step}"
                );
                if let Some(text) = &written[index] {
                    assert_eq!(&shown[index], text, "種 {seed}・手順 {step}");
                }
                assert_eq!(segment.machine().cloned(), machine_before[index]);
            }
        }
    }
}
