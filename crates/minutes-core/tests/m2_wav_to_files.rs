//! 段階M2：WAV を流すと session.json と保存先の2ファイルができる。認識は身代わりを使う。

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{file_names, new_doc, CountingIds, FixedClock, TempFolder};
use minutes_core::actor::{ActorPorts, ActorSettings, RunningSession, SessionActor};
use minutes_core::domain::segment::RecogState;
use minutes_core::domain::session::{AudioLocation, SessionDoc, SessionState};
use minutes_core::domain::view::{ErrorCode, ExportStatus, SegmentStatus, SegmentView};
use minutes_core::domain::SegmentId;
use minutes_core::engine::worker::{spawn_recognition_worker, RecognitionThreads};
use minutes_core::engine::{
    check_input, Capabilities, EngineInfo, Recognition, RecognitionHints, RecognizeError,
    Recognizer,
};
use minutes_core::ports::{CoreEvent, EventSink};
use minutes_core::recording::intake::Intake;
use minutes_core::speech::detector::SpeechDetector;
use minutes_core::speech::segmenter::SegmenterConfig;
use minutes_core::store::audio::{sha256_file, AudioReader};
use minutes_core::store::recovery::{recover_session, RecoveryTools};
use minutes_core::store::session_repo::SessionRepo;

const WAIT: Duration = Duration::from_secs(20);

struct Loudness;
impl SpeechDetector for Loudness {
    fn score(&mut self, frame: &[i16]) -> f32 {
        if frame.iter().any(|v| v.abs() > 1_000) {
            0.9
        } else {
            0.0
        }
    }
    fn reset(&mut self) {}
}

/// 音の大きさを文字にする身代わり。大きさ9000は毎回失敗、大きさ8000は1回目だけ失敗、3000は話し声なし
#[derive(Default)]
struct FakeRecognizer {
    failed_once: Mutex<bool>,
    /// 1件ごとに、合図が来るまで待つ
    gate: Option<Mutex<Receiver<()>>>,
}
impl Recognizer for FakeRecognizer {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            name: "fake".into(),
            variant: "fake".into(),
            model_sha256: "0".repeat(64),
        }
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
    fn recognize(&self, pcm: &[f32], _: &RecognitionHints) -> Result<Recognition, RecognizeError> {
        check_input(pcm)?;
        if let Some(gate) = &self.gate {
            let _ = gate.lock().unwrap().recv_timeout(WAIT);
        }
        let loudness = (pcm.iter().fold(0.0f32, |m, v| m.max(v.abs())) * 32_768.0).round() as i32;
        match loudness {
            9_000 => Err(RecognizeError::Crashed),
            8_000 if !std::mem::replace(&mut *self.failed_once.lock().unwrap(), true) => {
                Err(RecognizeError::Engine("1回目".into()))
            }
            3_000 => Ok(Recognition::new("  ", 1.0)),
            _ => Ok(Recognition::new(&format!(" 音量{loudness} "), 1.0)),
        }
    }
}

struct Events(Mutex<Sender<CoreEvent>>);
impl EventSink for Events {
    fn emit(&self, event: CoreEvent) {
        let _ = self.0.lock().unwrap().send(event);
    }
}

struct Bench {
    temp: TempFolder,
    events: Receiver<CoreEvent>,
    seen: Vec<CoreEvent>,
    session: RunningSession,
}

impl Bench {
    fn start(name: &str, recognizer: FakeRecognizer) -> Self {
        let temp = TempFolder::new(name);
        fs::create_dir(temp.path().join("session")).unwrap();
        fs::create_dir(temp.path().join("saved")).unwrap();
        Self::resume(temp, new_doc("M2の試験"), recognizer)
    }

    fn resume(temp: TempFolder, doc: SessionDoc, recognizer: FakeRecognizer) -> Self {
        let (sender, events) = mpsc::channel();
        let session = start_actor(temp.path(), doc, sender);
        spawn_recognition_worker(
            session.handle().clone(),
            Box::new(recognizer),
            RecognitionThreads {
                live: 1,
                catch_up: 1,
            },
        )
        .unwrap();
        Self {
            temp,
            events,
            seen: Vec::new(),
            session,
        }
    }

