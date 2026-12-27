//! T-48：話者係が行を受け取った後で書き出しが済み、作業用の音声が消えても、整理が最後まで終わること。
//!
//! PC が混むと、話者係は行を受け取ってから読むまでに待たされる。ここでは計算の札（`WorkTurns`）を
//! ほかの録音に渡して、その順番を必ず作る。時間の偶然には頼らない。

mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use common::recording::{
    event_channel, speaker_of, Loudness, LoudnessRecognizer, LoudnessVoices, WAIT,
};
use common::{file_names, new_doc, CountingIds, FixedClock, TempFolder};
use minutes_core::actor::{
    ActorPorts, ActorSettings, OnConflict, RunningSession, SessionActor, SPEAKERS_UNAVAILABLE_CODE,
};
use minutes_core::domain::session::SessionState;
use minutes_core::domain::view::{ExportStatus, SessionView, SpeakerProgress};
use minutes_core::engine::turns::WorkTurns;
use minutes_core::engine::voices::spawn_voice_worker;
use minutes_core::engine::worker::{spawn_recognition_worker, RecognitionThreads};
use minutes_core::ports::CoreEvent;
use minutes_core::recording::intake::Intake;
use minutes_core::speech::segmenter::SegmenterConfig;

const SECOND: usize = 16_000;
const ID: &str = "この録音";

/// 書き手1人・認識係・話者係だけの台。計算の札は試験が握る
struct Bench {
    temp: TempFolder,
    events: Receiver<CoreEvent>,
    session: RunningSession,
    turns: Arc<WorkTurns>,
    voices: Arc<AtomicUsize>,
    voice_worker: JoinHandle<()>,
}

