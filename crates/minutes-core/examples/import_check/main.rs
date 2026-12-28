//! 音声ファイルの取り込みを、本物のモデルで録音経路と比べる道具（T-72 の実測）。画面は使わない。
//!
//! 使い方：
//!   import_check --out フォルダ --model モデル [--speaker speaker.onnx] [--record 見本.wav] [--live 見本.wav] ファイル…
//!
//! `--record` の WAV は、マイクの代わりに流して録音する（録音と同じ道を通る）。ほかのファイルは取り込む。
//! `--live` の WAV は、ファイルを取り込んだ直後（文字にしている最中）に、60秒だけ本物と同じ速さで録音し、
//! 行が終わってから文字が出るまでの遅れを測る。
//! 終わったら `フォルダ/結果.json` に、1件ごとの時間と行（時刻と文字）を書く。
//!
//! 約束：
//!   - 入力のファイルは読むだけで、変えない。`フォルダ` は新しく作る物に限る
//!   - 標準出力に、文字起こしの本文を出さない（件数・長さ・時間だけ）
//!   - 書き出し先がクラウド同期の中なら断る

use std::collections::VecDeque;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use minutes_core::actor::ActorPorts;
use minutes_core::domain::session::SessionState;
use minutes_core::domain::view::{SessionView, SpeakerProgress};
use minutes_core::engine::catalog::{ModelVariant, KNOWN_MODELS, SPEAKER_MODEL, TEXT_MODEL};
use minutes_core::engine::haas::HaasRecognizer;
use minutes_core::ports::{Clock, CoreEvent, EventSink, IdSource};
use minutes_core::recording::mic::{MicError, MicInfo, MicInput, MicPiece, Microphones};
use minutes_core::recording::recorder::RecorderTimings;
use minutes_core::service::{
    FetchError, MinutesService, RecordingRequest, ServiceConfig, ServicePorts,
};
use minutes_core::speech::detector::EarshotDetector;
use minutes_core::speech::resample::to_f32;
use minutes_core::store::audio::WavSource;
use minutes_core::store::save_root::find_sync_service;
use minutes_speaker::{SpeakerModel, VoiceMemory};
use serde_json::{json, Value};

type AnyResult<T> = Result<T, Box<dyn Error>>;

struct SystemClock;
impl Clock for SystemClock {
    fn now_rfc3339(&self) -> String {
        chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
    }
}

struct Ulids;
impl IdSource for Ulids {
    fn next_id(&self) -> String {
        ulid::Ulid::generate().to_string()
    }
}

struct Alerts;
impl EventSink for Alerts {
    fn emit(&self, event: CoreEvent) {
        if let CoreEvent::Alert { code, message, .. } = event {
            println!("知らせ {code}：{message}");
        }
    }
}

/// WAV の音を、その WAV の周波数のまま届けるマイク。待たせず、0.1秒ずつ渡す
#[derive(Clone, Default)]
struct WavMic(Arc<Mutex<VecDeque<Vec<f32>>>>, Arc<AtomicU32>);
impl Microphones for WavMic {
    fn list(&self) -> Result<Vec<MicInfo>, MicError> {
        Ok(vec![MicInfo {
            id: "wav".into(),
            name: "WAV".into(),
            is_default: true,
        }])
    }
    fn open(&self, _: &str) -> Result<Box<dyn MicInput>, MicError> {
        Ok(Box::new(self.clone()))
    }
    fn keep_awake(&self, _: bool) {}
}
impl MicInput for WavMic {
    fn sample_rate(&self) -> u32 {
        self.1.load(Ordering::Relaxed)
    }
    fn read(&mut self) -> Result<Option<MicPiece>, MicError> {
        Ok(self.0.lock().unwrap().pop_front().map(MicPiece::Audio))
    }
    fn stop(&mut self) {}
}

struct Options {
    out: PathBuf,
    model: PathBuf,
    speaker: Option<PathBuf>,
    record: Option<PathBuf>,
    live: Option<PathBuf>,
    files: Vec<PathBuf>,
}