    fn session_folder(&self) -> PathBuf {
        self.temp.path().join("session")
    }

    /// (秒, 音量) の並びを録音の代わりに流し、停止する
    fn record(&self, parts: &[(u64, i16)]) {
        let mut intake = Intake::start(
            &self.session_folder(),
            Box::new(Loudness),
            SegmenterConfig::default(),
            self.session.handle().clone(),
        )
        .unwrap();
        for (seconds, loudness) in parts {
            for chunk in vec![*loudness; (*seconds * 16_000) as usize].chunks(1_000) {
                intake.push(chunk).unwrap();
            }
        }
        let end = intake.close_span();
        assert!(end.error.is_none(), "{:?}", end.error);
        let recorded = end.recorded;
        self.session.handle().stop(recorded).unwrap();
    }

    fn wait_for(&mut self, mut found: impl FnMut(&CoreEvent) -> bool) -> CoreEvent {
        loop {
            let event = self.events.recv_timeout(WAIT).expect("知らせが来ない");
            self.seen.push(event.clone());
            if found(&event) {
                return event;
            }
        }
    }

    fn wait_ready(&mut self) -> ExportStatus {
        let event = self.wait_for(|e| {
            matches!(e, CoreEvent::SessionUpdated { summary, .. } if summary.state == SessionState::Ready)
        });
        match event {
            CoreEvent::SessionUpdated { summary, .. } => summary.export_status,
            _ => unreachable!(),
        }
    }

    fn lines(&self) -> Vec<SegmentView> {
        self.session.handle().view().unwrap().segments
    }

    fn saved_doc(&self) -> SessionDoc {
        SessionRepo::new(&self.session_folder()).load().unwrap().doc
    }

    fn saved_folder(&self) -> PathBuf {
        self.temp
            .path()
            .join("saved")
            .join("2026-12-24_1030_M2の試験")
    }

    fn markdown(&self) -> String {
        fs::read_to_string(self.saved_folder().join("議事録.md")).unwrap()
    }
}

fn start_actor(folder: &Path, doc: SessionDoc, sender: Sender<CoreEvent>) -> RunningSession {
    SessionActor::start(
        doc,
        ActorSettings {
            session_folder: folder.join("session"),
            save_root: Some(folder.join("saved")),
            course_name: Some("試験の授業".into()),
            app_version: "test".into(),
        },
        ActorPorts {
            clock: Arc::new(FixedClock),
            ids: Arc::new(CountingIds::default()),
            events: Arc::new(Events(Mutex::new(sender))),
        },
    )
    .unwrap()
}

fn id_of(line: &SegmentView) -> SegmentId {
    SegmentId::new(line.id.clone()).unwrap()
}

#[test]
fn a_recording_becomes_session_json_and_exactly_two_files() {
    let mut bench = Bench::start("m2-basic", FakeRecognizer::default());
    // ふつう／話し声なし／1回目だけ失敗／毎回失敗／停止直前の発話
    bench.record(&[
        (6, 5_000),
        (1, 0),
        (6, 3_000),
        (1, 0),
        (6, 8_000),
        (1, 0),
        (6, 9_000),
        (1, 0),
        (2, 6_000),
    ]);
    let status = bench.wait_ready();
    assert!(matches!(status, ExportStatus::Saved { .. }), "{status:?}");

    assert_eq!(
        file_names(&bench.saved_folder()),
        ["議事録.md", "音声.wav"],
        "P5：2つだけ"
    );
    assert_eq!(
        file_names(&bench.session_folder()),
        ["session.json", "session.prev.json"],
        "作業用の音声は消える"
    );

    let doc = bench.saved_doc();
    assert_eq!(doc.state(), SessionState::Ready);
    let states: Vec<&RecogState> = doc.segments().iter().map(|s| s.recog()).collect();
    assert_eq!(
        states[0..3],
        [&RecogState::Done, &RecogState::Empty, &RecogState::Done]
    );
    assert_eq!(
        *states[3],
        RecogState::Failed {
            code: "CRASHED".into(),
            attempts: 2
        }
    );
    assert_eq!(doc.segments()[0].machine().unwrap().text, "音量5000");
    assert_eq!(
        doc.segments()[0].machine().unwrap().engine.app_version,
        "test"
    );

    let wav = bench.saved_folder().join("音声.wav");
    assert_eq!(
        AudioReader::open_wav(&wav).unwrap().total_samples(),
        30 * 16_000
    );
    match doc.track().location() {
        AudioLocation::Exported { sha256, .. } => assert_eq!(*sha256, sha256_file(&wav).unwrap()),
        other => panic!("{other:?}"),
    }
    let markdown = bench.markdown();
    for part in [
        "# M2の試験",
        "- 授業：試験の授業",
        "- 長さ：30秒",
        "音量5000",
        "音量8000",
        "（聞き取れませんでした）",
        "音量6000",
    ] {
        assert!(markdown.contains(part), "{part} が無い\n{markdown}");
    }

    // 変更1回につき、知らせがちょうど1つ（rev が1ずつ増え、飛びも重なりも無い）
    let revs: Vec<u64> = bench
        .seen
        .iter()
        .filter_map(|e| match e {
            CoreEvent::SegmentUpserted { rev, .. } | CoreEvent::SessionUpdated { rev, .. } => {
                Some(*rev)
            }
            _ => None,
        })
        .collect();
    assert_eq!(revs, (1..=doc.rev()).collect::<Vec<_>>());
    bench.session.shutdown();
}

