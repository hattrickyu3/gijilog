//! T-05・T-07：認識と人の編集がどんな順番で来ても、人の文字が勝つ。

mod common;

use common::{machine, new_doc, seconds, segment_id, Random, NOW};
use minutes_core::domain::segment::{CutReason, RecogState, RecognitionOutcome};
use minutes_core::domain::session::SessionDoc;

/// 「最後に人が何をしたか」だけを覚えておく、答え合わせ用の記録
#[derive(Clone, Default)]
struct Expected {
    human: Option<String>,
    speaker: Option<String>,
}

const LINES: u64 = 4;

#[test]
fn t05_any_order_keeps_the_last_human_text() {
    let mut edits_after_done = 0;
    let mut results_after_edit = 0;
    for seed in 0..500 {
        let mut random = Random::new(seed);
        let mut doc = new_doc("順番の試験");
        for n in 0..LINES {
            doc.append_segment(
                segment_id(n + 1),
                seconds(n * 10, n * 10 + 10),
                CutReason::Pause,
            )
            .unwrap();
        }
        let mut expected = vec![Expected::default(); LINES as usize];
        for step in 0..60 {
            let line = random.between(0, LINES - 1);
            let id = segment_id(line + 1);
            let want = &mut expected[line as usize];
            let before = doc.clone();
            let succeeded = match random.between(0, 7) {
                0 => doc.start_next_recognition().is_some(),
                1 | 2 => {
                    let outcome = match random.between(0, 3) {
                        0 => RecognitionOutcome::NoSpeech,
                        1 => RecognitionOutcome::Failed {
                            code: "X".into(),
                            attempts: 2,
                        },
                        _ => RecognitionOutcome::Text(machine(&format!("認識{step}"))),
                    };
                    let ok = doc.apply_recognition(&id, outcome).is_ok();
                    results_after_edit += u32::from(ok && want.human.is_some());
                    ok
                }
                3 => doc.retry_recognition(&id).is_ok(),
                7 => {
                    let name = ["", "先生", "学生"][random.between(0, 2) as usize];
                    doc.set_speaker(&id, name, NOW.into()).unwrap();
                    want.speaker = Some(name.to_owned()).filter(|n| !n.is_empty());
                    true
                }
                4 => {
                    doc.revert_to_machine(&id).unwrap();
                    want.human = None;
                    true
                }
                _ => {
                    let text = if random.between(0, 5) == 0 {
                        String::new()
                    } else {
                        format!("人{step}")
                    };
                    let shown = doc
                        .effective_text(doc.segment(&id).unwrap())
                        .unwrap_or_default();
                    doc.apply_human_edit(&id, &text, NOW.into()).unwrap();
                    if want.human.is_some() || shown != text {
                        want.human = Some(text);
                    }
                    let done = *doc.segment(&id).unwrap().recog() == RecogState::Done;
                    edits_after_done += u32::from(done);
                    true
                }
            };
            if !succeeded {
                assert_eq!(doc, before, "断られた操作は何も変えない");
            }
            assert!(doc.rev() <= before.rev() + 1);
            assert_eq!(
                doc.rev() == before.rev(),
                doc == before,
                "変えたら rev が進む"
            );
            check(&doc, &expected, seed);
        }
    }
    // 肝心の順番が実際に試されていること
    assert!(edits_after_done > 100 && results_after_edit > 100);
}

fn check(doc: &SessionDoc, expected: &[Expected], seed: u64) {
    doc.check_invariants().unwrap();
    for (segment, want) in doc.segments().iter().zip(expected) {
        let human = segment.human().map(|h| h.text().to_owned());
        assert_eq!(human, want.human, "seed {seed}");
        assert_eq!(segment.is_locked(), want.human.is_some());
        assert_eq!(segment.speaker(), want.speaker.as_deref(), "seed {seed}");
        if let Some(text) = &want.human {
            assert_eq!(doc.effective_text(segment).as_ref(), Some(text));
        }
    }
}

#[test]
fn t07_edit_before_recognition_stays_visible() {
    let mut doc = new_doc("先に書く");
    let id = segment_id(1);
    doc.append_segment(id.clone(), seconds(0, 10), CutReason::Pause)
        .unwrap();
    doc.apply_human_edit(&id, "人が先に書いた", NOW.into())
        .unwrap();
    doc.start_next_recognition().unwrap();
    doc.apply_recognition(&id, RecognitionOutcome::Text(machine("後から来た認識")))
        .unwrap();

    let segment = doc.segment(&id).unwrap();
    assert_eq!(doc.effective_text(segment).unwrap(), "人が先に書いた");
    assert_eq!(
        segment.machine().unwrap().text,
        "後から来た認識",
        "裏では残す"
    );

    doc.revert_to_machine(&id).unwrap();
    let segment = doc.segment(&id).unwrap();
    assert_eq!(doc.effective_text(segment).unwrap(), "後から来た認識");
}
