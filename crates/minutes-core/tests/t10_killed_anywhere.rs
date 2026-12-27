//! T-10：録音中・仕上げ中・書き出し中・編集の直後に**本当に強制終了**し、起動し直すと、
//! 音声・人の編集・文字が揃う。保存先には2ファイルだけが残る。
//!
//! T-23（Phase 2）の「途中で落としても、前の文字か新しい文字のどちらかが残る」も、ここで確かめる。
//!
//! このテスト自身をもう1つのプロセスとして起動し、外から落とす。

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use common::recording::{mic_audio, quick_timings, read_wav, speaker_of, FakeMics, Studio, WAIT};
use common::{file_names, TempFolder};
use minutes_core::domain::session::SessionState;
use minutes_core::domain::view::{ExportStatus, SegmentStatus, SessionView};
use minutes_core::ports::CoreEvent;
use minutes_core::service::{DictionaryEntryInput, MODEL_NEEDED_CODE};
use minutes_core::store::settings::SettingsPatch;

const FOLDER_ENV: &str = "MINUTES_T10_FOLDER";
const SCENE_ENV: &str = "MINUTES_T10_SCENE";
const SLOW_ENV: &str = "MINUTES_TEST_SLOW_MS";
const SECOND: usize = 16_000;
/// 1行ぶんの音：声6秒＋無音2秒
const LINE_SECONDS: usize = 8;

fn loudness_of(line: usize) -> i16 {
    2_000 + 10 * line as i16
}

// ---- 落とされる側 ----

/// 子プロセスとして呼ばれた時だけ動く。場面を作ったら `ready` に ID を書き、落とされるのを待つ
#[test]
fn child_process_entry() {
    let Ok(folder) = std::env::var(FOLDER_ENV) else {
        return;
    };
    let folder = PathBuf::from(folder);
    let mics = FakeMics::with(&["A"]);
    let mut studio = Studio::open(TempFolder::adopt(&folder), mics, quick_timings(), 0);
    studio.import_model();
    studio.service.use_save_root(&studio.saved_root()).unwrap();
    let id = studio.start().summary.id;
    let tell = || fs::write(folder.join("ready"), &id).unwrap();
    match std::env::var(SCENE_ENV).unwrap().as_str() {
        "録音中" => {
            speak(&studio, 0..3);
            studio.mics.hear(mic_audio(loudness_of(3), 3 * SECOND));
            wait_lines(&mut studio, 3);
            change_by_hand(&studio, &id);
            studio.mics.wait_until_heard();
            tell();
        }
        "仕上げ中" => {
            speak(&studio, 0..12);
            studio.mics.wait_until_heard();
            studio.service.stop_recording(&id).unwrap();
            wait_lines(&mut studio, 2);
            change_by_hand(&studio, &id);
            tell();
        }
        "書き出し中" => {
            speak(&studio, 0..75);
            wait_lines(&mut studio, 75);
            change_by_hand(&studio, &id);
            tell();
            studio.service.stop_recording(&id).unwrap();
        }
        "編集の直後" => {
            speak(&studio, 0..3);
            studio.mics.wait_until_heard();
            studio.service.stop_recording(&id).unwrap();
            studio.wait_state(SessionState::Ready);
            tell();
            change_by_hand(&studio, &id);
            std::process::abort(); // 成功を返した直後
        }
        "聞き直し中" => {
            speak(&studio, 0..12);
            studio.mics.wait_until_heard();
            studio.service.stop_recording(&id).unwrap();
            studio.wait_state(SessionState::Ready);
            change_by_hand(&studio, &id);
            studio.wait_saved(&id);
            for line in 0..12 {
                studio
                    .service
                    .save_dictionary_entry(&heard_as(line))
                    .unwrap();
            }
            let on = SettingsPatch {
                dictionary_in_recognition: Some(true),
                ..SettingsPatch::default()
            };
            studio.service.update_settings(on).unwrap();
            let reply = studio.service.relisten(&id).unwrap();
            assert_eq!(reply.line_count, 10, "人が直した2行は入らない");
            wait_lines(&mut studio, 3);
            tell();
        }
        other => panic!("知らない場面：{other}"),
    }
    std::thread::sleep(WAIT);
}

