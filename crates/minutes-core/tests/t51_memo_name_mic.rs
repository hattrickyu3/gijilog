//! T-51：録音の画面で新しくできること。自分のメモ、名前なしで止めた時の名前、録音中のマイクの切り替え、使っている量。
//! どれも、本文・人の欄・つないだ AI へ渡す文字には触れない。
mod common;

use common::recording::{mic_audio, quick_timings, request, FakeMics, Studio};
use common::{doc_with_lines, finished, new_doc, NOW};
use minutes_core::domain::session::{SessionDoc, SessionState, MAX_MEMO_CHARS};
use minutes_core::domain::view::ErrorCode;
use minutes_core::domain::MemoId;
use minutes_core::markdown::render_markdown;
use minutes_core::store::export::folder_title;
use serde_json::json;

const SECOND: usize = 16_000;
const DATED: &str = "12月24日（木）10:30の録音";

fn memo_id(n: u64) -> MemoId {
    MemoId::new(format!("7{n:025}")).unwrap()
}

fn add(doc: &mut SessionDoc, n: u64, seconds: u64, text: &str) {
    doc.add_memo(memo_id(n), seconds * SECOND as u64, text, NOW.into())
        .unwrap();
}

fn studio(name: &str, mics: &FakeMics) -> Studio {
    Studio::ready(name, mics.clone(), quick_timings())
}

// ---- 自分のメモ ----

#[test]
fn memos_stay_in_time_order_and_bad_ones_change_nothing() {
    let mut doc = new_doc("メモ");
    add(&mut doc, 1, 5, "  後の話  \r\n2行目");
    add(&mut doc, 2, 1, "先の話");
    add(&mut doc, 3, 5, "同じ時刻なら、書いた順");
    let texts: Vec<_> = doc.memos().iter().map(|m| m.text.as_str()).collect();
    assert_eq!(
        texts,
        ["先の話", "後の話  \n2行目", "同じ時刻なら、書いた順"]
    );

    let rev = doc.rev();
    let longest = "字".repeat(MAX_MEMO_CHARS);
    for bad in ["", " \n ", "見えない\u{0007}文字", &format!("{longest}字")] {
        assert!(doc.add_memo(memo_id(9), 0, bad, NOW.into()).is_err());
    }
    assert!(doc.remove_memo(&memo_id(9)).is_err());
    assert_eq!((doc.rev(), doc.memos().len()), (rev, 3));
    add(&mut doc, 4, 9, &longest);
    doc.remove_memo(&memo_id(4)).unwrap();
    assert_eq!((doc.rev(), doc.memos().len()), (rev + 2, 3));
}

/// 録り終えた後は、音声の終わりより後ろには置けない（終わりに合わせる）
#[test]
fn a_memo_after_the_end_is_placed_at_the_end() {
    let mut doc = finished(doc_with_lines(&["一つ目"]));
    let end = doc.track().total_samples();
    add(&mut doc, 1, 9_999, "終わりのメモ");
    assert_eq!(doc.memos()[0].at_sample, end);
}

/// メモが無い議事録は、記録も議事録.md も前の版と同じ形
#[test]
fn without_memos_the_shape_is_the_same_as_before() {
    let mut doc = finished(doc_with_lines(&["一つ目", "二つ目"]));
    let before = (
        serde_json::to_value(&doc).unwrap(),
        render_markdown(&doc, None),
    );
    assert!(before.0.get("memos").is_none());
    assert!(!before.1.contains("自分のメモ") && !before.1.contains("## 本文"));
    add(&mut doc, 1, 0, "# 見出しではない\n- *項目ではない*");
    let text = render_markdown(&doc, None);
    assert!(
        text.contains("\n## 自分のメモ\n\n- 00:00:00　# 見出しではない\n  \\- \\*項目ではない\\*\n\n## 本文\n"),
        "{text}"
    );
    doc.remove_memo(&memo_id(1)).unwrap();
    assert_eq!(render_markdown(&doc, None), before.1);
}

/// つないだ AI へ渡す文字は、メモを足しても1文字も変わらない
#[test]
fn memos_are_never_handed_to_the_linked_ai() {
    let mut studio = studio("t51-ai", &FakeMics::with(&["A"]));
    studio.link_ai();
    let id = studio.record_talk(&["一つ目の話です", "二つ目の話です"]);
    let handed = || {
        [
            ("find_minutes", json!({})),
            ("find_minutes", json!({ "query": "ひみつ" })),
            ("read_minutes", json!({ "id": id })),
            ("read_summaries", json!({ "id": id })),
        ]
        .map(|(tool, args)| studio.ask_ai(tool, args))
    };
    let before = handed();
    assert!(before[2].as_ref().unwrap().contains("一つ目の話です"));
    studio
        .service
        .add_memo(&id, Some(0), "ひみつのメモ")
        .unwrap();
    assert_eq!(handed(), before);
}

