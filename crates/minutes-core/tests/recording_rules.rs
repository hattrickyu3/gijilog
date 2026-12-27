//! 録音の決まり（設計書 6.2・6.5・6.6）と、開始前の検査。

mod common;

use std::fs::{self, OpenOptions};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::recording::{
    event_channel, mic_audio, quick_timings, request, FakeMics, Loudness, Studio,
};
use common::{new_doc, CountingIds, FixedClock, TempFolder};
use minutes_core::actor::{ActorPorts, ActorSettings, SessionActor};
use minutes_core::domain::session::SessionState;
use minutes_core::domain::view::ErrorCode;
use minutes_core::engine::catalog::ModelVariant;
use minutes_core::ports::CoreEvent;
use minutes_core::recording::intake::Intake;
use minutes_core::recording::mic::MicPiece;
use minutes_core::recording::recorder::RecorderTimings;
use minutes_core::speech::segmenter::SegmenterConfig;
use minutes_core::store::audio::AudioReader;
use minutes_core::store::recovery::{recover_session, RecoveryTools};
use minutes_core::store::settings::{Settings, SettingsPatch};

const SECOND: usize = 16_000;

/// 音声のファイルを本当に書けなくする。戻り値を捨てると、また書けるようになる。
/// 読むことは止めない（止めると、その間に始まった聞き取りまで失敗する）
fn block_writing(session_folder: &Path) -> fs::File {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(session_folder.join("audio.pcm"))
        .unwrap();
    file.lock_shared().unwrap();
    file
}

/// 点検 中-2：書き込みが一時失敗した後に続けても、行の位置と音声の位置がずれない
#[test]
fn lines_still_point_at_their_own_sound_after_a_write_failure() {
    let temp = TempFolder::new("intake-blocked");
    let folder = temp.path().join("session");
    fs::create_dir(&folder).unwrap();
    let (sink, _events) = event_channel();
    let session = SessionActor::start(
        new_doc("書けない2秒"),
        ActorSettings {
            session_folder: folder.clone(),
            save_root: Some(temp.path().to_owned()),
            course_name: None,
            app_version: "test".into(),
        },
        ActorPorts {
            clock: Arc::new(FixedClock),
            ids: Arc::new(CountingIds::default()),
            events: sink,
        },
    )
    .unwrap();
    let mut intake = Intake::start(
        &folder,
        Box::new(Loudness),
        SegmenterConfig::default(),
        session.handle().clone(),
    )
    .unwrap();
    intake.push(&vec![5_000; 2 * SECOND]).unwrap();

    let blocked = block_writing(&folder);
    assert!(intake.push(&vec![6_000; 2 * SECOND]).is_err());
    let end = intake.close_span();
    assert!(end.error.is_some());
    assert_eq!(end.recorded, 2 * SECOND as u64, "書けた所までが録音になる");
    drop(blocked);

    intake.push(&vec![7_000; 6 * SECOND]).unwrap();
    intake.push(&vec![0; 2 * SECOND]).unwrap();
    let end = intake.close_span();
    assert!(end.error.is_none());
    assert_eq!(end.recorded, 10 * SECOND as u64);

    let lines = session.handle().view().unwrap().segments;
    let mut audio = AudioReader::open_pcm(&folder.join("audio.pcm")).unwrap();
    assert_eq!(audio.total_samples(), 10 * SECOND as u64);
    let sounds: Vec<(u64, u64, i16)> = lines
        .iter()
        .map(|line| {
            let range =
                minutes_core::domain::time::SampleRange::new(line.start_ms * 16, line.end_ms * 16)
                    .unwrap();
            let loudest = audio.read_range(range).unwrap().into_iter().max().unwrap();
            (line.start_ms, line.end_ms, loudest)
        })
        .collect();
    assert_eq!(sounds, [(0, 2_000, 5_000), (2_000, 8_300, 7_000)]);
    session.shutdown();
}

