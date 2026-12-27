//! 区切りの決まり（設計書 5.7）：手で入れる・動かす・つなげる・候補に答える。
//! どれも保存され、起動し直しても、議事録.md でも同じになる。

mod common;

use std::fs;

use common::recording::{mic_audio, quick_timings, FakeMics, Studio};
use common::{new_doc, section_id};
use minutes_core::domain::session::{SessionDoc, SessionState};
use minutes_core::domain::view::{ErrorCode, SessionView};
use minutes_core::ports::CoreEvent;

const SECOND: usize = 16_000;

fn studio(name: &str) -> Studio {
    Studio::ready(name, FakeMics::with(&["A"]), quick_timings())
}

fn speak(studio: &Studio, lines: usize) {
    for _ in 0..lines {
        studio.mics.hear(mic_audio(5_000, 6 * SECOND));
        studio.mics.hear(mic_audio(0, 2 * SECOND));
    }
}

fn quiet(studio: &Studio, seconds: usize) {
    studio.mics.hear(mic_audio(0, seconds * SECOND));
}

fn stop(studio: &mut Studio, id: &str) {
    studio.mics.wait_until_heard();
    studio.service.stop_recording(id).unwrap();
    studio.wait_state(SessionState::Ready);
}

fn view(studio: &Studio, id: &str) -> SessionView {
    studio.service.session_view(id).unwrap()
}

fn marks(studio: &Studio, id: &str) -> Vec<(u64, String)> {
    let sections = view(studio, id).sections.into_iter();
    sections.map(|s| (s.at_ms, s.title)).collect()
}

fn hints(studio: &Studio, id: &str) -> Vec<u64> {
    let hints = view(studio, id).section_hints.into_iter();
    hints.map(|h| h.at_ms).collect()
}

fn markdown(studio: &Studio, id: &str) -> String {
    let folder = studio.service.saved_folder(id).unwrap();
    fs::read_to_string(folder.join("議事録.md")).unwrap()
}

#[test]
fn a_section_can_be_put_at_this_moment_only_while_recording() {
    let mut studio = studio("sec-now");
    let id = studio.start().summary.id;
    speak(&studio, 1);
    quiet(&studio, 1);
    studio.mics.wait_until_heard();
    studio.service.add_section(&id, None, "本題").unwrap();
    quiet(&studio, 2);
    speak(&studio, 1);
    stop(&mut studio, &id);

    let lines = view(&studio, &id).segments;
    let marked = marks(&studio, &id);
    assert_eq!(marked, [(9_000, "本題".to_owned())]);
    assert!(lines[0].end_ms <= 9_000 && 9_000 < lines[1].start_ms);
    let text = markdown(&studio, &id);
    let (head, rest) = text.split_once("\n## 本題\n").expect("区切りが無い");
    assert_eq!(
        (head.matches("音量").count(), rest.matches("音量").count()),
        (1, 1)
    );

    let refused = studio.service.add_section(&id, None, "").unwrap_err();
    assert_eq!(refused.code, ErrorCode::NotRecording);
    let studio = studio.relaunch();
    assert_eq!(marks(&studio, &id), marked);
    studio.service.shutdown();
}