#[test]
fn an_edit_during_recognition_wins_and_reaches_the_markdown() {
    let (open_gate, gate) = mpsc::channel();
    let mut bench = Bench::start(
        "m2-edit",
        FakeRecognizer {
            gate: Some(Mutex::new(gate)),
            ..Default::default()
        },
    );
    bench.record(&[(6, 5_000), (1, 0), (6, 6_000)]);
    bench.wait_for(|e| matches!(e, CoreEvent::SegmentUpserted { segment, .. } if segment.status == SegmentStatus::Running));
    let lines = bench.lines();
    let reply = bench
        .session
        .handle()
        .edit(&id_of(&lines[0]), "人が先に書いた")
        .unwrap();
    assert!(reply.segment.locked);
    assert_eq!(
        bench.saved_doc().rev(),
        reply.rev,
        "返事の時点でディスクにある"
    );
    for _ in 0..2 {
        open_gate.send(()).unwrap();
    }
    bench.wait_ready();

    let lines = bench.lines();
    assert_eq!(lines[0].text.as_deref(), Some("人が先に書いた"));
    assert_eq!(lines[0].machine_text.as_deref(), Some("音量5000"));
    assert!(bench.markdown().contains("人が先に書いた") && !bench.markdown().contains("音量5000"));
    bench.session.shutdown();
}

#[test]
fn editing_after_the_end_rewrites_the_markdown_but_never_over_outside_changes() {
    let mut bench = Bench::start("m2-after", FakeRecognizer::default());
    bench.record(&[(6, 5_000)]);
    bench.wait_ready();
    let id = id_of(&bench.lines()[0]);
    let is_status = |want: fn(&ExportStatus) -> bool| move |e: &CoreEvent| matches!(e, CoreEvent::SessionUpdated { summary, .. } if want(&summary.export_status));

    bench.session.handle().edit(&id, "後から直した").unwrap();
    bench.wait_for(is_status(|s| *s == ExportStatus::Pending));
    bench.wait_for(is_status(|s| matches!(s, ExportStatus::Saved { .. })));
    assert!(bench.markdown().contains("後から直した"));

    let path = bench.saved_folder().join("議事録.md");
    fs::write(&path, "アプリの外で書いた").unwrap();
    bench.session.handle().revert(&id).unwrap();
    bench.session.shutdown(); // 終える時の書き直しでも、外の変更は潰さない
    assert_eq!(fs::read_to_string(&path).unwrap(), "アプリの外で書いた");
    let doc = SessionRepo::new(&bench.temp.path().join("session"))
        .load()
        .unwrap()
        .doc;
    assert!(matches!(doc.export().status, ExportStatus::Conflict { .. }));
}