#[test]
fn when_audio_cannot_be_written_recording_pauses_and_can_continue() {
    let mics = FakeMics::with(&["A"]);
    let mut studio = Studio::ready("rules-disk", mics.clone(), quick_timings());
    let id = studio.start().summary.id;
    mics.hear(mic_audio(5_000, 2 * SECOND));
    mics.wait_until_heard();
    // 最後の音がファイルに届いてから塞ぐ
    std::thread::sleep(Duration::from_millis(50));
    let blocked = block_writing(&studio.sessions_folder().join(&id));
    mics.hear(mic_audio(6_000, SECOND));
    let summary = studio.wait_state(SessionState::Paused);
    assert_eq!(summary.duration_ms, 2_000);
    studio.wait_alert("AUDIO_WRITE_FAILED");
    assert!(!mics.is_awake());
    drop(blocked);

    studio.service.resume_recording(&id, None).unwrap();
    mics.hear(mic_audio(7_000, 2 * SECOND));
    mics.wait_until_heard();
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    let texts: Vec<_> = studio
        .service
        .session_view(&id)
        .unwrap()
        .segments
        .into_iter()
        .map(|s| s.text.unwrap())
        .collect();
    assert_eq!(texts, ["音量5000", "音量7000"]);
    studio.service.shutdown();
}

#[test]
fn a_dropped_stretch_becomes_silence_and_later_sound_keeps_its_time() {
    let mics = FakeMics::with(&["A"]);
    let mut studio = Studio::ready("rules-gap", mics.clone(), quick_timings());
    let id = studio.start().summary.id;
    mics.hear(mic_audio(5_000, SECOND));
    mics.hear(MicPiece::Dropped(4 * SECOND as u64));
    mics.hear(mic_audio(6_000, SECOND));
    mics.wait_until_heard();
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    let audio = studio.exported_audio(&id);
    assert_eq!(audio.len(), 6 * SECOND);
    assert!(audio[SECOND..5 * SECOND].iter().all(|v| *v == 0));
    assert_eq!(audio[5 * SECOND], 6_000, "後ろの音は元の時刻のまま");
    let doc = studio.doc(&id);
    let gaps: Vec<_> = doc
        .track()
        .gaps()
        .iter()
        .map(|g| (g.start, g.len))
        .collect();
    assert_eq!(gaps, [(16_000, 64_000)]);
    studio.service.shutdown();
}

#[test]
fn a_dead_silent_mic_is_told_once_after_three_seconds() {
    let mics = FakeMics::with(&["A"]);
    let mut studio = Studio::ready("rules-silent", mics.clone(), quick_timings());
    let id = studio.start().summary.id;
    mics.hear(mic_audio(0, 3 * SECOND - 1));
    mics.wait_until_heard();
    std::thread::sleep(Duration::from_millis(30));
    studio.seen.extend(studio.events.try_iter());
    assert_eq!(studio.alert_count("MIC_SILENT"), 0);
    mics.hear(mic_audio(0, 1));
    studio.wait_alert("MIC_SILENT");
    mics.hear(mic_audio(0, 10 * SECOND));
    mics.wait_until_heard();
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    assert_eq!(studio.alert_count("MIC_SILENT"), 1);
    studio.service.shutdown();
}

#[test]
fn levels_are_numbers_only_and_pausing_stops_the_clock() {
    let mics = FakeMics::with(&["A"]);
    let mut studio = Studio::ready("rules-pause", mics.clone(), quick_timings());
    let id = studio.start().summary.id;
    assert!(mics.is_awake() || studio.events.recv().is_ok());
    mics.hear(mic_audio(8_000, 2 * SECOND));
    studio.wait_for(|e| {
        matches!(e, CoreEvent::RecordingLevel { session_id: Some(s), level, in_speech: true, elapsed_ms: 2_000 }
            if *s == id && *level > 0.5 && *level <= 1.0)
    });
    let paused = studio.service.pause_recording(&id).unwrap();
    assert_eq!(
        (paused.state, paused.duration_ms),
        (SessionState::Paused, 2_000)
    );
    let twice = studio.service.pause_recording(&id).unwrap_err();
    assert_eq!(twice.code, ErrorCode::NotRecording);
    studio.service.resume_recording(&id, None).unwrap();
    let error = studio.service.resume_recording(&id, None).unwrap_err();
    assert_eq!(error.code, ErrorCode::AlreadyRecording);
    mics.hear(mic_audio(8_000, SECOND));
    mics.wait_until_heard();
    let stopped = studio.service.stop_recording(&id).unwrap();
    assert_eq!(
        (stopped.state, stopped.duration_ms),
        (SessionState::Finalizing, 3_000)
    );
    studio.service.shutdown();
}

