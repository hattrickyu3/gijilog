//! T-12：保存先のフォルダに2ファイル以外が無い。T-13：外で変えた議事録.md を自動で上書きしない。
//! あわせて、書き出し直し（設計書 9.4・6.6）の決まりを確かめる。

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::file_names;
use common::recording::{mic_audio, quick_timings, read_wav, FakeMics, Studio};
use minutes_core::actor::OnConflict;
use minutes_core::domain::session::{AudioLocation, SessionState};
use minutes_core::domain::view::{ErrorCode, ExportStatus};

const TWO_FILES: [&str; 2] = ["議事録.md", "音声.wav"];

/// 2行の議事録を録って仕上げる。返すのは ID
fn record(studio: &mut Studio) -> String {
    let id = studio.start().summary.id;
    for loudness in [5_000, 6_000] {
        studio.mics.hear(mic_audio(loudness, 6 * 16_000));
        studio.mics.hear(mic_audio(0, 2 * 16_000));
    }
    studio.mics.wait_until_heard();
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    id
}

fn studio(name: &str) -> Studio {
    Studio::ready(name, FakeMics::with(&["A"]), quick_timings())
}

fn saved_folder(studio: &Studio, id: &str) -> PathBuf {
    studio.service.saved_folder(id).unwrap()
}

fn read(folder: &Path) -> String {
    fs::read_to_string(folder.join("議事録.md")).unwrap()
}

fn first_line(studio: &Studio, id: &str) -> String {
    studio.service.session_view(id).unwrap().segments[0]
        .id
        .clone()
}

#[test]
fn t12_only_two_files_are_ever_left() {
    let mut studio = studio("t12");
    let id = record(&mut studio);
    let first = saved_folder(&studio, &id);
    assert_eq!(file_names(&first), TWO_FILES);

    let line = first_line(&studio, &id);
    studio.service.edit_segment(&id, &line, "直した").unwrap();
    studio.wait_saved(&id);
    assert!(read(&first).contains("直した"));
    assert_eq!(file_names(&first), TWO_FILES);

    for policy in [OnConflict::Ask, OnConflict::Overwrite] {
        let status = studio.service.export_session(&id, policy).unwrap();
        assert!(matches!(status, ExportStatus::Saved { .. }), "{status:?}");
        assert_eq!(saved_folder(&studio, &id), first, "場所は変わらない");
        assert_eq!(file_names(&first), TWO_FILES);
    }

    studio
        .service
        .export_session(&id, OnConflict::SaveAsNew)
        .unwrap();
    let second = saved_folder(&studio, &id);
    assert_ne!(first, second);
    for folder in [&first, &second] {
        assert_eq!(file_names(folder), TWO_FILES);
    }
    assert_eq!(
        read_wav(&first.join("音声.wav")),
        read_wav(&second.join("音声.wav"))
    );
    assert_eq!(file_names(&studio.saved_root()).len(), 2);
    studio.service.shutdown();
}

#[test]
fn t13_outside_changes_are_kept_until_someone_chooses() {
    let mut studio = studio("t13");
    let id = record(&mut studio);
    let first = saved_folder(&studio, &id);
    let line = first_line(&studio, &id);
    let outside = "Obsidian で書き足した";
    let status = |studio: &Studio| {
        let view = studio.service.session_view(&id).unwrap();
        view.summary.export_status
    };

    // 自動の書き直し・終了時・次の起動・「確認してから」では、上書きしない
    fs::write(first.join("議事録.md"), outside).unwrap();
    studio.service.edit_segment(&id, &line, "一つ目").unwrap();
    let studio = studio.relaunch();
    studio.service.bootstrap();
    assert!(matches!(status(&studio), ExportStatus::Conflict { .. }));
    studio.service.edit_segment(&id, &line, "二つ目").unwrap();
    let answer = studio.service.export_session(&id, OnConflict::Ask).unwrap();
    assert!(matches!(answer, ExportStatus::Conflict { .. }));
    assert_eq!(read(&first), outside);

    // 別のフォルダに書き出すと、外で変えた方は残り、以後の書き出し先が替わる
    let answer = studio
        .service
        .export_session(&id, OnConflict::SaveAsNew)
        .unwrap();
    assert!(matches!(answer, ExportStatus::Saved { .. }), "{answer:?}");
    let second = saved_folder(&studio, &id);
    studio.service.edit_segment(&id, &line, "三つ目").unwrap();
    studio.wait_saved(&id);
    assert!(read(&second).contains("三つ目"));
    assert_eq!(read(&first), outside);

    // 上書きは、人が選んだ時だけ
    fs::write(second.join("議事録.md"), outside).unwrap();
    studio
        .service
        .export_session(&id, OnConflict::Overwrite)
        .unwrap();
    assert!(read(&second).contains("三つ目"));
    studio.service.shutdown();
}

