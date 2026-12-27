//! 辞書の言葉を聞き取りに使う時の決まり（設計書 Phase 2 の 6章、T-23）：
//! 初めは使わないこと、変わった行だけにもとの聞き取りが残ること、人の欄に触れないこと。

mod common;

use std::fs;
use std::time::Instant;

use common::recording::{
    mic_audio, quick_timings, request, speaker_of, FakeMics, Studio, BROKEN_LIST, CRASHING_LIST,
    WAIT,
};
use common::{doc_with_lines, finished, machine, segment_id, word, Random, NOW};
use minutes_core::actor::{RELISTEN_FAILED_CODE, VOCABULARY_UNAVAILABLE_CODE};
use minutes_core::domain::segment::RecognitionOutcome;
use minutes_core::domain::session::{SessionDoc, SessionState};
use minutes_core::domain::view::{ErrorCode, SegmentStatus, SessionView};
use minutes_core::service::{DictionaryEntryInput, DictionaryEntryView, ListeningUse};
use minutes_core::store::settings::SettingsPatch;

const SECOND: usize = 16_000;

fn studio(name: &str) -> Studio {
    Studio::ready(name, FakeMics::with(&["A"]), quick_timings())
}

fn use_dictionary_in_recognition(studio: &Studio, on: bool) {
    let patch = SettingsPatch {
        dictionary_in_recognition: Some(on),
        ..SettingsPatch::default()
    };
    let settings = studio.service.update_settings(patch).unwrap();
    assert_eq!(settings.dictionary_in_recognition, on);
}

/// 置き換えでは決して当たらない言葉。`surface` が出たら、聞き取りで現れたということ
fn input(surface: &str) -> DictionaryEntryInput {
    DictionaryEntryInput {
        id: None,
        surface: surface.into(),
        readings: Vec::new(),
        variants: vec![format!("当たらない例{surface}")],
        course_name: None,
        enabled: true,
        for_listening: true,
    }
}

fn register(studio: &Studio, surface: &str) -> DictionaryEntryView {
    let saved = studio.service.save_dictionary_entry(&input(surface));
    saved.unwrap()
}

fn speak(studio: &Studio, loudness: &[i16]) {
    for loudness in loudness {
        studio.mics.hear(mic_audio(*loudness, 6 * SECOND));
        studio.mics.hear(mic_audio(0, 2 * SECOND));
    }
    studio.mics.wait_until_heard();
}

fn record(studio: &mut Studio, loudness: &[i16]) -> String {
    let started = studio.service.start_recording(&request("聞き取り", None));
    let id = started.unwrap().summary.id;
    speak(studio, loudness);
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    id
}

fn view(studio: &Studio, id: &str) -> SessionView {
    studio.service.session_view(id).unwrap()
}
fn texts(view: &SessionView) -> Vec<&str> {
    let texts = view.segments.iter();
    texts.map(|s| s.text.as_deref().unwrap_or("")).collect()
}

