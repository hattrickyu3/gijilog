//! 録った後の議事録の決まり：編集が残ること、一覧、再生する音声、やり直し、削除、モデルの取得。

mod common;

use std::fs;

use common::file_names;
use common::recording::{
    loudness_text, mic_audio, quick_timings, read_wav, request, speaker_of, FakeMics, Studio,
};
use minutes_core::domain::session::SessionState;
use minutes_core::domain::view::{AppError, ErrorCode, SegmentStatus, SessionView};
use minutes_core::engine::catalog::ModelVariant;
use minutes_core::ports::CoreEvent;
use minutes_core::service::{MinutesService, ModelState, ModelStatus};

const SECOND: usize = 16_000;

fn studio(name: &str) -> Studio {
    Studio::ready(name, FakeMics::with(&["A"]), quick_timings())
}

fn record(studio: &mut Studio, title: &str, loudness: &[i16]) -> String {
    let view = studio
        .service
        .start_recording(&request(title, None))
        .unwrap();
    for loudness in loudness {
        studio.mics.hear(mic_audio(*loudness, 6 * SECOND));
        studio.mics.hear(mic_audio(0, 2 * SECOND));
    }
    studio.mics.wait_until_heard();
    studio.service.stop_recording(&view.summary.id).unwrap();
    studio.wait_state(SessionState::Ready);
    view.summary.id
}

fn view(studio: &Studio, id: &str) -> SessionView {
    studio.service.session_view(id).unwrap()
}

fn texts(view: &SessionView) -> Vec<Option<&str>> {
    view.segments.iter().map(|s| s.text.as_deref()).collect()
}

#[test]
fn everything_a_person_changed_is_there_after_a_restart() {
    let mut studio = studio("lib-edit");
    let id = record(&mut studio, "前の題名", &[5_000, 6_000, 7_000]);
    let folder = studio.service.saved_folder(&id).unwrap();
    // 録った起動とは別の起動で直す
    let studio = studio.relaunch();
    let lines = view(&studio, &id).segments;
    let service = &studio.service;
    let edited = service.edit_segment(&id, &lines[0].id, "人の文字").unwrap();
    assert!(edited.segment.locked);
    let spoken = service.set_speaker(&id, &lines[1].id, "田中先生").unwrap();
    assert_eq!(speaker_of(&spoken.segment), Some("田中先生"));
    assert!(!spoken.segment.locked, "話者だけでは文字をロックしない");
    let section = service
        .add_section(&id, Some(lines[1].start_ms), "仮")
        .unwrap();
    service.rename_section(&id, &section.id, "本題").unwrap();
    let doomed = service
        .add_section(&id, Some(lines[2].start_ms), "消す")
        .unwrap();
    service.remove_section(&id, &doomed.id).unwrap();
    let renamed = service
        .rename_session(&id, "後の題名", Some("別の授業"))
        .unwrap();
    assert_eq!(renamed.course_name.as_deref(), Some("別の授業"));
    let before = view(&studio, &id);

    let studio = studio.relaunch();
    let mut after = view(&studio, &id);
    // 終える時の書き直しの印（番号と時刻）だけが進む
    after.summary.rev = before.summary.rev;
    after.summary.export_status = before.summary.export_status.clone();
    assert_eq!(after, before);
    assert_eq!(
        studio.service.saved_folder(&id).unwrap(),
        folder,
        "題名を変えてもフォルダ名は変えない"
    );
    let markdown = fs::read_to_string(folder.join("議事録.md")).unwrap();
    for part in [
        "# 後の題名\n",
        "- 授業：別の授業\n",
        "　人の文字\n",
        "\n## 本題\n\n**00:00:07**　**田中先生**：音量6000\n",
    ] {
        assert!(markdown.contains(part), "{part} が無い\n{markdown}");
    }
    assert!(!markdown.contains("音量5000") && !markdown.contains("消す"));
    let listed = studio.service.list_sessions().unwrap();
    assert_eq!(listed, [view(&studio, &id).summary]);
    assert_eq!(
        studio.service.course_names().unwrap(),
        ["別の授業", "試験の授業"]
    );
    studio.service.shutdown();
}

