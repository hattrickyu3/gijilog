//! 辞書の決まり（設計書 5.6）：登録した言葉が表示と議事録.md に効くこと、勝手に登録しないこと、
//! 録り終えた議事録を勝手に変えないこと。

mod common;

use std::fs;

use common::recording::{mic_audio, quick_timings, request, FakeMics, Studio};
use minutes_core::correction::suggest::WordChange;
use minutes_core::domain::session::SessionState;
use minutes_core::domain::view::ErrorCode;
use minutes_core::ports::CoreEvent;
use minutes_core::service::{DictionaryEntryInput, LineSpan, DICTIONARY_UNREADABLE_CODE};

const SECOND: usize = 16_000;

fn studio(name: &str) -> Studio {
    Studio::ready(name, FakeMics::with(&["A"]), quick_timings())
}

fn speak(studio: &Studio, loudness: &[i16]) {
    for loudness in loudness {
        studio.mics.hear(mic_audio(*loudness, 6 * SECOND));
        studio.mics.hear(mic_audio(0, 2 * SECOND));
    }
    studio.mics.wait_until_heard();
}

fn record(studio: &mut Studio, title: &str, loudness: &[i16]) -> String {
    let started = studio.service.start_recording(&request(title, None));
    let id = started.unwrap().summary.id;
    speak(studio, loudness);
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    id
}

fn texts(studio: &Studio, id: &str) -> Vec<String> {
    let view = studio.service.session_view(id).unwrap();
    let texts = view.segments.into_iter().map(|s| s.text);
    texts.map(Option::unwrap_or_default).collect()
}