#[test]
fn waking_from_sleep_adds_a_clock_mark_and_recording_goes_on() {
    let mics = FakeMics::with(&["A"]);
    let timings = RecorderTimings {
        slept_after: Duration::from_millis(300),
        stalled_after: Duration::from_millis(250),
        ..quick_timings()
    };
    let mut studio = Studio::ready("rules-sleep", mics.clone(), timings);
    let id = studio.start().summary.id;
    mics.hear(mic_audio(5_000, SECOND));
    mics.wait_until_heard();
    mics.freeze_once(Duration::from_millis(500));
    std::thread::sleep(Duration::from_millis(100));
    mics.hear(mic_audio(5_000, SECOND));
    mics.wait_until_heard();
    std::thread::sleep(Duration::from_millis(50));
    mics.hear(mic_audio(5_000, SECOND));
    studio.wait_for(|e| {
        matches!(
            e,
            CoreEvent::RecordingLevel {
                elapsed_ms: 3_000,
                ..
            }
        )
    });
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    assert!(studio.doc(&id).track().clock_marks().len() >= 2);
    studio.service.shutdown();
}

#[test]
fn nothing_starts_until_every_check_passes() {
    let mics = FakeMics::default();
    let studio = Studio::empty("rules-checks", mics.clone(), quick_timings());
    let refuse = |title: &str, device: Option<&str>| {
        let error = studio
            .service
            .start_recording(&request(title, device))
            .unwrap_err();
        assert!(!studio.sessions_folder().exists(), "議事録を作らない");
        error.code
    };
    assert_eq!(refuse("a", None), ErrorCode::ModelMissing);

    let wrong = studio.temp.path().join("wrong.safetensors");
    fs::write(&wrong, "bbbb").unwrap();
    let variant = Settings::default().model_variant;
    let error = studio.service.import_model(variant, &wrong).unwrap_err();
    assert_eq!(error.code, ErrorCode::ModelInvalid);
    assert_eq!(
        refuse("a", None),
        ErrorCode::ModelMissing,
        "違うものは取り込まない"
    );
    // 置き場に直接、同じ大きさの違うファイルを置いても使わない
    let placed = studio.temp.path().join("app-data").join("models");
    fs::create_dir_all(&placed).unwrap();
    fs::write(placed.join("fake.safetensors"), "bbbb").unwrap();
    assert_eq!(refuse("a", None), ErrorCode::ModelInvalid);
    studio.import_model();

    assert_eq!(refuse("a", None), ErrorCode::SaveRootUnset);
    let synced = studio.temp.path().join("マイドライブ");
    fs::create_dir(&synced).unwrap();
    let check = studio.service.use_save_root(&synced).unwrap();
    assert_eq!(check.sync_service.as_deref(), Some("Google ドライブ"));
    assert!(!check.accepted);
    assert_eq!(
        refuse("a", None),
        ErrorCode::SaveRootUnset,
        "断った場所は残らない"
    );
    studio.service.use_save_root(&studio.saved_root()).unwrap();
    fs::remove_dir(studio.saved_root()).unwrap();
    assert_eq!(refuse("a", None), ErrorCode::SaveRootUnwritable);
    fs::create_dir(studio.saved_root()).unwrap();

    assert_eq!(refuse("a", None), ErrorCode::MicNotFound);
    mics.plug("A");
    assert_eq!(
        refuse("a", Some("B")),
        ErrorCode::MicNotFound,
        "A で代用しない"
    );
    assert!(mics.opened().is_empty());
    assert_eq!(refuse(&"題".repeat(101), None), ErrorCode::InvalidInput);

    let view = studio.start();
    assert_eq!(view.summary.course_name.as_deref(), Some("試験の授業"));
    let second = studio
        .service
        .start_recording(&request("b", None))
        .unwrap_err();
    assert_eq!(second.code, ErrorCode::AlreadyRecording);
    assert!(studio.service.start_mic_test(None).is_err());
    assert!(studio.service.is_busy());
    assert_eq!(
        studio.service.bootstrap().active_session_id.as_deref(),
        Some(view.summary.id.as_str())
    );
    studio.service.shutdown();
}

