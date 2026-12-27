//! T-71：識別名を変えても、録音・辞書・設定が同じ中身で開ける。失敗したら、前の置き場のまま使える。

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use common::recording::{mic_audio, quick_timings, request, FakeMics, Studio};
use common::TempFolder;
use minutes_core::domain::session::SessionState;
use minutes_core::service::DictionaryEntryInput;
use minutes_core::store::data_home::{
    needs_move, settle, settle_with_hook, DataHome, Move, MoveStage,
};
use minutes_core::store::settings::SettingsPatch;

/// 置き場の全ファイルの、中身と更新日時
fn contents(root: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    fn add(root: &Path, folder: &Path, found: &mut BTreeMap<PathBuf, (Vec<u8>, SystemTime)>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                add(root, &path, found);
            } else {
                let changed = fs::metadata(&path).unwrap().modified().unwrap();
                let place = path.strip_prefix(root).unwrap().to_owned();
                found.insert(place, (fs::read(&path).unwrap(), changed));
            }
        }
    }
    let mut found = BTreeMap::new();
    add(root, root, &mut found);
    found
}

/// 前の置き場と、まだ無い今の置き場
fn places(temp: &TempFolder) -> (PathBuf, PathBuf) {
    let before = temp.path().join("old.id");
    fs::create_dir_all(before.join("sessions").join("1")).unwrap();
    fs::create_dir_all(before.join("sessions").join("空")).unwrap();
    fs::create_dir_all(before.join("EBWebView")).unwrap();
    fs::write(before.join("settings.json"), "{}").unwrap();
    fs::write(before.join("sessions/1/session.json"), "一つ目").unwrap();
    fs::write(before.join("sessions/1/audio.pcm"), vec![7; 3_000_000]).unwrap();
    fs::write(before.join("EBWebView/cache"), "画面の部品").unwrap();
    (temp.path().join("new.id").join("data"), before)
}

fn stays(result: DataHome, before: &Path) -> String {
    assert_eq!(result.folder, before, "前の置き場のまま使う");
    match result.moved {
        Move::Failed(why) => why,
        other => panic!("{other:?}"),
    }
}

#[test]
fn recordings_dictionary_and_settings_open_with_the_same_contents() {
    let mut studio = Studio::ready("t71-app", FakeMics::with(&["A"]), quick_timings());
    let words = DictionaryEntryInput {
        id: None,
        surface: "品質管理".into(),
        readings: vec!["ひんしつかんり".into()],
        variants: vec!["品質感利".into()],
        course_name: Some("試験の授業".into()),
        enabled: true,
        for_listening: true,
    };
    studio.service.save_dictionary_entry(&words).unwrap();
    let patch = SettingsPatch {
        dictionary_in_recognition: Some(true),
        pick_highlights: Some(false),
        ..SettingsPatch::default()
    };
    studio.service.update_settings(patch).unwrap();
    let started = studio
        .service
        .start_recording(&request("引っ越す録音", None));
    let id = started.unwrap().summary.id;
    studio.mics.hear(mic_audio(5_000, 6 * 16_000));
    studio.mics.hear(mic_audio(0, 2 * 16_000));
    studio.mics.wait_until_heard();
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    let line = studio.service.session_view(&id).unwrap().segments[0]
        .id
        .clone();
    studio
        .service
        .edit_segment(&id, &line, "自分で直した文")
        .unwrap();
    studio.service.shutdown();

    let open = |studio: &Studio| {
        (
            studio.service.bootstrap().settings,
            studio.service.dictionary_entries().unwrap(),
            studio.service.list_sessions().unwrap(),
            studio.service.session_view(&id).unwrap(),
            fs::read(studio.service.saved_folder(&id).unwrap().join("音声.wav")).unwrap(),
        )
    };
    let studio = studio.relaunch();
    let wanted = open(&studio);
    assert_eq!(wanted.3.segments[0].text.as_deref(), Some("自分で直した文"));
    studio.service.shutdown();

    // 今までの置き場を、前の識別名の物とみなす
    let (home, before) = (
        studio.temp.path().join("app-data"),
        studio.temp.path().join("old.id"),
    );
    fs::rename(&home, &before).unwrap();
    let kept = contents(&before);
    let settled = settle(&home, &before).unwrap();
    assert_eq!(settled.folder, home);
    assert!(matches!(settled.moved, Move::Done { files, .. } if files == kept.len()));
    assert_eq!(contents(&home), kept);

    let studio = studio.relaunch();
    assert_eq!(open(&studio), wanted);
    // 引っ越した後に直しても、控えは変わらない
    studio
        .service
        .edit_segment(&id, &line, "引っ越した後に直した文")
        .unwrap();
    studio.service.shutdown();
    assert_eq!(contents(&before), kept);
}