#[test]
fn an_export_can_be_repeated_after_the_save_root_comes_back() {
    let mut studio = studio("t12-usb");
    fs::remove_dir(studio.saved_root()).ok();
    let id = {
        fs::create_dir(studio.saved_root()).unwrap();
        let id = studio.start().summary.id;
        studio.mics.hear(mic_audio(5_000, 6 * 16_000));
        studio.mics.wait_until_heard();
        // 録音中に USB を抜いた
        fs::remove_dir(studio.saved_root()).unwrap();
        studio.service.stop_recording(&id).unwrap();
        studio.wait_state(SessionState::Ready);
        id
    };
    let app_folder = studio.sessions_folder().join(&id);
    let view = studio.service.session_view(&id).unwrap();
    assert!(matches!(
        view.summary.export_status,
        ExportStatus::Failed { .. }
    ));
    assert!(!view.audio_available, "書き出すまでは再生できない");
    assert!(app_folder.join("audio.pcm").exists());

    // 保存先が無いままなら、何度押しても失敗し、音声は残る
    let again = studio.service.export_session(&id, OnConflict::Ask).unwrap();
    assert!(matches!(again, ExportStatus::Failed { .. }));
    assert!(app_folder.join("audio.pcm").exists());

    // 別の場所を選び直して、書き出し直す
    let other = studio.temp.path().join("other");
    fs::create_dir(&other).unwrap();
    assert!(studio.service.use_save_root(&other).unwrap().accepted);
    let studio = studio.relaunch();
    let done = studio.service.export_session(&id, OnConflict::Ask).unwrap();
    assert!(matches!(done, ExportStatus::Saved { .. }), "{done:?}");
    let folder = saved_folder(&studio, &id);
    assert!(folder.starts_with(&other));
    assert_eq!(file_names(&folder), TWO_FILES);
    assert_eq!(read_wav(&folder.join("音声.wav")).len(), 6 * 16_000);
    assert!(read(&folder).contains("音量5000"));
    assert!(studio.service.session_view(&id).unwrap().audio_available);
    let line = first_line(&studio, &id);
    studio.service.edit_segment(&id, &line, "直した").unwrap();
    studio.wait_saved(&id);
    assert!(
        !app_folder.join("audio.pcm").exists(),
        "作業用の音声は消える"
    );
    studio.service.shutdown();
}

#[test]
fn a_vanished_folder_is_told_and_the_text_can_go_elsewhere() {
    let mut studio = studio("t12-gone");
    let id = record(&mut studio);
    fs::remove_dir_all(saved_folder(&studio, &id)).unwrap();
    let error = studio.service.saved_folder(&id).unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);

    let status = studio.service.export_session(&id, OnConflict::Ask).unwrap();
    match status {
        ExportStatus::Failed { error } => assert!(error.message.contains("見つかりません")),
        other => panic!("黙って別の場所に書かない：{other:?}"),
    }
    assert!(file_names(&studio.saved_root()).is_empty());

    studio
        .service
        .export_session(&id, OnConflict::SaveAsNew)
        .unwrap();
    let folder = saved_folder(&studio, &id);
    assert_eq!(file_names(&folder), ["議事録.md"], "音声はもう無い");
    assert!(read(&folder).contains("- 音声：（見つかりません）"));
    assert_eq!(*studio.doc(&id).track().location(), AudioLocation::Missing);
    studio.service.shutdown();
}