/// 1行の時刻で音声.wav を切り出すと、その行の音が入っている
#[test]
fn every_line_points_at_its_own_sound() {
    let mut studio = studio("lib-play");
    let id = record(&mut studio, "再生", &[5_000, 6_000, 7_000, 8_000]);
    let path = studio.service.playable_audio(&id).unwrap().unwrap();
    let audio = read_wav(&path);
    let view = view(&studio, &id);
    assert!(view.audio_available);
    assert_eq!(audio.len() as u64, view.summary.duration_ms * 16);
    assert_eq!(view.segments.len(), 4);
    for line in &view.segments {
        let part = &audio[(line.start_ms * 16) as usize..(line.end_ms * 16) as usize];
        let pcm: Vec<f32> = part.iter().map(|v| f32::from(*v) / 32_768.0).collect();
        assert_eq!(line.text.as_deref(), Some(loudness_text(&pcm).as_str()));
        // 余白（0.3秒）の後に話し始める。ずれていれば、ここに声が無い
        let lead = usize::from(line.start_ms > 0) * 4_800;
        assert!(part[..lead].iter().all(|v| *v == 0) && part[lead + 256] != 0);
    }
    studio.service.shutdown();
}

/// 点検の低-2：音声.wav が無い、または短い時は、再生だけを止める
#[test]
fn a_missing_or_cut_wav_only_stops_playback() {
    let mut studio = studio("lib-wav");
    let id = record(&mut studio, "音声", &[5_000]);
    let path = studio.service.playable_audio(&id).unwrap().unwrap();
    let whole = fs::read(&path).unwrap();
    let can_play = |studio: &Studio| {
        let shown = view(studio, &id).audio_available;
        assert_eq!(shown, studio.service.playable_audio(&id).unwrap().is_some());
        shown
    };
    assert!(can_play(&studio));
    fs::write(&path, &whole[..whole.len() / 2]).unwrap();
    assert!(!can_play(&studio));
    fs::remove_file(&path).unwrap();
    assert!(!can_play(&studio));

    let line = view(&studio, &id).segments[0].id.clone();
    studio.service.edit_segment(&id, &line, "直せる").unwrap();
    studio.wait_saved(&id);
    let studio = studio.relaunch();
    assert!(!can_play(&studio), "書き手がいなくても同じ答え");
    assert_eq!(texts(&view(&studio, &id)), [Some("直せる")]);
    fs::write(&path, &whole).unwrap();
    assert!(can_play(&studio), "戻せば、また再生できる");
    studio.service.shutdown();
}

#[test]
fn a_failed_line_can_be_heard_again_even_after_a_restart() {
    let mut studio = studio("lib-retry");
    let id = record(&mut studio, "やり直し", &[9_000, 5_000]);
    let mut studio = {
        assert_eq!(view(&studio, &id).segments[0].status, SegmentStatus::Failed);
        studio.relaunch()
    };
    let line = view(&studio, &id).segments[0].id.clone();
    // 身代わりの認識は、読み込んでから2回失敗する。1度目のやり直しは失敗、2度目で通る
    for wanted in [SegmentStatus::Failed, SegmentStatus::Done] {
        studio.service.retry_segment(&id, &line).unwrap();
        studio.wait_for(|e| {
            matches!(e, CoreEvent::SegmentUpserted { segment, .. }
                if segment.id == line && segment.status == wanted)
        });
    }
    studio.wait_saved(&id);
    let markdown = studio.service.saved_folder(&id).unwrap().join("議事録.md");
    assert!(fs::read_to_string(markdown).unwrap().contains("音量9000"));
    let refused = studio.service.retry_segment(&id, &line).unwrap_err();
    assert_eq!(refused.code, ErrorCode::InvalidState);
    studio.service.shutdown();
}

#[test]
fn deleting_removes_only_the_record_inside_the_app() {
    let mut studio = studio("lib-delete");
    let kept = record(&mut studio, "残す", &[5_000]);
    let doomed = record(&mut studio, "消す", &[6_000]);
    let saved = studio.service.saved_folder(&doomed).unwrap();
    for bad in ["", "..", "../../saved", "9999999999999999999999999Z"] {
        assert!(studio.service.delete_session(bad).is_err(), "{bad}");
    }
    let recording = studio.start().summary.id;
    let refused = studio.service.delete_session(&recording).unwrap_err();
    assert_eq!(refused.code, ErrorCode::InvalidState);
    studio.service.stop_recording(&recording).unwrap();
    studio.wait_state(SessionState::Ready);

    studio.service.delete_session(&doomed).unwrap();
    let ids = |studio: &Studio| -> Vec<String> {
        let listed = studio.service.list_sessions().unwrap();
        listed.into_iter().map(|s| s.id).collect()
    };
    assert_eq!(ids(&studio), [recording.clone(), kept.clone()], "新しい順");
    assert_eq!(file_names(&saved), ["議事録.md", "音声.wav"]);
    let gone = studio.service.session_view(&doomed).unwrap_err();
    assert_eq!(gone.code, ErrorCode::NotFound);

    // 消している途中で落ちた跡は、次の起動で片づける。形の違う名前には触らない
    let half = studio.sessions_folder().join(format!("{doomed}.deleted"));
    let other = studio.sessions_folder().join("メモ.deleted");
    fs::create_dir(&half).unwrap();
    fs::create_dir(&other).unwrap();
    let studio = studio.relaunch();
    studio.service.bootstrap();
    assert!(!half.exists() && other.exists());
    assert_eq!(ids(&studio), [recording, kept]);
    studio.service.shutdown();
}