fn speak(studio: &Studio, lines: std::ops::Range<usize>) {
    for line in lines {
        studio.mics.hear(mic_audio(loudness_of(line), 6 * SECOND));
        studio.mics.hear(mic_audio(0, 2 * SECOND));
    }
}

/// 聞き直した時だけ現れる文字
fn new_text(line: usize) -> String {
    format!("音量{}番", loudness_of(line))
}
fn heard_as(line: usize) -> DictionaryEntryInput {
    DictionaryEntryInput {
        id: None,
        surface: new_text(line),
        readings: Vec::new(),
        variants: vec![format!("使わない例{line}")],
        course_name: None,
        enabled: true,
        for_listening: true,
    }
}

fn wait_lines(studio: &mut Studio, count: usize) {
    let mut done = 0;
    studio.wait_for(|event| {
        if let CoreEvent::SegmentUpserted { segment, .. } = event {
            done += usize::from(segment.status == SegmentStatus::Done);
        }
        done == count
    });
}

/// 1行目の文字、2行目の話者、3行目の文字（仕上げ中なら、まだ聞き取っていない行）、区切り
fn change_by_hand(studio: &Studio, id: &str) {
    let service = &studio.service;
    let lines = service.session_view(id).unwrap().segments;
    service.edit_segment(id, &lines[0].id, "人の文字1").unwrap();
    service.set_speaker(id, &lines[1].id, "田中先生").unwrap();
    service.edit_segment(id, &lines[2].id, "人の文字3").unwrap();
    service
        .add_section(id, Some(lines[1].start_ms), "本題")
        .unwrap();
}

// ---- 落とす側 ----

struct Scene {
    temp: TempFolder,
    child: Child,
}

impl Scene {
    fn play(name: &str, scene: &str, slow_ms: &str) -> Self {
        let temp = TempFolder::new(name);
        fs::create_dir(temp.path().join("saved")).unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["child_process_entry", "--exact", "--test-threads=1"])
            .env(FOLDER_ENV, temp.path())
            .env(SCENE_ENV, scene)
            .env(SLOW_ENV, slow_ms)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Self { temp, child }
    }

    fn wait_for_file(&mut self, found: impl Fn(&Path) -> bool) {
        let limit = Instant::now() + WAIT;
        while !found(self.temp.path()) {
            assert!(Instant::now() < limit, "場面ができない");
            std::hint::spin_loop();
        }
    }

    /// 落として、ID を返す
    fn kill(mut self) -> (TempFolder, String) {
        self.wait_for_file(|folder| fs::read(folder.join("ready")).is_ok_and(|b| b.len() == 26));
        self.child.kill().unwrap();
        self.finished()
    }

    fn finished(mut self) -> (TempFolder, String) {
        let status = self.child.wait().unwrap();
        assert!(!status.success(), "強制終了しているはず");
        let id = fs::read_to_string(self.temp.path().join("ready")).unwrap();
        (self.temp, id)
    }
}

fn reopen(temp: TempFolder) -> Studio {
    Studio::open(temp, FakeMics::with(&["A"]), quick_timings(), 1_000_000)
}

