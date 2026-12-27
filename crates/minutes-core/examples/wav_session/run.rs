//! WAV を録音の代わりに流し、session.json・議事録.md・音声.wav を作る。

use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use minutes_core::actor::{ActorPorts, ActorSettings, SessionActor};
use minutes_core::domain::session::{
    DictionaryEntry, NewSession, Scope, SessionDoc, SessionState, TrackSource,
};
use minutes_core::domain::view::{SegmentStatus, SegmentView};
use minutes_core::domain::{EntryId, SessionId, TrackId, UnknownFields};
use minutes_core::engine::turns::WorkTurns;
use minutes_core::engine::worker::{spawn_recognition_worker, RecognitionThreads};
use minutes_core::engine::{
    Capabilities, EngineInfo, Recognition, RecognitionHints, RecognizeError, Recognizer,
};
use minutes_core::ports::{Clock, CoreEvent, EventSink, IdSource};
use minutes_core::recording::intake::Intake;
use minutes_core::speech::detector::EarshotDetector;
use minutes_core::speech::segmenter::SegmenterConfig;
use serde_json::json;

use crate::readers::Readers;
use crate::support::{
    load_model, peak_memory_mib, save_json, spread, AnyResult, Mono16kSource, Options, SystemClock,
    UlidSource,
};
use crate::texts::TextWork;
use crate::voices::{MemoryLog, VoiceWork};

/// 届いた時刻を付けて、知らせを流す
struct TimedEvents {
    sender: Mutex<Sender<(Instant, CoreEvent)>>,
}
impl EventSink for TimedEvents {
    fn emit(&self, event: CoreEvent) {
        if let Ok(sender) = self.sender.lock() {
            let _ = sender.send((Instant::now(), event));
        }
    }
}

/// 認識1件ごとの（音の長さ, かかった時間, 使えたスレッド数）
type Timings = Arc<Mutex<Vec<(f64, f64, usize)>>>;

/// 認識の時間を記録する包み
struct Timed<R> {
    inner: R,
    timings: Timings,
}
impl<R: Recognizer> Recognizer for Timed<R> {
    fn info(&self) -> EngineInfo {
        self.inner.info()
    }
    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }
    fn recognize(
        &self,
        pcm: &[f32],
        hints: &RecognitionHints,
    ) -> Result<Recognition, RecognizeError> {
        let started = Instant::now();
        let result = self.inner.recognize(pcm, hints);
        if let Ok(mut timings) = self.timings.lock() {
            timings.push((
                pcm.len() as f64 / 16_000.0,
                started.elapsed().as_secs_f64(),
                rayon::current_num_threads(),
            ));
        }
        result
    }
}

/// `--words` の言葉を、辞書の形にする。無ければ空
fn read_words(options: &Options) -> AnyResult<Vec<DictionaryEntry>> {
    if !options.has("words") {
        return Ok(Vec::new());
    }
    let raw: Vec<(String, Vec<String>)> =
        serde_json::from_slice(&std::fs::read(options.path("words")?)?)?;
    raw.into_iter()
        .map(|(surface, readings)| {
            Ok(DictionaryEntry {
                id: EntryId::new(UlidSource.next_id())?,
                surface,
                readings,
                variants: Vec::new(),
                scope: Scope::Global,
                enabled: true,
                for_listening: true,
                created_at: SystemClock.now_rfc3339(),
                unknown: UnknownFields::new(),
            })
        })
        .collect()
}