#[test]
fn a_memo_written_while_recording_gets_the_time_now_and_survives_a_restart() {
    let mics = FakeMics::with(&["A"]);
    let mut studio = studio("t51-memo", &mics);
    let id = studio.start().summary.id;
    mics.hear(mic_audio(5_000, 2 * SECOND));
    mics.wait_until_heard();
    let reply = studio.service.add_memo(&id, None, "ここ大事").unwrap();
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    let shown = studio.service.session_view(&id).unwrap().memos;
    assert_eq!(shown.len(), 1);
    assert_eq!(
        (shown[0].id.as_str(), shown[0].text.as_str()),
        (reply.id.as_str(), "ここ大事")
    );
    assert!(
        shown[0].at_ms > 0 && shown[0].at_ms <= 2_000,
        "{}",
        shown[0].at_ms
    );
    // 止めた後の「今」は無い
    let error = studio.service.add_memo(&id, None, "今").unwrap_err();
    assert_eq!(error.code, ErrorCode::NotRecording);
    assert!(studio.markdown(&id).contains("ここ大事"));

    let studio = studio.relaunch();
    studio.service.add_memo(&id, Some(0), "後から").unwrap();
    studio.service.remove_memo(&id, &reply.id).unwrap();
    let text = studio.markdown(&id);
    assert!(
        text.contains("後から") && !text.contains("ここ大事"),
        "{text}"
    );
    studio.service.shutdown();
}

// ---- 名前なしで止めた時の名前 ----

#[test]
fn stopping_without_a_name_uses_the_date_and_a_given_name_stays() {
    let titled = |title: &str| {
        let mut doc = new_doc(title);
        doc.begin_finalizing(0).unwrap();
        doc.title().to_owned()
    };
    assert_eq!(titled(" "), DATED);
    assert_eq!(titled("経営学"), "経営学");

    let mut doc = finished(new_doc("経営学"));
    doc.rename("", None).unwrap();
    assert_eq!(doc.title(), DATED, "録り終えた後に空へ変えた時も同じ");
}

/// 書き出したフォルダの名前は、前と同じ形。日時を2回書かない
#[test]
fn the_folder_of_an_unnamed_recording_does_not_repeat_the_date() {
    let mics = FakeMics::with(&["A"]);
    let mut studio = studio("t51-name", &mics);
    let view = studio.service.start_recording(&request("", None)).unwrap();
    let id = view.summary.id;
    assert_eq!(view.summary.title, "無題の録音", "録音の間は、まだ決めない");
    let stopped = studio.service.stop_recording(&id).unwrap();
    assert_eq!(stopped.title, DATED);
    assert_eq!(studio.wait_state(SessionState::Ready).title, DATED);
    let folder = studio.service.saved_folder(&id).unwrap();
    let name = folder.file_name().unwrap().to_string_lossy();
    assert_eq!(name, format!("2026-12-24_1030_{}", folder_title("")));
    assert!(studio.markdown(&id).starts_with(&format!("# {DATED}\n")));
    studio.service.shutdown();
}

// ---- 録音中のマイクの切り替え ----

#[test]
fn switching_the_microphone_keeps_recording_without_losing_sound() {
    let mics = FakeMics::with(&["A", "B"]);
    let mut studio = studio("t51-mic", &mics);
    let id = studio.start().summary.id;
    assert_eq!(studio.service.recording_mic(&id).unwrap(), "A");
    mics.hear(mic_audio(5_000, 2 * SECOND));
    mics.wait_until_heard();
    let summary = studio.service.switch_mic(&id, "B").unwrap();
    assert_eq!(summary.state, SessionState::Recording);
    assert_eq!(studio.service.recording_mic(&id).unwrap(), "B");
    mics.hear(mic_audio(9_000, 2 * SECOND));
    mics.wait_until_heard();
    // 同じマイクを選び直しても、開き直さない
    studio.service.switch_mic(&id, "B").unwrap();
    assert_eq!(mics.opened(), ["A", "B"]);
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    let sound = studio.exported_audio(&id);
    assert_eq!(
        sound.len(),
        4 * SECOND,
        "前のマイクの音も、後のマイクの音も全部ある"
    );
    assert!(sound[SECOND] < 6_000 && sound[3 * SECOND] > 8_000);
    studio.service.shutdown();
}

#[test]
fn a_microphone_that_cannot_be_opened_leaves_the_recording_as_it_is() {
    let mics = FakeMics::with(&["A"]);
    let mut studio = studio("t51-mic-gone", &mics);
    let id = studio.start().summary.id;
    let error = studio.service.switch_mic(&id, "無い").unwrap_err();
    assert_eq!(error.code, ErrorCode::MicNotFound);
    assert_eq!(studio.service.recording_mic(&id).unwrap(), "A");
    mics.hear(mic_audio(5_000, SECOND));
    mics.wait_until_heard();
    studio.service.pause_recording(&id).unwrap();
    let error = studio.service.switch_mic(&id, "A").unwrap_err();
    assert_eq!(
        error.code,
        ErrorCode::NotRecording,
        "止まっている間は「再開」で選ぶ"
    );
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    assert_eq!(studio.exported_audio(&id).len(), SECOND);
    assert!(studio.service.switch_mic(&id, "A").is_err());
    studio.service.shutdown();
}

// ---- 使っている量 ----

#[test]
fn the_amount_used_counts_records_and_exported_files_only() {
    let mics = FakeMics::with(&["A"]);
    let mut studio = studio("t51-size", &mics);
    assert_eq!(studio.service.storage_used().unwrap(), 0);
    let id = studio.record_talk(&["一つ目"]);
    studio.markdown(&id);
    let used = studio.service.storage_used().unwrap();
    let sound = std::fs::metadata(studio.service.saved_folder(&id).unwrap().join("音声.wav"))
        .unwrap()
        .len();
    assert!(used > sound, "{used} {sound}");
    // 保存先にある、ほかのファイルは数えない
    std::fs::write(studio.saved_root().join("ほか.bin"), vec![0; 999_999]).unwrap();
    assert!(studio.service.storage_used().unwrap() < used + 99_999);
    studio.service.shutdown();
}