/// 録音の途中で、`count` 行が文字になるまで待つ
fn wait_texts(studio: &Studio, id: &str, wanted: &[&str]) {
    let limit = std::time::Instant::now() + common::recording::WAIT;
    while texts(studio, id) != wanted {
        let now = texts(studio, id);
        assert!(std::time::Instant::now() < limit, "{now:?} != {wanted:?}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn markdown(studio: &Studio, id: &str) -> String {
    let folder = studio.service.saved_folder(id).unwrap();
    fs::read_to_string(folder.join("議事録.md")).unwrap()
}

fn input(surface: &str, variants: &[&str], course: Option<&str>) -> DictionaryEntryInput {
    DictionaryEntryInput {
        id: None,
        surface: surface.into(),
        readings: Vec::new(),
        variants: variants.iter().map(|v| (*v).to_owned()).collect(),
        course_name: course.map(str::to_owned),
        enabled: true,
        for_listening: true,
    }
}

fn change(from: &str, to: &str) -> WordChange {
    WordChange {
        from: from.into(),
        to: to.into(),
    }
}

#[test]
fn a_registered_word_is_right_on_screen_in_the_file_and_after_a_restart() {
    let mut studio = studio("dic-shown");
    let word = input("品質管理", &["音量5000"], None);
    let saved = studio.service.save_dictionary_entry(&word).unwrap();
    let id = record(&mut studio, "辞書", &[5_000, 6_000]);
    assert_eq!(texts(&studio, &id), ["品質管理", "音量6000"]);
    assert!(markdown(&studio, &id).contains("品質管理"));
    let machine = studio.service.session_view(&id).unwrap().segments[0]
        .machine_text
        .clone();
    assert_eq!(machine.as_deref(), Some("音量5000"), "原文は残る");

    let studio = studio.relaunch();
    assert_eq!(studio.service.dictionary_entries().unwrap(), [saved]);
    assert_eq!(texts(&studio, &id), ["品質管理", "音量6000"]);
    studio.service.shutdown();
}

#[test]
fn a_running_recording_follows_the_dictionary_and_a_finished_one_waits() {
    let mut studio = studio("dic-follow");
    let old = record(&mut studio, "録り終えた", &[5_000]);
    let running = studio.start().summary.id;
    // 録音の間に、録り終えた方も開いて直しておく（書き手が2つ動いている）
    let renamed = studio.service.rename_session(&old, "直した", None);
    assert_eq!(renamed.unwrap().title, "直した");
    speak(&studio, &[5_000]);
    wait_texts(&studio, &running, &["音量5000"]);

    let word = input("品質管理", &["音量5000"], None);
    let saved = studio.service.save_dictionary_entry(&word).unwrap();
    wait_texts(&studio, &running, &["品質管理"]);
    speak(&studio, &[5_000]);
    wait_texts(&studio, &running, &["品質管理", "品質管理"]);
    // オフにすれば、録音中のものはすぐ元に戻る
    let off = DictionaryEntryInput {
        id: Some(saved.id.clone()),
        enabled: false,
        ..word.clone()
    };
    studio.service.save_dictionary_entry(&off).unwrap();
    wait_texts(&studio, &running, &["音量5000", "音量5000"]);
    let on = DictionaryEntryInput {
        enabled: true,
        ..off
    };
    studio.service.save_dictionary_entry(&on).unwrap();
    wait_texts(&studio, &running, &["品質管理", "品質管理"]);
    studio.service.stop_recording(&running).unwrap();
    studio.wait_state(SessionState::Ready);

    // 録り終えたものは、頼まれるまで変えない
    assert_eq!(texts(&studio, &old), ["音量5000"]);
    assert!(markdown(&studio, &old).contains("音量5000"));
    let reply = studio.service.reapply_dictionary(&old).unwrap();
    assert_eq!(reply.changed_count, 1);
    assert_eq!(texts(&studio, &old), ["品質管理"]);
    studio.wait_saved(&old);
    assert!(markdown(&studio, &old).contains("品質管理"));
    let again = studio.service.reapply_dictionary(&old).unwrap();
    assert_eq!((again.changed_count, again.rev >= reply.rev), (0, true));

    // 消しても同じ。当て直すまでは、そのまま
    studio.service.delete_dictionary_entry(&saved.id).unwrap();
    assert_eq!(texts(&studio, &running), ["品質管理", "品質管理"]);
    let reply = studio.service.reapply_dictionary(&running).unwrap();
    assert_eq!(reply.changed_count, 2);
    assert_eq!(texts(&studio, &running), ["音量5000", "音量5000"]);
    studio.service.shutdown();
}

#[test]
fn a_course_word_works_only_in_that_course_and_wins_there() {
    let mut studio = studio("dic-course");
    let service = &studio.service;
    let everywhere = service
        .save_dictionary_entry(&input("公園", &["音量5000"], None))
        .unwrap();
    // 「試験の授業」は、まだ無い授業。登録すると作られる
    let in_course = service
        .save_dictionary_entry(&input("講演", &["音量5000"], Some("試験の授業")))
        .unwrap();
    assert_eq!(in_course.course_name.as_deref(), Some("試験の授業"));
    let refused = service
        .save_dictionary_entry(&input("後援", &["音量5000"], None))
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::InvalidInput);
    assert_eq!(
        service.dictionary_entries().unwrap(),
        [everywhere, in_course]
    );

    let id = record(&mut studio, "授業", &[5_000]);
    assert_eq!(texts(&studio, &id), ["講演"]);
    // 授業を外しても、録り終えたものは当て直すまで変わらない
    studio.service.rename_session(&id, "授業", None).unwrap();
    assert_eq!(texts(&studio, &id), ["講演"]);
    studio.service.reapply_dictionary(&id).unwrap();
    assert_eq!(texts(&studio, &id), ["公園"]);

    // 録音中に授業を替えたら、すぐ替わる
    let running = studio.start().summary.id;
    speak(&studio, &[5_000]);
    wait_texts(&studio, &running, &["講演"]);
    studio
        .service
        .rename_session(&running, "試験", Some("別の授業"))
        .unwrap();
    wait_texts(&studio, &running, &["公園"]);
    studio.service.shutdown();
}

#[test]
fn only_accepted_candidates_enter_the_dictionary_and_declined_ones_never_return() {
    let mut studio = studio("dic-learn");
    let id = record(&mut studio, "候補", &[5_000, 5_000, 6_000, 5_000]);
    let lines = studio.service.session_view(&id).unwrap().segments;
    let edit = |studio: &Studio, line: usize, text: &str| {
        let service = &studio.service;
        service.edit_segment(&id, &lines[line].id, text).unwrap();
    };
    edit(&studio, 0, "品質管理5000");
    edit(&studio, 1, "品質管理5000");
    edit(&studio, 2, "数量6000");
    let offered = |studio: &Studio| -> Vec<(String, String, usize)> {
        let found = studio.service.dictionary_candidates(&id).unwrap();
        found.into_iter().map(|c| (c.from, c.to, c.lines)).collect()
    };
    let good = ("音量".to_owned(), "品質管理".to_owned(), 2);
    let bad = ("音量".to_owned(), "数量".to_owned(), 1);
    assert_eq!(offered(&studio), [good, bad.clone()]);
    assert!(studio.service.dictionary_entries().unwrap().is_empty());
    assert_eq!(texts(&studio, &id)[3], "音量5000", "候補は効かない");

    studio
        .service
        .dismiss_candidate(change("音量", "数量"))
        .unwrap();
    let entry = studio
        .service
        .accept_candidate(&change("音量", "品質管理"))
        .unwrap();
    assert_eq!(
        (entry.surface.as_str(), entry.course_name),
        ("品質管理", None)
    );
    assert_eq!(offered(&studio), []);
    let studio = studio.relaunch();
    assert_eq!(offered(&studio), [], "起動し直しても出ない");
    let entries = studio.service.dictionary_entries().unwrap();
    assert_eq!(entries.len(), 1, "断ったものは入っていない");
    assert_eq!(entries[0].variants, ["音量"]);

    // 当て直すと、認めたものだけが効く。人の行はそのまま
    studio.service.reapply_dictionary(&id).unwrap();
    assert_eq!(
        texts(&studio, &id),
        ["品質管理5000", "品質管理5000", "数量6000", "品質管理5000"]
    );
    studio
        .service
        .restore_candidate(&change("音量", "数量"))
        .unwrap();
    let from = offered(&studio);
    assert_eq!(
        from.len(),
        1,
        "「出さない」を取り消すと、また出る：{from:?}"
    );
    studio.service.shutdown();
}

#[test]
fn a_batch_correction_reports_what_really_changed_and_can_be_taken_back() {
    let mut studio = studio("dic-batch");
    let id = record(&mut studio, "一括", &[5_000, 5_000, 5_000, 6_000]);
    let lines = studio.service.session_view(&id).unwrap().segments;
    let service = &studio.service;
    service
        .edit_segment(&id, &lines[0].id, "数量5000と音量")
        .unwrap();
    let suggested = service.suggest_corrections(&id, &lines[0].id).unwrap();
    let suggested: Vec<_> = suggested
        .iter()
        .map(|s| (s.from.as_str(), s.to.as_str(), s.open_hits, s.locked_hits))
        .collect();
    assert_eq!(suggested, [("音量", "数量", 3, 1)]);

    let before = texts(&studio, &id);
    let candidates = service.dictionary_candidates(&id).unwrap();
    assert_eq!(candidates.len(), 1);
    let found = service
        .preview_correction(&id, "音量", "数量", None)
        .unwrap();
    assert_eq!((found.open_places(), found.locked_places()), (3, 1));
    let left_out = [lines[1].id.clone()];
    let done = service
        .apply_correction(&id, "音量", "数量", None, &left_out)
        .unwrap();
    assert_eq!((done.changed_lines, done.changed_places), (2, 2));
    let after = ["数量5000と音量", "音量5000", "数量5000", "数量6000"];
    assert_eq!(texts(&studio, &id), after);
    let still = studio.service.dictionary_candidates(&id).unwrap();
    assert_eq!(
        still, candidates,
        "この議事録で直っても、辞書の候補には残る"
    );
    studio.wait_saved(&id);
    assert!(markdown(&studio, &id).contains("数量6000"));

    let studio = studio.relaunch();
    assert_eq!(texts(&studio, &id), after);
    studio
        .service
        .remove_correction(&id, &done.rule_id)
        .unwrap();
    assert_eq!(texts(&studio, &id), before);
    studio.wait_saved(&id);
    assert!(!markdown(&studio, &id).contains("数量6000"));

    // 範囲は両端を含み、逆に渡しても同じ
    for (first, last) in [(2, 3), (3, 2)] {
        let span = LineSpan {
            first_segment_id: lines[first].id.clone(),
            last_segment_id: lines[last].id.clone(),
        };
        let found = studio
            .service
            .preview_correction(&id, "音量", "数量", Some(&span))
            .unwrap();
        let ids: Vec<_> = found.hits.iter().map(|h| &h.segment_id).collect();
        assert_eq!(ids, [&lines[2].id, &lines[3].id]);
    }
    let nothing = studio
        .service
        .apply_correction(&id, "無い言葉", "x", None, &[])
        .unwrap_err();
    assert_eq!(nothing.code, ErrorCode::InvalidInput);
    studio.service.shutdown();
}

/// 辞書のファイルを読めない時は、消さずに知らせる。録音は止めない
#[test]
fn an_unreadable_dictionary_is_kept_and_does_not_stop_recording() {
    let mut studio = studio("dic-broken");
    let path = studio.temp.path().join("app-data").join("dictionary.json");
    for (bytes, code) in [
        ("{ broken", ErrorCode::StoreWriteFailed),
        (r#"{"schemaVersion":2,"words":[]}"#, ErrorCode::ReadOnly),
    ] {
        fs::write(&path, bytes).unwrap();
        let word = input("品質管理", &["音量5000"], None);
        assert!(studio.service.dictionary_entries().is_err());
        let refused = studio.service.save_dictionary_entry(&word).unwrap_err();
        assert_ne!(refused.code, ErrorCode::Internal, "{code:?}：{refused:?}");
        let id = record(&mut studio, "読めない", &[5_000]);
        assert_eq!(texts(&studio, &id), ["音量5000"]);
        assert_eq!(fs::read_to_string(&path).unwrap(), bytes, "1文字も変えない");
    }
    assert_eq!(studio.alert_count(DICTIONARY_UNREADABLE_CODE), 2);
    let is_alert = |e: &CoreEvent| matches!(e, CoreEvent::Alert { .. });
    assert_eq!(studio.seen.iter().filter(|e| is_alert(e)).count(), 2);
    studio.service.shutdown();
}