#[test]
fn moving_and_joining_sections_survive_a_restart() {
    let mut studio = studio("sec-move");
    let id = studio.start().summary.id;
    speak(&studio, 4);
    stop(&mut studio, &id);
    let starts: Vec<u64> = view(&studio, &id)
        .segments
        .iter()
        .map(|s| s.start_ms)
        .collect();
    let service = &studio.service;
    let a = service.add_section(&id, Some(starts[1]), "A").unwrap().id;
    let b = service.add_section(&id, Some(starts[2]), "B").unwrap().id;
    let before = marks(&studio, &id);
    let taken = service.move_section(&id, &a, starts[2]).unwrap_err();
    assert_eq!(taken.code, ErrorCode::InvalidInput);
    assert!(service.move_section(&id, &a, 999_999_999).is_err());
    assert_eq!(marks(&studio, &id), before, "断られたら何も変えない");

    // 前の区切りを、後ろの区切りより後ろへ動かしても、時刻の順に並ぶ
    service.move_section(&id, &a, starts[3]).unwrap();
    let moved = [(starts[2], "B".to_owned()), (starts[3], "A".to_owned())];
    assert_eq!(marks(&studio, &id), moved);
    studio.wait_saved(&id);
    let text = markdown(&studio, &id);
    assert!(text.find("## B") < text.find("## A"), "{text}");

    // つなげると本文はそのままで、見出しだけが消える
    let studio = studio.relaunch();
    assert_eq!(marks(&studio, &id), moved);
    studio.service.remove_section(&id, &b).unwrap();
    studio.wait_saved(&id);
    let text = markdown(&studio, &id);
    assert!(!text.contains("## B") && text.matches("音量5000").count() == 4);
    let studio = studio.relaunch();
    assert_eq!(marks(&studio, &id), [(starts[3], "A".to_owned())]);
    studio.service.shutdown();
}

#[test]
fn candidates_become_sections_only_when_accepted() {
    let mut studio = studio("sec-hint");
    let id = studio.start().summary.id;
    // 長い間が2か所（およそ132秒と264秒）
    speak(&studio, 16);
    quiet(&studio, 4);
    speak(&studio, 16);
    quiet(&studio, 4);
    speak(&studio, 1);
    stop(&mut studio, &id);
    // 仕上がったら、画面に全体を取り直させる（候補が届く）
    let told = studio.seen.iter().any(|e| {
        matches!(e, CoreEvent::SessionUpdated { summary, reload: true, .. }
            if summary.state == SessionState::Ready)
    });
    assert!(told);

    let lines = view(&studio, &id).segments;
    let offered = hints(&studio, &id);
    assert_eq!(offered, [lines[16].start_ms, lines[32].start_ms]);
    assert!(marks(&studio, &id).is_empty(), "認めるまでは区切りではない");
    assert!(!markdown(&studio, &id).contains("\n## "));

    let service = &studio.service;
    assert!(service.accept_section_hint(&id, offered[0] + 1).is_err());
    let accepted = service.accept_section_hint(&id, offered[0]).unwrap();
    assert_eq!(
        hints(&studio, &id),
        [offered[1]],
        "もう1つの場所は変わらない"
    );
    service.decline_section_hint(&id, offered[1]).unwrap();
    assert!(service.decline_section_hint(&id, offered[1]).is_err());
    let marked = [(offered[0], String::new())];
    assert_eq!(marks(&studio, &id), marked);

    let studio = studio.relaunch();
    assert_eq!(marks(&studio, &id), marked);
    assert!(hints(&studio, &id).is_empty(), "断ったものは二度と出ない");
    let text = markdown(&studio, &id);
    assert_eq!(text.matches("\n## ").count(), 1, "{text}");
    // 認めた後で消した所も、勧め直さない
    studio.service.remove_section(&id, &accepted.id).unwrap();
    assert!(hints(&studio, &id).is_empty());
    studio.service.shutdown();
}

/// M4 までの版が書いた記録は、そのまま読め、何も変えなければ同じ形で書き戻る
#[test]
fn records_from_before_this_stage_keep_their_shape() {
    let mut doc = new_doc("前の版");
    let json = serde_json::to_value(&doc).unwrap();
    let fields: Vec<_> = json.as_object().unwrap().keys().cloned().collect();
    assert!(!fields.contains(&"declinedSections".to_owned()));
    let mut old = json.clone();
    old["rules"] = serde_json::json!([{
        "id": "60000000000000000000000001", "from": "ハウス", "to": "Haas",
        "excluded": [], "createdAt": common::NOW
    }]);
    let read: SessionDoc = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), old);
    doc.add_section_now(section_id(1), 0, "").unwrap();
    doc.remove_section(&section_id(1)).unwrap();
    let json = serde_json::to_value(&doc).unwrap();
    assert_eq!(json["declinedSections"], serde_json::json!([0]));
}
