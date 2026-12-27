//! T-36：重要な発言の計算が止まっても、録音と本体は動き続ける。
//! T-45：録音中は、重要な発言の計算をしない。
mod common;

use std::fs;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use common::recording::{mic_audio, quick_timings, FakeMics, Studio, WAIT};
use minutes_core::domain::section_hint::SectionMethod;
use minutes_core::domain::view::TextProgress;
use minutes_core::store::settings::SettingsPatch;

const TALK: [&str; 8] = [
    "一つ目の、十分に長い話の文です。",
    "二つ目の、十分に長い話の文です。",
    "三つ目の、十分に長い話の文です。",
    "四つ目の、十分に長い話の文です。",
    "五つ目の、十分に長い話の文です。",
    "六つ目の、十分に長い話の文です。",
    "七つ目の、十分に長い話の文です。",
    "八つ目の、十分に長い話の文です。",
];

fn studio(name: &str) -> Studio {
    Studio::ready(name, FakeMics::with(&["A"]), quick_timings())
}

fn read_count(studio: &Studio) -> usize {
    studio.texts.read.lock().unwrap().len()
}

fn wait_until(what: &str, mut is_true: impl FnMut() -> bool) {
    let limit = Instant::now() + WAIT;
    while !is_true() {
        assert!(Instant::now() < limit, "{what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn speak(studio: &Studio) {
    studio.mics.hear(mic_audio(5_000, 3 * 16_000));
    studio.mics.hear(mic_audio(0, 2 * 16_000));
    studio.mics.wait_until_heard();
}

#[test]
fn t45_picking_waits_while_recording() {
    let mut studio = studio("t45");
    let old = studio.record_talk(&TALK);
    studio.wait_saved(&old);
    studio.fetch_text_model();
    // 録音が始まるまでは1文を長くする。PC が混んでいても、始まる前に計算が終わらないように
    studio.texts.slow_ms.store(700, Ordering::SeqCst);
    studio.service.pick_highlights(&old).unwrap();
    wait_until("計算が始まらない", || read_count(&studio) >= 2);

    let now = studio.start().summary.id;
    studio.texts.slow_ms.store(60, Ordering::SeqCst);
    let at_start = read_count(&studio);
    speak(&studio);
    // 途中の1文が終わり、もし止まっていなければ、残りも読み終える長さ
    std::thread::sleep(Duration::from_millis(1_100));
    assert!(
        read_count(&studio) <= at_start + 1,
        "録音中に、今の文より先へ進んだ"
    );
    assert_eq!(
        studio.texts.alive.load(Ordering::SeqCst),
        0,
        "モデルを手放す"
    );
    let view = studio.service.session_view(&old).unwrap();
    assert_eq!(view.text_progress, TextProgress::Working);
    let live = studio.service.session_view(&now).unwrap();
    assert_eq!(live.text_progress, TextProgress::NotStarted);

    studio.service.stop_recording(&now).unwrap();
    let view = studio.wait_text(&old, TextProgress::Done);
    assert!(!view.highlights.is_empty());
    let read = studio.texts.read.lock().unwrap().clone();
    let talk: Vec<&String> = read.iter().filter(|t| TALK.contains(&t.as_str())).collect();
    assert_eq!(talk.len(), TALK.len(), "同じ文を2回読まない");
    studio.wait_text(&now, TextProgress::Done);
    wait_until("モデルがメモリに残っている", || {
        studio.texts.alive.load(Ordering::SeqCst) == 0
    });
}

#[test]
fn t36_a_broken_reader_does_not_stop_anything() {
    let mut studio = studio("t36-broken");
    studio.fetch_text_model();
    let models = studio.temp.path().join("app-data").join("models");
    fs::write(models.join("broken-text"), "").unwrap();
    let id = studio.record_talk(&TALK);
    studio.wait_alert("HIGHLIGHTS_UNAVAILABLE");
    let view = studio.service.session_view(&id).unwrap();
    assert_eq!(view.text_progress, TextProgress::NotStarted);
    assert_eq!(view.segments.len(), TALK.len());
    assert!(studio.markdown(&id).contains(TALK[0]));
    // 直れば、頼み直せる
    fs::remove_file(models.join("broken-text")).unwrap();
    studio.service.pick_highlights(&id).unwrap();
    studio.wait_text(&id, TextProgress::Done);
}

#[test]
fn the_setting_stops_the_work_and_keeps_what_was_picked() {
    let mut studio = studio("t36-setting");
    studio.fetch_text_model();
    let pick = |on| SettingsPatch {
        pick_highlights: Some(on),
        ..SettingsPatch::default()
    };
    // 話の中身で区切る方式も同じ係が文を読むので、ここでは重要な発言だけを頼む形にする（T-49 が両方を見る）
    let pauses = SettingsPatch {
        section_method: Some(SectionMethod::Pauses),
        ..SettingsPatch::default()
    };
    studio.service.update_settings(pauses).unwrap();
    studio.service.update_settings(pick(false)).unwrap();
    let id = studio.record_talk(&TALK);
    studio.wait_saved(&id);
    assert_eq!(read_count(&studio), 0, "オフなら自動では選ばない");
    studio.texts.slow_ms.store(60, Ordering::SeqCst);
    studio.service.pick_highlights(&id).unwrap();
    wait_until("計算が始まらない", || read_count(&studio) >= 1);
    studio.service.update_settings(pick(false)).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(read_count(&studio) < TALK.len(), "帰した後も計算している");
    let view = studio.service.session_view(&id).unwrap();
    assert_eq!(view.text_progress, TextProgress::NotStarted);
    studio.texts.slow_ms.store(0, Ordering::SeqCst);
    studio.service.pick_highlights(&id).unwrap();
    let view = studio.wait_text(&id, TextProgress::Done);
    studio.service.update_settings(pick(false)).unwrap();
    let after = studio.service.session_view(&id).unwrap();
    assert_eq!(after.highlights, view.highlights);
}
