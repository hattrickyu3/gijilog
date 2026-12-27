//! T-49：録音を止めた後に、話の中身で区切りの候補を付け直す。人の答えと本文は変えず、設定で前の方式に戻せる。
mod common;

use std::fs;
use std::time::{Duration, Instant};

use common::recording::{mic_audio, quick_timings, FakeMics, Studio, WAIT};
use common::{doc_with_lines, finished, new_doc, section_id, segment_id, NOW};
use minutes_core::domain::section_hint::{SectionHintReason, SectionMethod, TopicTurns};
use minutes_core::domain::session::{SessionDoc, SessionState};
use minutes_core::domain::topics::TURN_METHOD_VERSION;
use minutes_core::domain::view::{SessionView, TextProgress};
use minutes_core::domain::UnknownFields;
use minutes_core::store::settings::SettingsPatch;

const SECOND: usize = 16_000;
/// 話題1つの行の数。1行8秒なので、3分半ほど
const LINES: usize = 25;

fn studio(name: &str) -> Studio {
    Studio::ready(name, FakeMics::with(&["A"]), quick_timings())
}

fn set(studio: &Studio, method: Option<SectionMethod>, pick_highlights: Option<bool>) {
    let patch = SettingsPatch {
        section_method: method,
        pick_highlights,
        ..SettingsPatch::default()
    };
    studio.service.update_settings(patch).unwrap();
}

/// 声の大きさ（＝身代わりの聞き取りが出す文字）を途中で変えて録り、止める。
/// 声の大きさが変わる所の5行前に、長い間を1つ置く
fn record_two_topics(studio: &mut Studio) -> String {
    let id = studio.start().summary.id;
    for line in 0..2 * LINES {
        if line == LINES - 5 {
            studio.mics.hear(mic_audio(0, 6 * SECOND));
        }
        let loudness = if line < LINES { 5_000 } else { 12_000 };
        studio.mics.hear(mic_audio(loudness, 6 * SECOND));
        studio.mics.hear(mic_audio(0, 2 * SECOND));
    }
    studio.mics.wait_until_heard();
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    id
}

fn view(studio: &Studio, id: &str) -> SessionView {
    studio.service.session_view(id).unwrap()
}

fn hints(studio: &Studio, id: &str) -> Vec<(u64, SectionHintReason)> {
    let hints = view(studio, id).section_hints.into_iter();
    hints.map(|hint| (hint.at_ms, hint.reason)).collect()
}

/// 話の中身で付け直した候補が出るまで待つ
fn wait_topics(studio: &Studio, id: &str) -> Vec<(u64, SectionHintReason)> {
    let limit = Instant::now() + WAIT;
    loop {
        let shown = hints(studio, id);
        if shown
            .iter()
            .any(|(_, why)| *why == SectionHintReason::Topic)
        {
            return shown;
        }
        assert!(Instant::now() < limit, "付け直されない（今は {shown:?}）");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_quoted_hint(studio: &Studio, id: &str) {
    let limit = Instant::now() + WAIT;
    while view(studio, id).section_hints[0].quotes.is_empty() {
        assert!(Instant::now() < limit, "代表文が付かない");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn read_count(studio: &Studio) -> usize {
    studio.texts.read.lock().unwrap().len()
}

#[test]
fn candidates_are_placed_again_by_topic_after_stopping() {
    let mut studio = studio("t49-topic");
    studio.fetch_text_model();
    let id = record_two_topics(&mut studio);
    let shown = wait_topics(&studio, &id);
    let before = view(&studio, &id);
    let pause = before.segments[LINES - 5].start_ms;
    // 身代わりのモデルは似ているか違うかの2通りしか答えず、谷の底が平らになる。
    // ぴったりの場所は `domain/topics.rs` の試験で見て、ここでは平らな底の中（60秒と1行）かを見る
    assert_eq!(shown.len(), 1, "{shown:?}");
    let (change, why) = shown[0];
    assert_eq!(why, SectionHintReason::Topic);
    assert!(change.abs_diff(before.segments[LINES].start_ms) <= 68_000);
    assert_ne!(change, pause);
    assert!(before.sections.is_empty(), "認めるまでは区切りではない");
    assert!(!studio.markdown(&id).contains("\n## 本文\n## "));

    // 設定で、前の方式と行き来できる。文は読み直さない
    let reads = read_count(&studio);
    set(&studio, Some(SectionMethod::Pauses), None);
    assert_eq!(hints(&studio, &id), [(pause, SectionHintReason::Quiet)]);
    assert!(
        studio.service.accept_section_hint(&id, change).is_err(),
        "出していない候補は受け取らない"
    );
    set(&studio, Some(SectionMethod::Topic), None);
    assert_eq!(hints(&studio, &id), shown);
    assert_eq!(read_count(&studio), reads);

    // 認めた答えは残り、開き直しても同じ
    studio.service.accept_section_hint(&id, change).unwrap();
    let studio = studio.relaunch();
    let after = view(&studio, &id);
    assert_eq!(after.segments, before.segments);
    assert_eq!(after.sections.len(), 1);
    assert_eq!(after.sections[0].at_ms, change);
    assert!(hints(&studio, &id).iter().all(|(at, _)| *at != change));
    // 消した所は、勧め直さない
    let section = after.sections[0].id.clone();
    studio.service.remove_section(&id, &section).unwrap();
    assert!(hints(&studio, &id).iter().all(|(at, _)| *at != change));
    studio.service.shutdown();
}

#[test]
fn topics_work_without_picking_highlights_and_stay_put_while_editing() {
    let mut studio = studio("t49-alone");
    studio.fetch_text_model();
    set(&studio, None, Some(false));
    let id = record_two_topics(&mut studio);
    let shown = wait_topics(&studio, &id);
    let first = view(&studio, &id);
    assert_eq!(first.text_progress, TextProgress::NotStarted);
    assert!(first.highlights.is_empty(), "頼んでいないものは作らない");
    // 人が文字を直しても、候補は動かない。読むのは、代表文を選び直すための、直した1文だけ
    let reads = read_count(&studio);
    let line = &first.segments[LINES + 3].id;
    studio
        .service
        .edit_segment(&id, line, "まったく別の話。")
        .unwrap();
    studio.wait_saved(&id);
    assert_eq!(hints(&studio, &id), shown);
    assert!(read_count(&studio) <= reads + 1);
    studio.service.shutdown();
}

/// 代表文のために文は読むが（T-50）、話題の変わり目は探さない
#[test]
fn the_former_method_does_not_look_for_topics() {
    let mut studio = studio("t49-pauses");
    studio.fetch_text_model();
    set(&studio, Some(SectionMethod::Pauses), Some(false));
    let id = record_two_topics(&mut studio);
    studio.wait_saved(&id);
    let shown = hints(&studio, &id);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].1, SectionHintReason::Quiet);
    wait_quoted_hint(&studio, &id);
    assert_eq!(hints(&studio, &id), shown);
    assert!(studio.doc(&id).topic_turns().is_none());
    assert!(view(&studio, &id).highlights.is_empty());
    studio.service.shutdown();
}

#[test]
fn a_broken_reader_leaves_the_former_candidates() {
    let mut studio = studio("t49-broken");
    studio.fetch_text_model();
    set(&studio, None, Some(false));
    let models = studio.temp.path().join("app-data").join("models");
    fs::write(models.join("broken-text"), "").unwrap();
    let id = record_two_topics(&mut studio);
    studio.wait_alert("HIGHLIGHTS_UNAVAILABLE");
    let shown = hints(&studio, &id);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].1, SectionHintReason::Quiet);
    assert_eq!(view(&studio, &id).segments.len(), 2 * LINES);
    studio.service.shutdown();
}