#[test]
fn closing_the_app_while_recording_keeps_everything_recoverable() {
    let mics = FakeMics::with(&["A"]);
    let studio = Studio::ready("rules-close", mics.clone(), quick_timings());
    let id = studio.start().summary.id;
    mics.hear(mic_audio(5_000, 3 * SECOND));
    mics.wait_until_heard();
    studio.service.shutdown();
    let folder = studio.sessions_folder().join(&id);
    let mut audio = AudioReader::open_pcm(&folder.join("audio.pcm")).unwrap();
    assert_eq!(audio.total_samples(), 3 * SECOND as u64);
    let doc = recover_session(
        &folder,
        &mut RecoveryTools {
            detector: &mut Loudness,
            segmenter: SegmenterConfig::default(),
            ids: &CountingIds::starting_at(5_000),
            clock: &FixedClock,
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(doc.segments().len(), 1);
    assert!(audio.read_range(doc.segments()[0].range()).is_ok());
}

#[test]
fn the_mic_test_reports_levels_and_writes_nothing() {
    let mics = FakeMics::with(&["A"]);
    let mut studio = Studio::ready("rules-mic-test", mics.clone(), quick_timings());
    studio.service.start_mic_test(None).unwrap();
    mics.hear(mic_audio(8_000, SECOND));
    studio.wait_for(
        |e| matches!(e, CoreEvent::RecordingLevel { session_id: None, level, .. } if *level > 0.5),
    );
    mics.unplug("A");
    studio.wait_alert("MIC_NOT_FOUND");
    studio.service.stop_mic_test();
    assert!(!studio.sessions_folder().exists());
}

#[test]
fn settings_and_the_default_save_root_are_remembered() {
    let mics = FakeMics::with(&["A"]);
    let studio = Studio::empty("rules-settings", mics.clone(), quick_timings());
    let check = studio.service.use_default_save_root().unwrap();
    assert!(check.accepted && check.path.ends_with("議事録"));
    let patch: SettingsPatch = serde_json::from_str(r#"{"micDeviceId":"A"}"#).unwrap();
    studio.service.update_settings(patch).unwrap();
    let saved = fs::read_to_string(studio.temp.path().join("app-data").join("settings.json"));
    let saved: Settings = serde_json::from_str(&saved.unwrap()).unwrap();
    assert_eq!(saved, studio.service.bootstrap().settings);
    assert_eq!(saved.save_root, Some(check.path));
    assert_eq!(saved.mic_device_id.as_deref(), Some("A"));
}

#[test]
fn the_model_can_be_changed_only_while_not_recording() {
    let mics = FakeMics::with(&["A"]);
    let studio = Studio::ready("rules-model", mics.clone(), quick_timings());
    let id = studio.start().summary.id;
    let error = studio
        .service
        .select_model(ModelVariant::Ternary)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidState);
    studio.service.stop_recording(&id).unwrap();

    let models = studio.service.select_model(ModelVariant::Ternary).unwrap();
    assert!(models[0].selected);
    let error = studio.service.select_model(ModelVariant::Q4).unwrap_err();
    assert_eq!(
        error.code,
        ErrorCode::ModelMissing,
        "一覧に無いモデルは選べない"
    );
}