#[test]
fn a_missing_save_root_fails_only_the_export() {
    let mut bench = Bench::start("m2-usb", FakeRecognizer::default());
    fs::remove_dir(bench.temp.path().join("saved")).unwrap();
    bench.record(&[(6, 5_000)]);
    match bench.wait_ready() {
        ExportStatus::Failed { error } => assert_eq!(error.code, ErrorCode::ExportFailed),
        other => panic!("{other:?}"),
    }
    assert!(
        bench.session_folder().join("audio.pcm").exists(),
        "音声は残る"
    );
    assert_eq!(bench.lines()[0].text.as_deref(), Some("音量5000"));
    bench.session.shutdown();
}

#[test]
fn a_failed_save_keeps_the_text_before_the_edit() {
    let mut bench = Bench::start("m2-save-fail", FakeRecognizer::default());
    bench.record(&[(6, 5_000)]);
    bench.wait_ready();
    let id = id_of(&bench.lines()[0]);
    // 一時ファイルの場所をフォルダでふさぎ、書けなくする
    let blocker = bench.session_folder().join("session.json.tmp");
    fs::create_dir(&blocker).unwrap();
    let error = bench
        .session
        .handle()
        .edit(&id, "保存できない編集")
        .unwrap_err();
    assert_eq!(
        (error.code, error.retryable),
        (ErrorCode::StoreWriteFailed, true)
    );
    assert_eq!(bench.lines()[0].text.as_deref(), Some("音量5000"));
    fs::remove_dir(&blocker).unwrap();
    bench
        .session
        .handle()
        .edit(&id, "保存できない編集")
        .unwrap();
    assert_eq!(
        bench.saved_doc().segments()[0].human().unwrap().text(),
        "保存できない編集"
    );
    bench.session.shutdown();
}

const FOLDER_ENV: &str = "MINUTES_M2_FOLDER";

/// 子プロセスとして呼ばれた時だけ動く。録音中に編集し、成功の返事の直後に異常終了する
#[test]
fn child_process_entry() {
    let Ok(folder) = std::env::var(FOLDER_ENV) else {
        return;
    };
    let folder = PathBuf::from(folder);
    let (sender, _events) = mpsc::channel();
    let session = start_actor(&folder, new_doc("M2の試験"), sender);
    let mut intake = Intake::start(
        &folder.join("session"),
        Box::new(Loudness),
        SegmenterConfig::default(),
        session.handle().clone(),
    )
    .unwrap();
    for chunk in [
        vec![5_000i16; 6 * 16_000],
        vec![0; 16_000],
        vec![6_000; 3 * 16_000],
    ] {
        intake.push(&chunk).unwrap();
    }
    let lines = session.handle().view().unwrap().segments;
    session
        .handle()
        .edit(&id_of(&lines[0]), "落ちる直前の編集")
        .unwrap();
    std::process::abort();
}

/// T-11 を、本物の書き手（SessionActor）を通して確かめる。続きの復旧と書き出しまで通す
#[test]
fn t11_segment_edit_survives_a_kill_and_the_session_can_be_finished() {
    let temp = TempFolder::new("m2-kill");
    fs::create_dir(temp.path().join("session")).unwrap();
    fs::create_dir(temp.path().join("saved")).unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["child_process_entry", "--exact", "--test-threads=1"])
        .env(FOLDER_ENV, temp.path())
        .output()
        .unwrap()
        .status;
    assert!(!status.success());

    let doc = recover_session(
        &temp.path().join("session"),
        &mut RecoveryTools {
            detector: &mut Loudness,
            segmenter: SegmenterConfig::default(),
            ids: &CountingIds::starting_at(1_000),
            clock: &FixedClock,
        },
    )
    .unwrap()
    .unwrap();
    let mut bench = Bench::resume(temp, doc, FakeRecognizer::default());
    assert!(matches!(bench.wait_ready(), ExportStatus::Saved { .. }));
    let markdown = bench.markdown();
    assert!(markdown.contains("落ちる直前の編集"), "{markdown}");
    assert!(
        markdown.contains("音量6000"),
        "区切る前に落ちた音も文字になる：{markdown}"
    );
    assert_eq!(file_names(&bench.saved_folder()), ["議事録.md", "音声.wav"]);
    bench.session.shutdown();
}