#[test]
fn only_the_users_things_are_carried_and_only_once() {
    let temp = TempFolder::new("t71-once");
    let (home, before) = places(&temp);
    let mut kept = contents(&before);
    let done = settle(&home, &before).unwrap();
    assert_eq!(done.folder, home);
    let bytes = 2 + "一つ目".len() as u64 + 3_000_000;
    assert_eq!(done.moved, Move::Done { files: 3, bytes });
    assert_eq!(contents(&before), kept, "控えはそのまま");
    kept.remove(Path::new("EBWebView/cache"));
    assert_eq!(contents(&home), kept);
    assert!(home.join("sessions/空").is_dir());
    assert_eq!(common::file_names(home.parent().unwrap()), ["data"]);

    // 2回目からは、前の置き場が変わっていても見ない
    fs::write(home.join("settings.json"), "今の設定").unwrap();
    fs::write(before.join("settings.json"), "前の版で変えた設定").unwrap();
    let again = settle(&home, &before).unwrap();
    assert_eq!(again.moved, Move::NotNeeded);
    assert_eq!(again.folder, home);
    let now = fs::read_to_string(home.join("settings.json")).unwrap();
    assert_eq!(now, "今の設定");
}

#[test]
fn a_new_user_has_nothing_to_move() {
    let temp = TempFolder::new("t71-new");
    let (home, before) = (temp.path().join("data"), temp.path().join("old.id"));
    let fresh = DataHome {
        folder: home.clone(),
        moved: Move::NotNeeded,
    };
    assert_eq!(settle(&home, &before).unwrap(), fresh);
    // 画面の部品の作業用だけが残っている時も、引っ越す物は無い
    fs::create_dir_all(before.join("EBWebView")).unwrap();
    assert_eq!(settle(&home, &before).unwrap(), fresh);
    assert!(!home.exists(), "置き場を作るのは、使う側");
}

#[test]
fn a_place_that_cannot_be_read_is_not_taken_for_an_empty_one() {
    let temp = TempFolder::new("t71-unreadable");
    let before = temp.path().join("old.id");
    fs::write(&before, "フォルダではない").unwrap();
    let home = temp.path().join("data");
    assert!(needs_move(&home, &before).is_err());
    assert!(settle(&home, &before).is_err());
    assert!(!home.exists());
}

#[test]
fn stopping_at_any_step_leaves_the_old_place_in_use_and_the_next_try_works() {
    use MoveStage::{AllCopied, Checked, FileCopied};
    for stop in [FileCopied, AllCopied, Checked] {
        let temp = TempFolder::new("t71-stop");
        let (home, before) = places(&temp);
        let kept = contents(&before);
        let mut stopper = |stage, _: &Path| {
            if stage == stop {
                return Err(io::Error::other("ここで止める"));
            }
            Ok(())
        };
        let why = stays(
            settle_with_hook(&home, &before, &mut stopper).unwrap(),
            &before,
        );
        assert!(why.contains("ここで止める"), "{why}");
        assert_eq!(contents(&before), kept);
        assert!(common::file_names(home.parent().unwrap()).is_empty());
        assert_eq!(settle(&home, &before).unwrap().folder, home, "{stop:?}");
    }
}

/// 電源が切れた時：写しかけが残る。使い始めず、次に最初から写し直す
#[test]
fn a_half_made_copy_is_never_used() {
    let temp = TempFolder::new("t71-half");
    let (home, before) = places(&temp);
    let half = home.with_file_name("data.moving");
    fs::create_dir_all(half.join("sessions")).unwrap();
    fs::write(half.join("settings.json"), "書きかけ").unwrap();
    fs::write(half.join("sessions/余り"), "余り").unwrap();
    assert!(needs_move(&home, &before).unwrap());
    let moved = settle(&home, &before).unwrap().moved;
    assert!(matches!(moved, Move::Done { files: 3, .. }));
    assert!(!home.join("sessions/余り").exists() && !half.exists());
    assert_eq!(fs::read(home.join("settings.json")).unwrap(), b"{}");
}

#[test]
fn a_copy_that_differs_is_not_used() {
    type Spoil = fn(&Path, &Path);
    let spoils: [(&str, Spoil); 4] = [
        ("写しの中身が違う", |_, moving| {
            fs::write(moving.join("settings.json"), "[]").unwrap()
        }),
        ("写しが足りない", |_, moving| {
            fs::remove_file(moving.join("sessions/1/session.json")).unwrap()
        }),
        ("元が変わった", |before, _| {
            fs::write(before.join("settings.json"), "[]").unwrap()
        }),
        ("元に増えた", |before, _| {
            fs::write(before.join("dictionary.json"), "{}").unwrap()
        }),
    ];
    for (name, spoil) in spoils {
        let temp = TempFolder::new("t71-differs");
        let (home, before) = places(&temp);
        let result = settle_with_hook(&home, &before, &mut |stage, moving| {
            if stage == MoveStage::AllCopied {
                spoil(&before, moving);
            }
            Ok(())
        });
        let why = stays(result.unwrap(), &before);
        assert!(why.contains("元と違いました"), "{name}: {why}");
        assert!(!home.exists(), "{name}");
    }
}

/// リンクの先は写さない。前の置き場のまま使える
#[cfg(windows)]
#[test]
fn a_link_stops_the_move() {
    let temp = TempFolder::new("t71-link");
    let (home, before) = places(&temp);
    let elsewhere = temp.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let link = before.join("models");
    let made = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .args([&link, &elsewhere])
        .output()
        .unwrap();
    assert!(made.status.success());
    let why = stays(settle(&home, &before).unwrap(), &before);
    assert!(why.contains("リンク"), "{why}");
    assert!(elsewhere.is_dir());
    fs::remove_dir(&link).unwrap();
}