/// 起動し直した後に、音声・文字・人の変更・保存先が揃っていること。`lines` は完全に話し終えた行の数
fn assert_all_there(studio: &Studio, id: &str, lines: usize, least_seconds: usize) -> SessionView {
    studio.wait_saved(id);
    let view = studio.service.session_view(id).unwrap();
    assert_eq!(view.summary.state, SessionState::Ready);
    assert!(view.audio_available);
    let shown: Vec<&str> = view
        .segments
        .iter()
        .filter_map(|s| s.text.as_deref())
        .collect();
    assert_eq!(shown.len(), view.segments.len(), "文字の無い行がある");
    assert!(shown.len() >= lines);
    for (line, text) in shown.iter().enumerate() {
        let wanted = match line {
            0 => "人の文字1".to_owned(),
            2 => "人の文字3".to_owned(),
            _ => format!("音量{}", loudness_of(line)),
        };
        assert_eq!(**text, wanted, "{line}行目");
    }
    assert!(view.segments[0].locked && view.segments[2].locked);
    assert_eq!(speaker_of(&view.segments[1]), Some("田中先生"));
    assert_eq!(view.sections.len(), 1);
    assert_eq!(view.sections[0].title, "本題");

    let folders = file_names(&studio.saved_root());
    assert_eq!(
        folders.len(),
        1,
        "書きかけのフォルダが残っている：{folders:?}"
    );
    let folder = studio.service.saved_folder(id).unwrap();
    assert_eq!(file_names(&folder), ["議事録.md", "音声.wav"]);
    let audio = read_wav(&folder.join("音声.wav"));
    assert_eq!(audio.len() as u64, view.summary.duration_ms * 16);
    assert!(
        audio.len() >= least_seconds * SECOND,
        "音声が足りない：{}",
        audio.len()
    );
    for (line, at) in (0..lines).map(|line| (line, line * LINE_SECONDS * SECOND)) {
        assert_eq!(
            audio[at..at + 6 * SECOND],
            vec![loudness_of(line); 6 * SECOND]
        );
    }
    let markdown = fs::read_to_string(folder.join("議事録.md")).unwrap();
    for part in ["人の文字1", "人の文字3", "**田中先生**", "\n## 本題\n"] {
        assert!(markdown.contains(part), "{part} が無い");
    }
    view
}

#[test]
fn t10_killed_while_recording() {
    let (temp, id) = Scene::play("t10-rec", "録音中", "0").kill();
    let studio = reopen(temp);
    let boot = studio.service.bootstrap();
    assert_eq!(boot.recovered_ids, std::slice::from_ref(&id));
    // 4行目は話している途中だった。書けていた分までの音声と文字が戻る
    let view = assert_all_there(&studio, &id, 3, 3 * LINE_SECONDS + 2);
    assert_eq!(view.segments.len(), 4);
    let again = studio.service.bootstrap();
    assert_eq!(
        again.recovered_ids,
        std::slice::from_ref(&id),
        "聞き直しても同じ"
    );
    let studio = studio.relaunch();
    assert!(studio.service.bootstrap().recovered_ids.is_empty());
    assert_eq!(studio.service.session_view(&id).unwrap(), view);
    studio.service.shutdown();
}

#[test]
fn t10_killed_while_finishing() {
    let (temp, id) = Scene::play("t10-finish", "仕上げ中", "150").kill();
    let studio = reopen(temp);
    studio.service.bootstrap();
    assert_all_there(&studio, &id, 12, 12 * LINE_SECONDS);
    studio.service.shutdown();
}

/// モデルが消えていても、起動でき、知らせが出て、用意すれば続きが始まる
#[test]
fn t10_recovery_waits_for_a_model_and_then_goes_on() {
    let (temp, id) = Scene::play("t10-model", "仕上げ中", "150").kill();
    fs::remove_dir_all(temp.path().join("app-data").join("models")).unwrap();
    let mut studio = reopen(temp);
    studio.service.bootstrap();
    studio.wait_alert(MODEL_NEEDED_CODE);
    assert!(
        !studio.service.is_busy(),
        "待っているだけなら、閉じるのを止めない"
    );
    let line = &studio.service.session_view(&id).unwrap().segments[0].id;
    studio.service.edit_segment(&id, line, "人の文字1").unwrap();
    studio.import_model();
    assert_all_there(&studio, &id, 12, 12 * LINE_SECONDS);
    studio.service.shutdown();
}

/// 書き出しの途中で3回落とす。`name` のファイルができた瞬間が、落とす時機になる。
/// 返すのは、本当に書き出しの途中だった回数
fn kill_while_exporting(name: &str) -> usize {
    let mut interrupted = 0;
    for _ in 0..3 {
        let mut scene = Scene::play("t10-export", "書き出し中", "0");
        scene.wait_for_file(|folder| {
            let saved = fs::read_dir(folder.join("saved")).unwrap();
            saved.flatten().any(|e| e.path().join(name).exists())
        });
        let (temp, id) = scene.kill();
        let session = temp.path().join("app-data").join("sessions").join(&id);
        // 保存の入れ替えの一瞬に落ちると `session.json` は無い。アプリと同じく、残っている新しい版を見る
        let json = ["session.json", "session.json.tmp", "session.prev.json"]
            .iter()
            .find_map(|name| fs::read_to_string(session.join(name)).ok())
            .expect("読める版が1つはある");
        interrupted += usize::from(json.contains("\"finalizing\""));
        let studio = reopen(temp);
        studio.service.bootstrap();
        assert_all_there(&studio, &id, 75, 75 * LINE_SECONDS);
        studio.service.shutdown();
    }
    println!("{name}：3回のうち{interrupted}回は、書き出しの途中だった");
    interrupted
}