#[test]
fn the_list_is_rebuilt_when_its_copy_is_broken_or_old() {
    let mut studio = studio("lib-list");
    let id = record(&mut studio, "一覧", &[5_000]);
    let studio = studio.relaunch();
    let copy = studio.sessions_folder().join(&id).join("summary.json");
    let title = |studio: &Studio| studio.service.list_sessions().unwrap()[0].title.clone();
    assert_eq!(title(&studio), "一覧");
    assert!(copy.exists());
    fs::write(&copy, "{ broken").unwrap();
    assert_eq!(title(&studio), "一覧");
    studio
        .service
        .rename_session(&id, "新しい名前", None)
        .unwrap();
    assert_eq!(
        title(&studio),
        "新しい名前",
        "書き手がいる間は、そちらに聞く"
    );
    let studio = studio.relaunch();
    assert_eq!(title(&studio), "新しい名前", "古い写しは使わない");
    studio.service.shutdown();
}

#[test]
fn a_record_from_a_newer_app_can_be_read_but_not_changed() {
    let mut studio = studio("lib-newer");
    let id = record(&mut studio, "新しい版", &[5_000]);
    let studio = studio.relaunch();
    let folder = studio.sessions_folder().join(&id);
    let path = folder.join("session.json");
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    json["schemaVersion"] = 2.into();
    let bytes = serde_json::to_vec(&json).unwrap();
    fs::write(&path, &bytes).unwrap();

    studio.service.bootstrap();
    let shown = view(&studio, &id);
    assert!(shown.read_only);
    let line = &shown.segments[0].id;
    let refused = studio
        .service
        .edit_segment(&id, line, "変える")
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::ReadOnly);
    assert_eq!(fs::read(&path).unwrap(), bytes, "1文字も変えない");
    studio.service.shutdown();
}

#[test]
fn a_model_is_used_only_after_its_contents_are_checked() {
    let mut studio = Studio::empty("lib-model", FakeMics::with(&["A"]), quick_timings());
    let app_data = studio.temp.path().join("app-data");
    let plan = app_data.join("fetch-plan");
    let models = app_data.join("models");
    let fetch = |studio: &Studio| fetch_model(&studio.service);
    fn fetch_model(service: &MinutesService) -> (Result<ModelStatus, AppError>, Vec<u64>) {
        let mut heard = Vec::new();
        let result =
            service.download_model(ModelVariant::Ternary, &mut |p| heard.push(p.received_bytes));
        (result, heard)
    }

    let (offline, _) = fetch(&studio);
    let error = offline.unwrap_err();
    assert_eq!(
        (error.code, error.retryable),
        (ErrorCode::DownloadFailed, true)
    );

    fs::write(&plan, "bbbb").unwrap();
    assert_eq!(fetch(&studio).0.unwrap_err().code, ErrorCode::ModelInvalid);
    assert!(file_names(&models).is_empty(), "違うものは残さない");

    fs::write(&plan, "wait").unwrap();
    std::thread::scope(|scope| {
        let service = &studio.service;
        let waiting = scope.spawn(|| fetch_model(service).0);
        while studio.service.bootstrap().models[0].state != ModelState::Downloading {
            std::thread::yield_now();
        }
        let twice = fetch(&studio).0.unwrap_err();
        assert_eq!(twice.code, ErrorCode::InvalidState);
        studio.service.cancel_model_download(ModelVariant::Ternary);
        let status = waiting.join().unwrap().unwrap();
        assert_eq!(status.state, ModelState::Absent);
    });
    assert!(file_names(&models).is_empty(), "取りやめたら消す");

    // 取得の途中で落ちた跡は、次の起動で消える
    fs::write(models.join("fake.safetensors.downloading"), "aa").unwrap();
    studio = studio.relaunch();
    assert!(file_names(&models).is_empty());

    fs::write(&plan, "aaaa").unwrap();
    let (done, heard) = fetch(&studio);
    assert_eq!(done.unwrap().state, ModelState::Ready);
    assert_eq!(heard, [1, 2, 3, 4]);
    assert_eq!(file_names(&models), ["fake.safetensors"]);
}