impl Bench {
    /// 話者係の用意が済み、行を待つ所まで進めてから返す
    fn start(name: &str, can_save: bool) -> Self {
        let temp = TempFolder::new(name);
        fs::create_dir(temp.path().join("session")).unwrap();
        fs::create_dir(temp.path().join("saved")).unwrap();
        let (sink, events) = event_channel();
        let session = SessionActor::start(
            new_doc("試験"),
            ActorSettings {
                session_folder: temp.path().join("session"),
                save_root: can_save.then(|| temp.path().join("saved")),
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
        let handle = session.handle().clone();
        let threads = RecognitionThreads {
            live: 1,
            catch_up: 1,
        };
        spawn_recognition_worker(
            handle.clone(),
            Box::<LoudnessRecognizer>::default(),
            threads,
        )
        .unwrap();
        let (turns, voices) = (Arc::<WorkTurns>::default(), Arc::<AtomicUsize>::default());
        handle.begin_voices("試験").unwrap();
        let (tell_ready, ready) = mpsc::channel();
        let alive = voices.clone();
        let voice_worker = spawn_voice_worker(
            handle,
            ID.into(),
            Box::new(move || {
                tell_ready.send(()).unwrap();
                Ok(Box::new(LoudnessVoices::counted_by(alive)))
            }),
            Box::new(Loudness),
            turns.clone(),
        )
        .unwrap();
        ready.recv_timeout(WAIT).unwrap();
        Self {
            temp,
            events,
            session,
            turns,
            voices,
            voice_worker,
        }
    }

    /// 2人が5行ずつ交互に話して止まる。話者係は、1行目を受け取ったまま計算の順番を待っている
    fn record_while_the_voice_worker_waits(&self) {
        self.turns.set_recording(Some("ほかの録音"));
        let mut intake = Intake::start(
            &self.session_folder(),
            Box::new(Loudness),
            SegmenterConfig::default(),
            self.session.handle().clone(),
        )
        .unwrap();
        let mut hear = |loudness: i16, seconds: usize| {
            for chunk in vec![loudness; seconds * SECOND].chunks(1_000) {
                intake.push(chunk).unwrap();
            }
        };
        hear(0, 1);
        hear(3_000, 6);
        hear(0, 2);
        self.wait("1行目の文字が出ない", |view| {
            view.segments
                .first()
                .is_some_and(|line| line.text.is_some())
        });
        // 1行目が話者係に渡るのを待つ。渡る前に止めても、試験が甘くなるだけで、落ちはしない
        std::thread::sleep(Duration::from_millis(200));
        for loudness in [5_000, 3_000].repeat(5).into_iter().take(9) {
            hear(loudness, 6);
            hear(0, 2);
        }
        let end = intake.close_span();
        assert!(end.error.is_none(), "{:?}", end.error);
        self.session.handle().stop(end.recorded).unwrap();
    }

    fn session_folder(&self) -> PathBuf {
        self.temp.path().join("session")
    }

    fn has_working_audio(&self) -> bool {
        self.session_folder().join("audio.pcm").exists()
    }

    fn wait(&self, problem: &str, is_enough: impl Fn(&SessionView) -> bool) -> SessionView {
        let limit = Instant::now() + WAIT;
        loop {
            let view = self.session.handle().view().unwrap();
            if is_enough(&view) {
                return view;
            }
            let progress = view.speaker_progress;
            assert!(Instant::now() < limit, "{problem}（話者は {progress:?}）");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn wait_saved(&self) -> PathBuf {
        let is_saved =
            |view: &SessionView| matches!(view.summary.export_status, ExportStatus::Saved { .. });
        self.wait("書き出しが済まない", is_saved);
        self.session.handle().saved_place().unwrap().folder.unwrap()
    }

    /// 話者係へ順番を返し、番号が画面と議事録.md の両方に、全部の行ぶん出ることを確かめる
    fn numbers_reach_the_screen_and_the_file(self) {
        self.turns.set_recording(None);
        let view = self.wait("話者の整理が終わらない", |view| {
            view.speaker_progress == SpeakerProgress::Settled
        });
        let labels: Vec<_> = view.segments.iter().map(speaker_of).collect();
        assert_eq!(labels, [Some("話者1"), Some("話者2")].repeat(5));
        let folder = self.wait_saved();
        assert_eq!(file_names(&folder), ["議事録.md", "音声.wav"]);
        let text = fs::read_to_string(folder.join("議事録.md")).unwrap();
        assert_eq!(text.matches("　**話者1**：音量3000\n").count(), 5);
        assert_eq!(text.matches("　**話者2**：音量5000\n").count(), 5);
        assert_eq!(self.stop_notices(), 0);
        assert!(!self.has_working_audio(), "作業用の音声が残っている");
        self.voice_worker.join().unwrap();
        assert_eq!(self.voices.load(Ordering::SeqCst), 0);
        self.session.shutdown();
    }

    /// 「話者を分けられない」と知らせた回数
    fn stop_notices(&self) -> usize {
        let is_notice = |event: &CoreEvent| matches!(event, CoreEvent::Alert { code, .. } if code == SPEAKERS_UNAVAILABLE_CODE);
        self.events.try_iter().filter(is_notice).count()
    }
}

/// 止めた後の仕上げで、音声の置き場所が替わる時
#[test]
fn t48_the_audio_moves_while_a_line_is_waiting() {
    let bench = Bench::start("t48-stop", true);
    bench.record_while_the_voice_worker_waits();
    bench.wait_saved();
    // 話者の整理を待たずに保存が済み、作業用の音声ももう無い
    assert!(!bench.has_working_audio());
    assert_eq!(bench.voices.load(Ordering::SeqCst), 0);
    bench.numbers_reach_the_screen_and_the_file();
}

/// 一度書き出しに失敗し、人が書き出し直した時
#[test]
fn t48_the_audio_moves_when_a_person_exports_again() {
    let bench = Bench::start("t48-again", false);
    bench.record_while_the_voice_worker_waits();
    bench.wait("仕上げが終わらない", |view| {
        view.summary.state == SessionState::Ready
    });
    assert!(bench.has_working_audio(), "書き出せないうちは消さない");
    let saved = bench.temp.path().join("saved");
    let status = bench.session.handle().export(OnConflict::Ask, Some(saved));
    assert!(
        matches!(status, Ok(ExportStatus::Saved { .. })),
        "{status:?}"
    );
    assert!(!bench.has_working_audio());
    bench.numbers_reach_the_screen_and_the_file();
}

/// 音声が本当に無くなった時は、1回だけ知らせて話者だけを休む。文字と保存はそのまま
#[test]
fn t48_a_lost_recording_is_told_once() {
    let bench = Bench::start("t48-lost", true);
    bench.record_while_the_voice_worker_waits();
    let folder = bench.wait_saved();
    fs::remove_file(folder.join("音声.wav")).unwrap();
    bench.turns.set_recording(None);
    let view = bench.wait("話者係が帰らない", |view| {
        view.speaker_progress == SpeakerProgress::Paused
    });
    assert!(view.segments.iter().all(|line| line.text.is_some()));
    assert_eq!(bench.stop_notices(), 1);
    bench.voice_worker.join().unwrap();
    bench.session.shutdown();
}

/// 順番を待つ間に議事録が閉じられたら、何も知らせずに帰る
#[test]
fn t48_closing_while_a_line_is_waiting_is_quiet() {
    let bench = Bench::start("t48-close", true);
    bench.record_while_the_voice_worker_waits();
    bench.wait_saved();
    bench.session.shutdown();
    bench.turns.set_recording(None);
    bench.voice_worker.join().unwrap();
    assert_eq!(bench.voices.load(Ordering::SeqCst), 0);
    let is_alert = |event: &CoreEvent| matches!(event, CoreEvent::Alert { .. });
    assert_eq!(bench.events.try_iter().filter(is_alert).count(), 0);
}