/// 全部の行が `wanted` になり、聞き取りが残っていない状態まで待つ
fn wait_texts(studio: &Studio, id: &str, wanted: &[&str]) -> SessionView {
    let limit = Instant::now() + WAIT;
    loop {
        let now = view(studio, id);
        let is_settled = now
            .segments
            .iter()
            .all(|s| !matches!(s.status, SegmentStatus::Queued | SegmentStatus::Running));
        if is_settled && texts(&now) == wanted {
            return now;
        }
        assert!(Instant::now() < limit, "{:?} != {wanted:?}", texts(&now));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn registered_words_appear_in_the_recognition_itself_only_when_turned_on() {
    let mut studio = studio("voc-on");
    register(&studio, "音量5000番");
    let off = record(&mut studio, &[5_000]);
    assert_eq!(texts(&view(&studio, &off)), ["音量5000"], "初めは使わない");
    assert_eq!(view(&studio, &off).segments[0].plain_text, None);

    use_dictionary_in_recognition(&studio, true);
    let on = record(&mut studio, &[5_000, 6_000]);
    let now = view(&studio, &on);
    assert_eq!(texts(&now), ["音量5000番", "音量6000"]);
    let changed = &now.segments[0];
    assert_eq!(changed.machine_text.as_deref(), Some("音量5000番"));
    assert_eq!(changed.plain_text.as_deref(), Some("音量5000"));
    assert!(!changed.locked);
    assert_eq!(now.segments[1].plain_text, None, "変わらない行には残さない");

    // 記録には単語帳の印だけが残り、使わなかった行の形は Phase 1 と同じ
    let doc = studio.doc(&on);
    let stamp = doc.segments()[1].machine().unwrap().vocabulary.clone();
    assert_eq!(stamp.unwrap().word_count, 1);
    let old = studio.sessions_folder().join(&off).join("session.json");
    let old = fs::read_to_string(old).unwrap();
    for name in ["plainText", "vocabulary", "forListening"] {
        assert!(!old.contains(name), "{name}");
    }

    // 「もとの文字にする」は、ふつうの編集。人の欄に書くだけ
    let plain = changed.plain_text.clone().unwrap();
    let reply = studio.service.edit_segment(&on, &changed.id, &plain);
    let line = reply.unwrap().segment;
    assert_eq!(
        (line.text.as_deref(), line.locked),
        (Some("音量5000"), true)
    );
    assert_eq!(line.machine_text.as_deref(), Some("音量5000番"));
    studio.service.shutdown();
}

#[test]
fn a_running_recording_uses_new_words_from_the_next_line() {
    let mut studio = studio("voc-live");
    let id = studio.start().summary.id;
    speak(&studio, &[5_000]);
    wait_texts(&studio, &id, &["音量5000"]);
    use_dictionary_in_recognition(&studio, true);
    let saved = register(&studio, "音量5000番");
    speak(&studio, &[5_000]);
    wait_texts(&studio, &id, &["音量5000", "音量5000番"]);
    // 「聞き取りにも使う」を外せば、置き換えだけの言葉に戻る
    let replace_only = DictionaryEntryInput {
        id: Some(saved.id),
        for_listening: false,
        ..input("音量5000番")
    };
    let kept = studio.service.save_dictionary_entry(&replace_only).unwrap();
    assert!(!kept.for_listening);
    speak(&studio, &[5_000]);
    wait_texts(&studio, &id, &["音量5000", "音量5000番", "音量5000"]);
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    studio.service.shutdown();
}

#[test]
fn t23_listening_again_changes_only_lines_without_human_text() {
    let mut studio = studio("voc-again");
    let id = record(&mut studio, &[5_000, 5_000, 5_000, 6_000]);
    let lines = view(&studio, &id).segments;
    let service = &studio.service;
    service.edit_segment(&id, &lines[0].id, "人の文字").unwrap();
    service.edit_segment(&id, &lines[2].id, "").unwrap();
    service.set_speaker(&id, &lines[1].id, "田中先生").unwrap();
    let human_before: Vec<_> = {
        let doc = studio.doc(&id);
        let humans = doc.segments().iter();
        humans.map(|s| s.human().cloned()).collect()
    };
    register(&studio, "音量5000番");
    use_dictionary_in_recognition(&studio, true);
    assert_eq!(
        texts(&view(&studio, &id))[1],
        "音量5000",
        "頼まれるまで変えない"
    );

    let reply = studio.service.relisten(&id).unwrap();
    assert_eq!(reply.line_count, 2);
    let now = wait_texts(&studio, &id, &["人の文字", "音量5000番", "", "音量6000"]);
    assert!(now.segments[0].locked && now.segments[2].locked);
    assert_eq!(speaker_of(&now.segments[1]), Some("田中先生"));
    studio.wait_saved(&id);
    let doc = studio.doc(&id);
    let humans: Vec<_> = doc.segments().iter().map(|s| s.human().cloned()).collect();
    assert_eq!(humans, human_before);
    let folder = studio.service.saved_folder(&id).unwrap();
    let markdown = fs::read_to_string(folder.join("議事録.md")).unwrap();
    assert!(markdown.contains("人の文字") && markdown.contains("音量5000番"));

    // 使わない設定に戻してやり直せば、ふつうの聞き取りに戻る
    use_dictionary_in_recognition(&studio, false);
    studio.service.relisten(&id).unwrap();
    let now = wait_texts(&studio, &id, &["人の文字", "音量5000", "", "音量6000"]);
    assert_eq!(now.segments[1].plain_text, None);
    studio.service.shutdown();
}

#[test]
fn a_failed_second_listening_keeps_the_old_text_and_says_so_once() {
    let mut studio = studio("voc-fail");
    let id = record(&mut studio, &[5_000, 6_000]);
    register(&studio, CRASHING_LIST);
    use_dictionary_in_recognition(&studio, true);
    studio.service.relisten(&id).unwrap();
    studio.wait_alert(RELISTEN_FAILED_CODE);
    let now = wait_texts(&studio, &id, &["音量5000", "音量6000"]);
    assert!(now.segments.iter().all(|s| s.status == SegmentStatus::Done));
    studio.service.shutdown();
    assert_eq!(studio.alert_count(RELISTEN_FAILED_CODE), 1);
}

#[test]
fn an_unusable_word_list_never_stops_the_recording_and_is_told_once() {
    let mut studio = studio("voc-broken");
    register(&studio, BROKEN_LIST);
    use_dictionary_in_recognition(&studio, true);
    let id = record(&mut studio, &[5_000, 6_000, 7_000]);
    let now = view(&studio, &id);
    assert_eq!(texts(&now), ["音量5000", "音量6000", "音量7000"]);
    assert_eq!(studio.alert_count(VOCABULARY_UNAVAILABLE_CODE), 1);
    studio.service.shutdown();
}

#[test]
fn listening_again_is_refused_without_changing_anything() {
    let mut studio = studio("voc-refuse");
    let running = studio.start().summary.id;
    let refused = studio.service.relisten(&running).unwrap_err();
    assert_eq!(refused.code, ErrorCode::InvalidState, "録音中");
    speak(&studio, &[5_000]);
    studio.service.stop_recording(&running).unwrap();
    studio.wait_state(SessionState::Ready);
    studio.wait_saved(&running);

    // 音声が無ければ、待ちに戻さない
    let audio = studio.service.playable_audio(&running).unwrap().unwrap();
    let hidden = audio.with_extension("hidden");
    fs::rename(&audio, &hidden).unwrap();
    let before = view(&studio, &running);
    let refused = studio.service.relisten(&running).unwrap_err();
    assert_eq!(refused.code, ErrorCode::NotFound);
    assert_eq!(view(&studio, &running), before);
    fs::rename(&hidden, &audio).unwrap();

    // 人が直した行しか無ければ、やり直すものが無い
    let line = &before.segments[0].id;
    studio.service.edit_segment(&running, line, "人").unwrap();
    let refused = studio.service.relisten(&running).unwrap_err();
    assert_eq!(refused.code, ErrorCode::InvalidState);
    studio.service.shutdown();
}

#[test]
fn the_dictionary_tells_which_words_cannot_be_heard() {
    let studio = studio("voc-short");
    assert_eq!(register(&studio, "閾値").listening, ListeningUse::TooShort);
    assert_eq!(
        register(&studio, "閾値の話").listening,
        ListeningUse::Usable
    );
    let with_reading = DictionaryEntryInput {
        readings: vec!["いきち".into()],
        ..input("域値")
    };
    let saved = studio.service.save_dictionary_entry(&with_reading).unwrap();
    assert_eq!(saved.listening, ListeningUse::Usable, "読みで聞き取れる");
    studio.service.shutdown();
}

/// 聞き直し・認識・編集がどんな順番で来ても、人の文字は変わらず、一度出た文字は消えない
#[test]
fn t23_any_order_keeps_human_text_and_never_loses_a_line() {
    let start = || finished(doc_with_lines(&["一", "二", "三", "四"]));
    let mut restarted = 0;
    for seed in 0..300 {
        let mut random = Random::new(seed);
        let mut doc = start();
        let mut human: [Option<String>; 4] = Default::default();
        for step in 0..40 {
            let line = random.between(0, 3) as usize;
            let id = segment_id(line as u64 + 1);
            let rev = doc.rev();
            match random.between(0, 5) {
                0 => {
                    let text = format!("人{step}");
                    doc.apply_human_edit(&id, &text, NOW.into()).unwrap();
                    human[line] = Some(text);
                }
                1 => {
                    doc.revert_to_machine(&id).unwrap();
                    human[line] = None;
                }
                2 => {
                    let words = [word(step, &format!("語{step}"), &["例"])];
                    let before = doc.clone();
                    match doc.relisten(&words, NOW.into()) {
                        Ok(count) => {
                            assert_eq!(count, human.iter().filter(|h| h.is_none()).count());
                            assert_eq!(doc.rev(), rev + 1);
                            restarted += 1;
                        }
                        Err(_) => assert_eq!(doc, before),
                    }
                }
                _ => {
                    if let Some(job) = doc.start_next_recognition() {
                        let outcome = match random.between(0, 2) {
                            0 => RecognitionOutcome::NoSpeech,
                            1 => RecognitionOutcome::Failed {
                                code: "試験".into(),
                                attempts: 2,
                            },
                            _ => RecognitionOutcome::Text(machine(&format!("新{step}"))),
                        };
                        doc.apply_recognition(&job.segment_id, outcome).unwrap();
                    }
                }
            }
            check(&doc, &human, seed);
        }
    }
    assert!(restarted > 300, "やり直しが少なすぎる：{restarted}");
}

fn check(doc: &SessionDoc, human: &[Option<String>; 4], seed: u64) {
    doc.check_invariants().unwrap();
    for (segment, want) in doc.segments().iter().zip(human) {
        let now = segment.human().map(|h| h.text().to_owned());
        assert_eq!(now, *want, "seed {seed}");
        assert!(segment.machine().is_some(), "文字が消えた：seed {seed}");
    }
}