fn options() -> AnyResult<Options> {
    let (mut out, mut model, mut speaker) = (None, None, None);
    let (mut record, mut live) = (None, None);
    let mut files = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let place = match arg.as_str() {
            "--out" => &mut out,
            "--model" => &mut model,
            "--speaker" => &mut speaker,
            "--record" => &mut record,
            "--live" => &mut live,
            _ => {
                files.push(PathBuf::from(arg));
                continue;
            }
        };
        *place = Some(PathBuf::from(
            args.next().ok_or("名前の後に値を付けてください")?,
        ));
    }
    let out = std::path::absolute(out.ok_or("--out を指定してください")?)?;
    if let Some(service) = find_sync_service(&out) {
        return Err(format!("書き出し先が{service}と同期しています").into());
    }
    Ok(Options {
        out,
        model: model.ok_or("--model を指定してください")?,
        speaker,
        record,
        live,
        files,
    })
}

fn open_service(options: &Options, mic: &WavMic) -> AnyResult<MinutesService> {
    let data = options.out.join("data");
    std::fs::create_dir_all(options.out.join("saved"))?;
    std::fs::create_dir_all(data.join("models"))?;
    if let Some(speaker) = &options.speaker {
        std::fs::copy(speaker, data.join("models").join(SPEAKER_MODEL.file_name))?;
    }
    let config = ServiceConfig {
        data_folder: data,
        user_folder: None,
        app_version: "import-check".into(),
        known_models: KNOWN_MODELS,
        speaker_model: SPEAKER_MODEL,
        text_model: TEXT_MODEL,
        timings: RecorderTimings::default(),
    };
    let service = MinutesService::open(
        config,
        ServicePorts {
            actor: ActorPorts {
                clock: Arc::new(SystemClock),
                ids: Arc::new(Ulids),
                events: Arc::new(Alerts),
            },
            mics: Arc::new(mic.clone()),
            load_recognizer: Box::new(|path, model| {
                let variant = model.variant.as_str();
                let recognizer = HaasRecognizer::load_verified(path, variant, model.sha256)?;
                Ok(Box::new(recognizer))
            }),
            load_speaker: Arc::new(|path| {
                let model = SpeakerModel::load(path).map_err(|e| e.to_string())?;
                Ok(Box::new(VoiceMemory::new(model)))
            }),
            load_text: Arc::new(|_, _| Err("この道具では使いません。".into())),
            new_detector: Box::new(|| Box::new(EarshotDetector::default())),
            fetch_model: Box::new(|_, _, _, _| {
                Err(FetchError::Failed("この道具は通信しません".into()))
            }),
        },
    )
    .map_err(|e| e.to_string())?;
    service
        .import_model(ModelVariant::Ternary, &options.model)
        .map_err(|e| e.message)?;
    let root = service
        .use_save_root(&options.out.join("saved"))
        .map_err(|e| e.message)?;
    if !root.accepted {
        return Err("書き出し先を使えません".into());
    }
    Ok(service)
}

