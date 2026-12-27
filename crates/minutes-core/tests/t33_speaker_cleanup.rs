//! T-33：停止後の話者の整理。落ちても続きが進み、`rev` 1つに知らせ1つ。
//! 話者の機能が休んでいる時も、録音と文字起こしはいつもどおり動くこと。

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use common::recording::{
    assert_no_voice_mark_in_files, mic_audio, quick_timings, request, speaker_of, FakeMics, Studio,
    WAIT,
};
use common::{file_names, TempFolder};
use minutes_core::actor::SPEAKERS_UNAVAILABLE_CODE;
use minutes_core::domain::session::SessionState;
use minutes_core::domain::view::{ErrorCode, SessionView, SpeakerProgress};
use minutes_core::ports::CoreEvent;
use minutes_core::service::ModelState;
use minutes_core::store::settings::SettingsPatch;
use serde_json::json;

const FOLDER_ENV: &str = "MINUTES_T33_FOLDER";
const SLOW_VOICE_ENV: &str = "MINUTES_TEST_SLOW_VOICE_MS";
const SECOND: usize = 16_000;
const FIRST: i16 = 3_000;
const OTHER: i16 = 5_000;

fn studio(name: &str) -> Studio {
    Studio::ready(name, FakeMics::with(&["A"]), quick_timings())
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

fn record(studio: &mut Studio, people: &[i16]) -> String {
    let start = studio.service.start_recording(&request("試験", None));
    let id = start.unwrap().summary.id;
    speak(studio, people);
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    id
}

fn labels(view: &SessionView) -> Vec<&str> {
    let lines = view.segments.iter();
    lines.map(|line| speaker_of(line).unwrap_or("-")).collect()
}

fn markdown(studio: &Studio, id: &str) -> String {
    studio.wait_saved(id);
    let folder = studio.service.saved_folder(id).unwrap();
    assert_eq!(file_names(&folder), ["議事録.md", "音声.wav"]);
    fs::read_to_string(folder.join("議事録.md")).unwrap()
}

fn two_people() -> Vec<i16> {
    [FIRST, OTHER].repeat(5)
}

fn separate(on: bool) -> SettingsPatch {
    SettingsPatch {
        separate_speakers: Some(on),
        ..SettingsPatch::default()
    }
}

/// 短い発言・声の特徴を作れない音は「分からない」。番号は議事録.md にも出る
#[test]
fn a_recording_ends_with_numbers_in_the_screen_and_the_file() {
    let mut studio = studio("t33-plain");
    studio.fetch_speaker_model();
    let id = studio.start().summary.id;
    let mut people = two_people();
    people.push(1_500);
    speak(&studio, &people);
    studio.mics.hear(mic_audio(FIRST, 2 * SECOND));
    studio.mics.hear(mic_audio(0, 2 * SECOND));
    studio.mics.wait_until_heard();
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    let view = studio.wait_speakers(&id, SpeakerProgress::Settled);
    let mut wanted = ["話者1", "話者2"].repeat(5);
    wanted.extend(["-", "-"]);
    assert_eq!(labels(&view), wanted);
    let text = markdown(&studio, &id);
    assert_eq!(text.matches("　**話者1**：音量3000\n").count(), 5);
    assert_eq!(text.matches("　**話者2**：音量5000\n").count(), 5);
    assert!(text.contains("　音量1500\n"));
}

/// 変わるたびに番号が1つ進み、番号1つに知らせがちょうど1つ届く
#[test]
fn t33_one_event_for_each_revision() {
    let mut studio = studio("t33-rev");
    studio.fetch_speaker_model();
    let id = record(&mut studio, &two_people());
    studio.wait_speakers(&id, SpeakerProgress::Settled);
    let line = studio.service.session_view(&id).unwrap().segments[1]
        .id
        .clone();
    let rev = studio.service.name_speaker(&id, &line, "鈴木").unwrap();
    studio.wait_saved(&id);
    let last = studio.service.session_view(&id).unwrap().summary.rev;
    assert!(rev <= last);
    studio.seen.extend(studio.events.try_iter());
    let revs: Vec<u64> = studio
        .seen
        .iter()
        .filter_map(|event| match event {
            CoreEvent::SegmentUpserted { rev, .. } | CoreEvent::SessionUpdated { rev, .. } => {
                Some(*rev)
            }
            _ => None,
        })
        .collect();
    assert!(
        revs.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "{revs:?}"
    );
    assert_eq!(revs.last(), Some(&last));
}

/// 声で分けた本物の流れの後、AI の付けた名前が、画面と書き出した議事録.md に出る（T-70）
#[test]
fn a_name_from_the_ai_reaches_the_exported_file() {
    let mut studio = studio("t33-ai");
    studio.link_ai();
    studio.fetch_speaker_model();
    let id = record(&mut studio, &two_people());
    let view = studio.wait_speakers(&id, SpeakerProgress::Settled);
    let person = view.segments[1].id.clone();
    studio.service.name_speaker(&id, &person, "鈴木").unwrap();
    let names = json!([
        { "speaker": "話者1", "line": 1, "name": "田中先生" },
        { "speaker": "話者2", "line": 2, "name": "AI の名前" },
    ]);
    let args = json!({ "id": id, "version": studio.version(&id), "speakers": names });
    studio.ask_ai("save_summary", args).unwrap();
    let view = studio.service.session_view(&id).unwrap();
    assert_eq!(labels(&view), ["田中先生", "鈴木"].repeat(5));
    let text = markdown(&studio, &id);
    assert_eq!(text.matches("　**田中先生**：").count(), 5);
    assert_eq!(text.matches("　**鈴木**：").count(), 5);
    assert!(!text.contains("AI の名前") && !text.contains("**話者"));
}

// ---- 話者の機能が休む時 ----

#[test]
fn without_the_model_nothing_changes() {
    let mut studio = studio("t33-no-model");
    assert_eq!(
        studio.service.speaker_model_status().state,
        ModelState::Absent
    );
    let id = record(&mut studio, &[FIRST; 5]);
    let view = studio.service.session_view(&id).unwrap();
    assert_eq!(view.speaker_progress, SpeakerProgress::NotStarted);
    assert_eq!(labels(&view), ["-"; 5]);
    let error = studio.service.separate_speakers(&id).unwrap_err();
    assert_eq!(error.code, ErrorCode::ModelMissing);
    assert_eq!(studio.alert_count(SPEAKERS_UNAVAILABLE_CODE), 0);
    assert!(!markdown(&studio, &id).contains("話者"));

    // モデルを取得しても、前の議事録を勝手には分けない。頼めば分ける
    studio.fetch_speaker_model();
    let view = studio.service.session_view(&id).unwrap();
    assert_eq!(view.speaker_progress, SpeakerProgress::NotStarted);
    studio.service.separate_speakers(&id).unwrap();
    let view = studio.wait_speakers(&id, SpeakerProgress::Settled);
    assert_eq!(labels(&view), ["話者1"; 5]);
    assert!(markdown(&studio, &id).contains("**話者1**：音量3000"));
    let again = studio.service.separate_speakers(&id).unwrap_err();
    assert_eq!(again.code, ErrorCode::InvalidState);
}

#[test]
fn a_broken_part_does_not_stop_the_recording() {
    let mut studio = studio("t33-broken");
    studio.fetch_speaker_model();
    let models = studio.temp.path().join("app-data").join("models");
    fs::write(models.join("broken-speaker"), "").unwrap();
    let id = record(&mut studio, &two_people());
    studio.seen.extend(studio.events.try_iter());
    assert_eq!(studio.alert_count(SPEAKERS_UNAVAILABLE_CODE), 1);
    let view = studio.service.session_view(&id).unwrap();
    assert_eq!(view.speaker_progress, SpeakerProgress::Paused);
    assert_eq!(view.segments[9].text.as_deref(), Some("音量5000"));
    // 直ったら、頼めば続きができる
    fs::remove_file(models.join("broken-speaker")).unwrap();
    studio.service.separate_speakers(&id).unwrap();
    let view = studio.wait_speakers(&id, SpeakerProgress::Settled);
    assert_eq!(labels(&view), ["話者1", "話者2"].repeat(5));
}

#[test]
fn the_setting_stops_and_starts_the_work() {
    let mut studio = studio("t33-setting");
    studio.fetch_speaker_model();
    studio.service.update_settings(separate(false)).unwrap();
    let off = record(&mut studio, &[FIRST; 5]);
    let view = studio.service.session_view(&off).unwrap();
    assert_eq!(view.speaker_progress, SpeakerProgress::NotStarted);

    // 録音の途中でオンにすると、最初の行から分ける
    let id = studio.start().summary.id;
    speak(&studio, &two_people());
    studio.service.update_settings(separate(true)).unwrap();
    studio.service.stop_recording(&id).unwrap();
    let view = studio.wait_speakers(&id, SpeakerProgress::Settled);
    assert_eq!(labels(&view), ["話者1", "話者2"].repeat(5));

    // 途中でオフにすると、係は帰り、声の特徴も残らない
    let id = studio.start().summary.id;
    speak(&studio, &two_people());
    studio.service.update_settings(separate(false)).unwrap();
    studio.wait_no_voices();
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    let view = studio.service.session_view(&id).unwrap();
    assert_eq!(view.speaker_progress, SpeakerProgress::Paused);
}

/// 前の録音の整理は、次の録音の間は進まず、終わると進む
#[test]
fn the_cleanup_waits_for_the_next_recording() {
    let mut studio = studio("t33-wait");
    let old = record(&mut studio, &two_people());
    studio.fetch_speaker_model();
    let now = studio.start().summary.id;
    speak(&studio, &[FIRST]);
    studio.service.separate_speakers(&old).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let view = studio.service.session_view(&old).unwrap();
    assert_eq!(view.speaker_progress, SpeakerProgress::Working);
    assert_eq!(labels(&view), ["-"; 10]);
    studio.service.stop_recording(&now).unwrap();
    let view = studio.wait_speakers(&old, SpeakerProgress::Settled);
    assert_eq!(labels(&view), ["話者1", "話者2"].repeat(5));
    studio.wait_speakers(&now, SpeakerProgress::Settled);
}

/// 音声が無くなっていたら、断って何も変えない
#[test]
fn a_record_without_its_audio_is_refused() {
    let mut studio = studio("t33-no-audio");
    let id = record(&mut studio, &[FIRST; 5]);
    studio.fetch_speaker_model();
    let folder = studio.service.saved_folder(&id).unwrap();
    fs::remove_file(folder.join("音声.wav")).unwrap();
    let before = studio.service.session_view(&id).unwrap();
    let error = studio.service.separate_speakers(&id).unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(studio.service.session_view(&id).unwrap(), before);
}

/// 外で書き換えられた議事録.md は、整理の後でも黙って上書きしない（P6）
#[test]
fn the_cleanup_does_not_overwrite_a_file_changed_outside() {
    let mut studio = studio("t33-outside");
    let id = record(&mut studio, &[FIRST; 5]);
    studio.wait_saved(&id);
    let path = studio.service.saved_folder(&id).unwrap().join("議事録.md");
    fs::write(&path, "外で書いた文字").unwrap();
    studio.fetch_speaker_model();
    studio.service.separate_speakers(&id).unwrap();
    studio.wait_speakers(&id, SpeakerProgress::Settled);
    studio.wait_for(|event| match event {
        CoreEvent::SessionUpdated { summary, .. } => {
            format!("{:?}", summary.export_status).starts_with("Conflict")
        }
        _ => false,
    });
    assert_eq!(fs::read_to_string(&path).unwrap(), "外で書いた文字");
}

// ---- 途中で落とす ----

/// 子プロセスとして呼ばれた時だけ動く。整理の途中まで進めて、落とされるのを待つ
#[test]
fn child_process_entry() {
    let Ok(folder) = std::env::var(FOLDER_ENV) else {
        return;
    };
    let temp = TempFolder::adopt(folder.as_ref());
    let mut studio = Studio::open(temp, FakeMics::with(&["A"]), quick_timings(), 0);
    studio.import_model();
    studio.service.use_save_root(&studio.saved_root()).unwrap();
    studio.fetch_speaker_model();
    let id = studio.start().summary.id;
    speak(&studio, &two_people());
    let limit = Instant::now() + WAIT;
    let line = loop {
        let view = studio.service.session_view(&id).unwrap();
        if let Some(line) = view.segments.iter().find(|line| line.has_speaker_number) {
            break line.id.clone();
        }
        assert!(Instant::now() < limit);
        std::thread::sleep(Duration::from_millis(5));
    };
    studio.service.name_speaker(&id, &line, "田中先生").unwrap();
    speak(&studio, &two_people().repeat(3));
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    fs::write(studio.temp.path().join("ready"), &id).unwrap();
    std::thread::sleep(WAIT);
}

#[test]
fn t33_killed_during_the_cleanup() {
    let temp = TempFolder::new("t33-kill");
    fs::create_dir(temp.path().join("saved")).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["child_process_entry", "--exact", "--test-threads=1"])
        .env(FOLDER_ENV, temp.path())
        .env(SLOW_VOICE_ENV, "20")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let ready = temp.path().join("ready");
    let limit = Instant::now() + WAIT;
    while !fs::read(&ready).is_ok_and(|bytes| bytes.len() == 26) {
        assert!(Instant::now() < limit, "場面ができない");
        std::thread::sleep(Duration::from_millis(1));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let id = fs::read_to_string(&ready).unwrap();
    assert!(assert_no_voice_mark_in_files(temp.path()) > 5);

    let studio = Studio::open(temp, FakeMics::with(&["A"]), quick_timings(), 1_000_000);
    let left = studio.doc(&id);
    assert_eq!(left.state(), SessionState::Ready);
    assert!(left.has_unsettled_speakers(), "途中で落とせていない");
    assert_eq!(left.speakers_human().len(), 1);
    let boot = studio.service.bootstrap();
    assert!(boot.recovered_ids.is_empty(), "録音は完了していた");
    let view = studio.wait_speakers(&id, SpeakerProgress::Settled);
    assert_eq!(view.segments.len(), 40);
    assert!(view.segments.iter().all(|line| line.text.is_some()));
    let seen: BTreeSet<&str> = labels(&view).into_iter().collect();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert!(seen.contains("田中先生"), "人の名前が残る");
    let text = markdown(&studio, &id);
    assert!(text.contains("**田中先生**：") && text.contains("**話者"));
    studio.wait_no_voices();
    // もう済んでいるので、次の起動では何もしない
    let studio = studio.relaunch();
    studio.service.bootstrap();
    assert_eq!(studio.voices.load(Ordering::SeqCst), 0);
    assert_eq!(
        labels(&studio.service.session_view(&id).unwrap()),
        labels(&view)
    );
}