fn turns(doc: &SessionDoc, seconds: &[u64]) -> TopicTurns {
    TopicTurns {
        at_samples: seconds.iter().map(|s| s * SECOND as u64).collect(),
        model_sha256: "0".repeat(64),
        method_version: TURN_METHOD_VERSION,
        lines_hash: doc.heard_lines_hash(),
        unknown: UnknownFields::new(),
    }
}

#[test]
fn only_places_that_fit_the_lines_are_taken() {
    let mut doc = finished(doc_with_lines(&["話の文です。"; 60]));
    let before = doc.clone();
    for bad in [vec![205], vec![400, 200], vec![200, 200], vec![200, 9_990]] {
        assert!(
            doc.apply_topic_turns(turns(&before, &bad)).is_err(),
            "{bad:?}"
        );
        assert_eq!(doc, before);
    }
    let mut old = turns(&before, &[200]);
    old.lines_hash = "別の並び".into();
    assert!(doc.apply_topic_turns(old).is_err());
    assert_eq!(doc, before);

    doc.apply_topic_turns(turns(&before, &[200, 400])).unwrap();
    assert!(doc.has_fresh_topic_turns());
    assert_eq!(doc.rev(), before.rev() + 1);
    assert_eq!(doc.segments(), before.segments());
    let rev = doc.rev();
    doc.apply_topic_turns(turns(&before, &[200, 400])).unwrap();
    assert_eq!(doc.rev(), rev, "同じ答えなら何も変えない");

    // 断った所は、付け直しても出ない。人の区切りの近くにも出ない
    doc.decline_section_hint(200_000, SectionMethod::Topic)
        .unwrap();
    doc.apply_topic_turns(turns(&before, &[200, 350, 500]))
        .unwrap();
    doc.add_section(section_id(1), 400_000, "人の区切り")
        .unwrap();
    let topic = SectionMethod::Topic;
    for hidden in [200_000, 350_000, 500_000] {
        assert!(doc
            .accept_section_hint(section_id(2), hidden, topic)
            .is_err());
    }
    // 人が文字を直しても、消しても、古くはならない
    doc.apply_human_edit(&segment_id(5), "", NOW.into())
        .unwrap();
    assert!(doc.has_fresh_topic_turns());
}

/// 前の版の記録はそのまま読め、見つけていなければ何も書き足さない
#[test]
fn records_without_topics_keep_their_shape() {
    let json = serde_json::to_value(new_doc("前の版")).unwrap();
    assert!(json.get("topicTurns").is_none());
    let mut doc = finished(doc_with_lines(&["話の文です。"; 30]));
    doc.apply_topic_turns(turns(&doc, &[200])).unwrap();
    let json = serde_json::to_value(&doc).unwrap();
    assert_eq!(
        json["topicTurns"]["atSamples"],
        serde_json::json!([3_200_000])
    );
    let again: SessionDoc = serde_json::from_value(json).unwrap();
    assert_eq!(again, doc);
}