/// 書き出し先のフォルダができた瞬間。2つ目のフォルダを作らず、同じ場所で続ける
#[test]
fn t10_killed_as_soon_as_the_folder_appears() {
    assert!(kill_while_exporting("") > 0, "途中で落とせていない");
}

#[test]
fn t10_killed_while_copying_the_audio() {
    assert!(
        kill_while_exporting("音声.wav.tmp") > 0,
        "途中で落とせていない"
    );
}

#[test]
fn t10_killed_after_the_audio_is_copied() {
    kill_while_exporting("音声.wav");
}

#[test]
fn t10_killed_after_the_markdown_is_written() {
    kill_while_exporting("議事録.md");
}

/// 点検の中-1：完了した後の編集の直後に落ちても、次の起動で議事録.md が追い付く
#[test]
fn t10_killed_right_after_an_edit_of_a_finished_record() {
    let scene = Scene::play("t10-edit", "編集の直後", "0");
    let (temp, id) = scene.finished();
    let studio = reopen(temp);
    let boot = studio.service.bootstrap();
    assert!(boot.recovered_ids.is_empty(), "録音は完了していた");
    assert_all_there(&studio, &id, 3, 3 * LINE_SECONDS);
    assert!(matches!(
        studio
            .service
            .session_view(&id)
            .unwrap()
            .summary
            .export_status,
        ExportStatus::Saved { .. }
    ));
    studio.service.shutdown();
}

/// T-23：聞き直しの途中で落ちても、どの行にも前の文字か新しい文字があり、人の文字は変わらない。
/// 起動し直すと、残りを聞き直す
#[test]
fn t23_killed_while_listening_again() {
    let (temp, id) = Scene::play("t23-relisten", "聞き直し中", "60").kill();
    let mut studio = reopen(temp);
    let left = studio.doc(&id);
    let mut waiting = 0;
    for (line, segment) in left.segments().iter().enumerate() {
        let machine = &segment.machine().expect("文字が消えた").text;
        let old = format!("音量{}", loudness_of(line));
        assert!(*machine == old || *machine == new_text(line), "{machine}");
        waiting += usize::from(segment.is_pending());
    }
    assert!(waiting > 0, "途中で落とせていない");
    assert_eq!(left.segments()[0].human().unwrap().text(), "人の文字1");
    assert_eq!(left.segments()[2].human().unwrap().text(), "人の文字3");

    let boot = studio.service.bootstrap();
    assert!(boot.recovered_ids.is_empty(), "録音は完了していた");
    wait_lines(&mut studio, waiting);
    studio.wait_saved(&id);
    let view = studio.service.session_view(&id).unwrap();
    for (line, segment) in view.segments.iter().enumerate() {
        let old = format!("音量{}", loudness_of(line));
        let (text, machine) = match line {
            0 => ("人の文字1".to_owned(), old),
            2 => ("人の文字3".to_owned(), old),
            _ => (new_text(line), new_text(line)),
        };
        assert_eq!(segment.text.as_deref(), Some(text.as_str()));
        assert_eq!(segment.machine_text.as_deref(), Some(machine.as_str()));
    }
    assert_eq!(speaker_of(&view.segments[1]), Some("田中先生"));
    let folder = studio.service.saved_folder(&id).unwrap();
    assert_eq!(file_names(&folder), ["議事録.md", "音声.wav"]);
    let markdown = fs::read_to_string(folder.join("議事録.md")).unwrap();
    assert!(markdown.contains("人の文字1") && markdown.contains(&new_text(11)));
    studio.service.shutdown();
}