/// 仕上げと話者の整理が済むまで待つ
fn wait_done(service: &MinutesService, id: &str, has_speaker: bool) -> AnyResult<SessionView> {
    loop {
        let view = service.session_view(id).map_err(|e| e.message)?;
        let is_settled = !has_speaker || view.speaker_progress == SpeakerProgress::Settled;
        if view.summary.state == SessionState::Ready && is_settled {
            return Ok(view);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// WAV を、マイクから届く形（1ch、0.1秒ずつ）にして、周波数をマイクに教える
fn mic_pieces(mic: &WavMic, path: &Path) -> AnyResult<VecDeque<Vec<f32>>> {
    let mut wav = WavSource::open(path)?;
    mic.1.store(wav.sample_rate(), Ordering::Relaxed);
    let channels = usize::from(wav.channels());
    let mut pieces = VecDeque::new();
    loop {
        let raw = to_f32(&wav.read_frames(wav.sample_rate() as usize / 10)?);
        if raw.is_empty() {
            return Ok(pieces);
        }
        let frames = raw.chunks_exact(channels);
        pieces.push_back(
            frames
                .map(|f| f.iter().sum::<f32>() / channels as f32)
                .collect(),
        );
    }
}

fn start(service: &MinutesService) -> AnyResult<String> {
    let request = RecordingRequest {
        title: "録音".into(),
        course_name: None,
        device_id: None,
    };
    let started = service.start_recording(&request).map_err(|e| e.message)?;
    Ok(started.summary.id)
}

/// 本物と同じ速さで60秒流し、行の終わりから文字が出るまでの遅れを測る
fn measure_live(service: &MinutesService, mic: &WavMic, path: &Path) -> AnyResult<()> {
    const LENGTH: Duration = Duration::from_secs(60);
    let mut pieces = mic_pieces(mic, path)?;
    let opening = Instant::now();
    let id = start(service)?;
    println!("録音の開始：{:.2} 秒", opening.elapsed().as_secs_f64());
    let started = Instant::now();
    let (mut sent, mut delays, mut shown) = (0, Vec::new(), 0);
    // 話し終わりの行が出るのを、10秒まで待つ
    while started.elapsed() < LENGTH + Duration::from_secs(10) {
        while sent < 600 && started.elapsed() >= Duration::from_millis(100) * sent {
            mic.0.lock().unwrap().extend(pieces.pop_front());
            sent += 1;
        }
        let view = service.session_view(&id).map_err(|e| e.message)?;
        let done = view.segments.iter().take_while(|s| s.text.is_some());
        let ends: Vec<u64> = done.map(|s| s.end_ms).collect();
        for end in ends.iter().skip(shown) {
            delays.push(started.elapsed().as_secs_f64() - *end as f64 / 1000.0);
        }
        shown = ends.len();
        std::thread::sleep(Duration::from_millis(20));
    }
    delays.sort_by(f64::total_cmp);
    println!(
        "録音中の遅れ：{} 行、中央 {:.2} 秒、最大 {:.2} 秒",
        delays.len(),
        delays[delays.len() / 2],
        delays[delays.len() - 1]
    );
    service.stop_recording(&id).map_err(|e| e.message)?;
    Ok(())
}

fn record(service: &MinutesService, mic: &WavMic, path: &Path) -> AnyResult<String> {
    *mic.0.lock().unwrap() = mic_pieces(mic, path)?;
    let id = start(service)?;
    while !mic.0.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(20));
    }
    service.stop_recording(&id).map_err(|e| e.message)?;
    Ok(id)
}

fn report(name: &str, view: &SessionView, ready: f64, total: f64) -> Value {
    let lines = view.segments.iter().map(|s| {
        let speaker = s.speaker.as_ref().map(|who| who.label.clone());
        json!([s.start_ms, s.end_ms, s.text, speaker])
    });
    println!(
        "{name}：長さ {:.1} 秒、{} 行、写して区切るまで {ready:.2} 秒、全部で {total:.1} 秒",
        view.summary.duration_ms as f64 / 1000.0,
        view.segments.len()
    );
    json!({
        "name": name,
        "id": view.summary.id,
        "duration_ms": view.summary.duration_ms,
        "ready_seconds": ready,
        "total_seconds": total,
        "lines": lines.collect::<Vec<_>>(),
    })
}

fn main() -> AnyResult<()> {
    let options = options()?;
    std::fs::create_dir(&options.out)?;
    let mic = WavMic::default();
    let service = open_service(&options, &mic)?;
    let has_speaker = options.speaker.is_some();
    let mut results = Vec::new();
    if let Some(path) = &options.record {
        let started = Instant::now();
        let id = record(&service, &mic, path)?;
        let stopped = started.elapsed().as_secs_f64();
        let view = wait_done(&service, &id, has_speaker)?;
        let total = started.elapsed().as_secs_f64();
        results.push(report("録音", &view, stopped, total));
    }
    for path in &options.files {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let started = Instant::now();
        let (mut last, mut longest, mut at_full) = (started, Duration::ZERO, None);
        let imported = service
            .import_audio(path, &mut |percent| {
                longest = longest.max(last.elapsed());
                last = Instant::now();
                if percent == 100 {
                    at_full = Some(started.elapsed().as_secs_f64());
                }
            })
            .map_err(|e| format!("{name}：{}", e.message))?
            .ok_or("取りやめになった")?;
        let ready = started.elapsed().as_secs_f64();
        println!(
            "{name}：100% まで {:.2} 秒、進み具合の間は最長 {:.2} 秒",
            at_full.unwrap_or(f64::NAN),
            longest.as_secs_f64()
        );
        if options.live.is_some() {
            continue;
        }
        let view = wait_done(&service, &imported.summary.id, has_speaker)?;
        let total = started.elapsed().as_secs_f64();
        results.push(report(&name, &view, ready, total));
    }
    if let Some(path) = &options.live {
        measure_live(&service, &mic, path)?;
    }
    service.shutdown();
    let text = serde_json::to_string_pretty(&results)?;
    std::fs::write(options.out.join("結果.json"), text)?;
    Ok(())
}
