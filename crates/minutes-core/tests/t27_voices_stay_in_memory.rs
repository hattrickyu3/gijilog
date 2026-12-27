//! T-27〜T-29：声の特徴が、メモリの外へ出ず、その録音の処理が終わると残らないこと（P7）。
//!
//! 身代わりの声の係に、目印の数字を声の特徴として持たせ、出てくる物の全部から探す。

mod common;

use std::fs;
use std::sync::atomic::Ordering;

use common::recording::{
    assert_no_voice_mark, assert_no_voice_mark_in_files, mic_audio, quick_timings, request,
    speaker_of, FakeMics, Studio,
};
use minutes_core::domain::session::SessionState;
use minutes_core::domain::view::{SessionView, SpeakerProgress};

const SECOND: usize = 16_000;
const FIRST: i16 = 3_000;
const SECOND_PERSON: i16 = 5_000;

fn studio(name: &str) -> Studio {
    let studio = Studio::ready(name, FakeMics::with(&["A"]), quick_timings());
    studio.fetch_speaker_model();
    studio
}

/// 周りの静かさが分からないと「確か」にならないので、少し静かにしてから話し始める
fn speak(studio: &Studio, people: &[i16]) {
    studio.mics.hear(mic_audio(0, SECOND));
    for loudness in people {
        studio.mics.hear(mic_audio(*loudness, 6 * SECOND));
        studio.mics.hear(mic_audio(0, 2 * SECOND));
    }
    studio.mics.wait_until_heard();
}

/// 録って、話者の整理が済むまで待つ
fn record(studio: &mut Studio, people: &[i16]) -> SessionView {
    let start = studio.service.start_recording(&request("試験", None));
    let id = start.unwrap().summary.id;
    speak(studio, people);
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    studio.wait_speakers(&id, SpeakerProgress::Settled)
}

fn labels(view: &SessionView) -> Vec<&str> {
    let lines = view.segments.iter();
    lines.map(|line| speaker_of(line).unwrap_or("-")).collect()
}

/// 1人目と2人目が、5行ずつ交互に話す
fn two_people() -> Vec<i16> {
    [FIRST, SECOND_PERSON].repeat(5)
}

fn check_everything(studio: &mut Studio, id: &str) {
    assert!(assert_no_voice_mark_in_files(studio.temp.path()) > 5);
    let view = studio.service.session_view(id).unwrap();
    assert_no_voice_mark("画面への返り値", &serde_json::to_vec(&view).unwrap());
    studio.seen.extend(studio.events.try_iter());
    assert_no_voice_mark("知らせ", &serde_json::to_vec(&studio.seen).unwrap());
}

#[test]
fn t27_t28_the_voice_features_never_leave_the_memory() {
    let mut studio = studio("t27");
    let id = studio.start().summary.id;
    speak(&studio, &two_people());
    // 録音中。声の特徴がメモリにある間に調べる
    let has_number = |studio: &Studio| {
        let view = studio.service.session_view(&id).unwrap();
        view.segments.iter().any(|line| line.speaker.is_some())
    };
    while !has_number(&studio) {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(studio.voices.load(Ordering::SeqCst) > 0);
    check_everything(&mut studio, &id);

    let line = studio.service.session_view(&id).unwrap().segments[0]
        .id
        .clone();
    studio.service.name_speaker(&id, &line, "田中先生").unwrap();
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    let view = studio.wait_speakers(&id, SpeakerProgress::Settled);
    assert_eq!(labels(&view), ["田中先生", "話者2"].repeat(5));
    studio.wait_saved(&id);
    check_everything(&mut studio, &id);
    studio.service.shutdown();
    assert_no_voice_mark_in_files(studio.temp.path());
}

#[test]
fn t29_nothing_is_left_after_the_cleanup() {
    let mut studio = studio("t29-left");
    record(&mut studio, &two_people());
    assert_eq!(
        studio.voices.load(Ordering::SeqCst),
        0,
        "「済んだ」と知らせる時には、もう捨ててある"
    );
}

/// 整理の途中で議事録を閉じても残らない
#[test]
fn t29_nothing_is_left_after_closing_halfway() {
    let studio = studio("t29-close");
    let id = studio.start().summary.id;
    speak(&studio, &two_people());
    while studio.voices.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    studio.service.shutdown();
    studio.wait_no_voices();
    assert!(studio.doc(&id).has_unsettled_speakers(), "続きは次の起動で");
}

/// 2回目の録音の結果は、1回目があっても無くても同じ
#[test]
fn t29_the_next_recording_knows_nothing_of_the_last() {
    let mut together = studio("t29-two");
    let first = record(&mut together, &two_people());
    assert_eq!(labels(&first), ["話者1", "話者2"].repeat(5));
    let people = [SECOND_PERSON; 5];
    let second = record(&mut together, &people);
    let mut alone = studio("t29-one");
    let only = record(&mut alone, &people);
    assert_eq!(labels(&second), ["話者1"; 5], "番号は、また1から始まる");
    assert_eq!(labels(&second), labels(&only));
    let markdown = |studio: &Studio, view: &SessionView| {
        studio.wait_saved(&view.summary.id);
        let folder = studio.service.saved_folder(&view.summary.id).unwrap();
        fs::read_to_string(folder.join("議事録.md")).unwrap()
    };
    assert_eq!(markdown(&together, &second), markdown(&alone, &only));
}