pub fn run(options: &Options) -> AnyResult<()> {
    let out = options.output_path("out")?;
    let realtime = options.has("realtime");
    let mut source =
        Mono16kSource::open(&options.path("wav")?, options.number_or("seconds", 600)?)?;
    let model_started = Instant::now();
    let recognizer = load_model(&options.path("model")?)?;
    let model_load_ms = model_started.elapsed().as_secs_f64() * 1000.0;
    let engine = recognizer.info();

    let id = UlidSource.next_id();
    let session_folder = out.join("app-data").join("sessions").join(&id);
    let save_root = out.join("saved");
    std::fs::create_dir_all(&session_folder)?;
    std::fs::create_dir_all(&save_root)?;
    let mut doc = SessionDoc::new(NewSession {
        id: SessionId::new(id.clone())?,
        track_id: TrackId::new(UlidSource.next_id())?,
        title: options.text_or("title", "").to_owned(),
        course_id: None,
        created_at: SystemClock.now_rfc3339(),
        source: TrackSource::Microphone {
            device_name: "（試験用のWAV入力）".into(),
        },
    })?;

    let words = read_words(options)?;
    doc.use_dictionary(&words, SystemClock.now_rfc3339());

    let (sender, events) = mpsc::channel();
    let session = SessionActor::start(
        doc,
        ActorSettings {
            session_folder: session_folder.clone(),
            save_root: Some(save_root),
            course_name: None,
            app_version: env!("CARGO_PKG_VERSION").into(),
        },
        ActorPorts {
            clock: Arc::new(SystemClock),
            ids: Arc::new(UlidSource),
            events: Arc::new(TimedEvents {
                sender: Mutex::new(sender),
            }),
        },
    )?;
    session.handle().listen_for_dictionary(!words.is_empty());
    let timings = Timings::default();
    let threads = RecognitionThreads::recommended(std::thread::available_parallelism()?.get());
    let worker = spawn_recognition_worker(
        session.handle().clone(),
        Box::new(Timed {
            inner: recognizer,
            timings: timings.clone(),
        }),
        threads,
    )?;

    // アプリと同じく、裏の計算は1枚の札を分け合い、録音中はこの録音の係だけが使える
    let turns = Arc::<WorkTurns>::default();
    turns.set_recording(Some(&id));
    let voice_work = if options.has("speaker") {
        Some(VoiceWork::start(
            options.path("speaker")?,
            &id,
            session.handle().clone(),
            turns.clone(),
        )?)
    } else {
        None
    };
    let text_work = if options.has("text-model") {
        Some(TextWork::start(
            options.path("text-model")?,
            options.path("text-words")?,
            &id,
            session.handle().clone(),
            turns.clone(),
        )?)
    } else {
        None
    };

    let readers = if options.has("ai-reader") {
        Some(Readers::start(
            &options.path("ai-reader")?,
            session.handle().clone(),
        )?)
    } else {
        None
    };

    let memory = MemoryLog::start()?;
    let started = Instant::now();
    let mut intake = Intake::start(
        &session_folder,
        Box::new(EarshotDetector::default()),
        SegmenterConfig::default(),
        session.handle().clone(),
    )?;
    let mut fed = 0u64;
    while let Some(chunk) = source.next_chunk()? {
        fed += chunk.len() as u64;
        if realtime {
            // その音が「話し終わる」時刻まで待ってから渡す
            let due = started + Duration::from_secs_f64(fed as f64 / 16_000.0);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        intake.push(&chunk)?;
    }
    let end = intake.close_span();
    if let Some(error) = end.error {
        return Err(error.into());
    }
    let recorded = end.recorded;
    let intake_ms = started.elapsed().as_secs_f64() * 1000.0;
    let live_windows = voice_work.as_ref().map_or(0, VoiceWork::windows_so_far);
    let texts_while_recording = text_work.as_ref().map_or(0, TextWork::read_so_far);
    let memory = memory.finish();
    let readers = readers.map(Readers::finish).transpose()?;
    session.handle().stop(recorded)?;
    turns.set_recording(None);

    let mut texts: Vec<(Instant, SegmentView)> = Vec::new();
    let mut late_notices = 0;
    let mut alerts = Vec::new();
    loop {
        let (at, event) = events.recv()?;
        match event {
            // 話者の番号が付くと、同じ行がもう一度届く。文字が出たのは最初の1回
            CoreEvent::SegmentUpserted { segment, .. }
                if segment.status == SegmentStatus::Done
                    && texts.iter().all(|(_, shown)| shown.id != segment.id) =>
            {
                texts.push((at, segment));
            }
            CoreEvent::SessionUpdated { summary, .. } if summary.state == SessionState::Ready => {
                break
            }
            CoreEvent::RecognitionBacklog { .. } => late_notices += 1,
            CoreEvent::Alert { code, .. } => alerts.push(code),
            _ => {}
        }
    }
    let total_ms = started.elapsed().as_secs_f64() * 1000.0;
    let voices = voice_work
        .map(|work| work.finish(live_windows))
        .transpose()?;
    let highlights = text_work
        .map(|work| work.finish(texts_while_recording))
        .transpose()?;
    let view = session.handle().view()?;
    session.shutdown();
    let _ = worker.join();

    let audio_seconds = recorded as f64 / 16_000.0;
    let timings = timings
        .lock()
        .map_err(|_| "計測の記録が壊れました")?
        .clone();
    let recognized_seconds: f64 = timings.iter().map(|t| t.0).sum();
    let recognition_seconds: f64 = timings.iter().map(|t| t.1).sum();
    let since = |at: Instant, ms: u64| (at - started).as_secs_f64() - ms as f64 / 1000.0;
    let count =
        |test: &dyn Fn(&SegmentView) -> bool| view.segments.iter().filter(|s| test(s)).count();
    let lengths: Vec<f64> = view
        .segments
        .iter()
        .map(|s| (s.end_ms - s.start_ms) as f64 / 1000.0)
        .collect();
    let result = json!({
        "mode": if realtime { "realtime" } else { "max-speed" },
        "model": { "variant": engine.variant, "sha256": engine.model_sha256, "loadAndHashMs": model_load_ms.round() },
        "threads": { "live": threads.live, "catchUp": threads.catch_up },
        "audioSeconds": audio_seconds,
        "totalMs": total_ms.round(),
        "intakeMs": intake_ms.round(),
        "timesRealtimeOverall": audio_seconds / (total_ms / 1000.0),
        "recognition": {
            "audioSeconds": recognized_seconds,
            "ms": (recognition_seconds * 1000.0).round(),
            "timesRealtime": recognized_seconds / recognition_seconds,
        },
        "segments": {
            "count": view.segments.len(),
            "done": count(&|s| s.status == SegmentStatus::Done),
            "empty": count(&|s| s.status == SegmentStatus::Empty),
            "failed": count(&|s| s.status == SegmentStatus::Failed),
            "forced": count(&|s| s.cut == minutes_core::domain::segment::CutReason::Forced),
            "lengthSeconds": spread(&lengths),
        },
        // 語彙ブースト：渡した言葉の数と、もとの聞き取りから変わった行の数
        "words": words.len(),
        "linesChangedByWords": count(&|s| s.plain_text.is_some()),
        "textCharacters": texts.iter().map(|(_, s)| s.text.as_deref().unwrap_or("").chars().count()).sum::<usize>(),
        // 実時間で流した時だけ意味がある：区切りの終わり（余白0.3秒を含む）から文字が出るまで
        "secondsFromLineEndToText": if realtime { spread(&texts.iter().map(|(at, s)| since(*at, s.end_ms)).collect::<Vec<_>>()) } else { json!(null) },
        "secondsFromLineStartToText": if realtime { spread(&texts.iter().map(|(at, s)| since(*at, s.start_ms)).collect::<Vec<_>>()) } else { json!(null) },
        "secondsFromLineEndToTextEach": if realtime { json!(texts.iter().map(|(at, s)| (s.start_ms, (since(*at, s.end_ms) * 100.0).round() / 100.0)).collect::<Vec<_>>()) } else { json!(null) },
        "voices": voices,
        "aiReader": readers,
        "highlights": highlights,
        "memoryMibEveryMinute": memory,
        "lateNotices": late_notices,
        "alerts": alerts,
        "exportStatus": view.summary.export_status,
        "peakMemoryMib": peak_memory_mib().round(),
        "sessionFolder": session_folder,
    });
    save_json(&out.join("run.json"), &result)
}
