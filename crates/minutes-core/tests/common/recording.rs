//! 録音のテストで使う身代わり：マイク・認識・知らせの受け取り。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use minutes_contract::{
    HeardVoice, SpeakerEngine, TextEncoder, TextUnusable, VoiceUnusable, VOICE_WINDOW_SAMPLES,
};
use minutes_core::actor::ActorPorts;
use minutes_core::domain::segment::VocabularyStamp;
use minutes_core::domain::session::{SessionDoc, SessionState};
use minutes_core::domain::view::{
    ExportStatus, SegmentView, SessionSummary, SessionView, SpeakerProgress, TextProgress,
};
use minutes_core::domain::UnknownFields;
use minutes_core::engine::catalog::{KnownFile, KnownModel, ModelVariant};
use minutes_core::engine::{
    Capabilities, EngineInfo, Recognition, RecognitionHints, RecognizeError, Recognizer,
    VocabularyUse,
};
use minutes_core::ports::{CoreEvent, EventSink};
use minutes_core::recording::mic::{MicError, MicInfo, MicInput, MicPiece, Microphones};
use minutes_core::recording::recorder::RecorderTimings;
use minutes_core::service::{
    FetchError, MinutesService, RecordingRequest, ServiceConfig, ServicePorts,
};
use minutes_core::speech::detector::SpeechDetector;
use minutes_core::store::session_repo::SessionRepo;
use minutes_core::store::settings::AiPeerKind;
use serde_json::{json, Value};

use super::{CountingIds, FixedClock, TempFolder};

pub const WAIT: Duration = Duration::from_secs(20);

/// 音の大きさだけで話し声とみなす
pub struct Loudness;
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

pub fn fake_engine() -> EngineInfo {
    EngineInfo {
        name: "fake".into(),
        variant: "fake".into(),
        model_sha256: "0".repeat(64),
    }
}

/// 音の一番大きな値を文字にする。
///   - 大きさ9000は、読み込んでから最初の2回だけ失敗する（1回目の聞き取りは「失敗」で終わる）
///   - 環境変数 `MINUTES_TEST_SLOW_MS` があれば、1件ごとにその時間だけかかる
///   - 単語帳に、ふつうの結果で始まる表記（例：音量5000番）があれば、その表記に聞こえる
///   - 単語帳に `BROKEN_LIST` があれば単語帳を使えず、`CRASHING_LIST` があれば必ず失敗する
#[derive(Default)]
pub struct LoudnessRecognizer {
    failures: AtomicU32,
}
pub const BROKEN_LIST: &str = "壊れた単語帳";
pub const CRASHING_LIST: &str = "落ちる単語帳";
impl Recognizer for LoudnessRecognizer {
    fn info(&self) -> EngineInfo {
        fake_engine()
    }
    fn capabilities(&self) -> Capabilities {
        let mut capabilities = Capabilities::default();
        capabilities.vocabulary = true;
        capabilities
    }
    fn recognize(
        &self,
        pcm: &[f32],
        hints: &RecognitionHints,
    ) -> Result<Recognition, RecognizeError> {
        if let Ok(ms) = std::env::var("MINUTES_TEST_SLOW_MS") {
            std::thread::sleep(Duration::from_millis(ms.parse().unwrap()));
        }
        let text = loudness_text(pcm);
        if text == "音量9000" && self.failures.fetch_add(1, Ordering::Relaxed) < 2 {
            return Err(RecognizeError::Crashed);
        }
        let mut recognition = Recognition::new(&text, 1.0);
        let Some(list) = &hints.vocabulary else {
            return Ok(recognition);
        };
        let has = |surface: &str| list.words().iter().any(|w| w.surface == surface);
        if has(CRASHING_LIST) {
            return Err(RecognizeError::Crashed);
        }
        if has(BROKEN_LIST) {
            recognition.vocabulary = VocabularyUse::Unavailable("試験".into());
            return Ok(recognition);
        }
        let mut words = list.words().iter().map(|w| w.surface.as_str());
        let heard = words.find(|surface| !text.is_empty() && surface.starts_with(&text));
        let stamp = VocabularyStamp {
            sha256: list.sha256().into(),
            word_count: list.words().len(),
            unknown: UnknownFields::new(),
        };
        Ok(Recognition::with_vocabulary(
            heard.unwrap_or(&text),
            &text,
            stamp,
            1.0,
        ))
    }
}

pub fn loudness_text(pcm: &[f32]) -> String {
    let loudest = pcm.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    format!("音量{}", (loudest * 32_768.0).round() as i32)
}

/// 16bit の値を、マイクから届く形にする
pub fn mic_audio(loudness: i16, samples: usize) -> MicPiece {
    MicPiece::Audio(vec![f32::from(loudness) / 32_768.0; samples])
}

/// 行に出ている話者
pub fn speaker_of(line: &SegmentView) -> Option<&str> {
    line.speaker.as_ref().map(|speaker| speaker.label.as_str())
}

// ---- 身代わりの声の係 ----

/// 声の特徴のふりをした目印。どのファイルにも、どの知らせにも、出てきてはいけない（T-27・T-28）
pub const VOICE_MARK: [f32; 3] = [0.273_190_5, -0.618_422_1, 0.914_037_7];

/// 音の大きさを2,000で割った商を「誰の声か」とみなす。1,999以下の大きさでは、声の特徴を作れない。
///   - 環境変数 `MINUTES_TEST_SLOW_VOICE_MS` があれば、1件ごとにその時間だけかかる
pub struct LoudnessVoices {
    voices: Vec<(i32, [f32; 3])>,
    /// 今メモリにある声の特徴の数。台ごとに数える
    alive: Arc<AtomicUsize>,
}
impl LoudnessVoices {
    pub fn counted_by(alive: Arc<AtomicUsize>) -> Self {
        Self {
            voices: Vec::new(),
            alive,
        }
    }
}
impl SpeakerEngine for LoudnessVoices {
    fn remember(&mut self, window: &[f32; VOICE_WINDOW_SAMPLES]) -> Result<(), VoiceUnusable> {
        if let Ok(ms) = std::env::var("MINUTES_TEST_SLOW_VOICE_MS") {
            std::thread::sleep(Duration::from_millis(ms.parse().unwrap()));
        }
        let loudest = window.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let who = (loudest * 32_768.0).round() as i32 / 2_000;
        if who == 0 {
            return Err(VoiceUnusable);
        }
        self.voices.push((who, VOICE_MARK));
        self.alive.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn group(&self) -> Vec<HeardVoice> {
        let mut seen: Vec<i32> = Vec::new();
        for (who, _) in &self.voices {
            if !seen.contains(who) {
                seen.push(*who);
            }
        }
        let count = |who: i32| self.voices.iter().filter(|(w, _)| *w == who).count();
        let answer = |(who, _): &(i32, [f32; 3])| HeardVoice {
            group: seen.iter().position(|s| s == who).unwrap(),
            is_close: count(*who) > 1,
        };
        self.voices.iter().map(answer).collect()
    }
}
impl Drop for LoudnessVoices {
    fn drop(&mut self) {
        self.alive.fetch_sub(self.voices.len(), Ordering::SeqCst);
    }
}

/// 「aaaa」という中身の、試験用の話者モデル
pub const FAKE_SPEAKER_MODEL: KnownFile = KnownFile {
    file_name: "fake-speaker.onnx",
    bytes: 4,
    sha256: "61be55a8e2f6b4e172338bddf184d6dbee29c98853e0a0485ecee7f27b9af0b4",
};

/// 目印が、数字の並びとしても文字としても入っていないこと
pub fn assert_no_voice_mark(what: &str, bytes: &[u8]) {
    for value in VOICE_MARK {
        let forms = [
            value.to_le_bytes().to_vec(),
            value.to_string().into_bytes(),
            f64::from(value).to_string().into_bytes(),
        ];
        for form in forms {
            let found = bytes.windows(form.len()).any(|part| part == form);
            assert!(!found, "{what} に声の特徴がある");
        }
    }
}

/// フォルダの下の全部のファイルを調べる。調べた数を返す
pub fn assert_no_voice_mark_in_files(folder: &Path) -> usize {
    let mut count = 0;
    for entry in std::fs::read_dir(folder).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            count += assert_no_voice_mark_in_files(&path);
        } else if let Ok(bytes) = std::fs::read(&path) {
            assert_no_voice_mark(&path.display().to_string(), &bytes);
            count += 1;
        }
    }
    count
}

// ---- 身代わりの、文を読む係 ----

/// 「aaaa」という中身の、試験用の文を読むモデル
pub const FAKE_TEXT_MODEL: [KnownFile; 2] = [
    KnownFile {
        file_name: "fake-text.safetensors",
        ..FAKE_SPEAKER_MODEL
    },
    KnownFile {
        file_name: "fake-text.tokenizer.json",
        ..FAKE_SPEAKER_MODEL
    },
];

/// 文を読んだ記録。台ごとに数える
#[derive(Default)]
pub struct TextLog {
    /// 読んだ文。読んだ順
    pub read: Mutex<Vec<String>>,
    /// 今メモリにあるモデルの数
    pub alive: AtomicUsize,
    /// 1文にかかる時間（ミリ秒）
    pub slow_ms: AtomicU32,
}

/// 文の1文字目を向きにした列を返す
struct FirstLetterReader(Arc<TextLog>);
impl TextEncoder for FirstLetterReader {
    fn encode(&mut self, sentence: &str) -> Result<Vec<f32>, TextUnusable> {
        std::thread::sleep(Duration::from_millis(
            self.0.slow_ms.load(Ordering::SeqCst).into(),
        ));
        self.0.read.lock().unwrap().push(sentence.to_owned());
        let first = sentence.chars().next().ok_or(TextUnusable)? as u32;
        let count = sentence.chars().count() as f32;
        Ok(vec![(first % 7) as f32, (first % 11) as f32, count % 5.0])
    }
}
impl Drop for FirstLetterReader {
    fn drop(&mut self) {
        self.0.alive.fetch_sub(1, Ordering::SeqCst);
    }
}

// ---- つないだ AI ----

/// 試験の合い札
pub const PASS: &str = "pass-himitsu-0123456789";

// ---- 身代わりのマイク ----

#[derive(Default)]
struct Desk {
    /// つながっているマイク。先頭が Windows の既定
    connected: Vec<String>,
    /// 開いたマイクに届く音。抜くと空になる
    waiting: VecDeque<MicPiece>,
    /// 開くのに成功した順
    opened: Vec<String>,
    /// 次の read で、この長さだけ固まる（PC が眠った代わり）
    freeze: Option<Duration>,
    awake: bool,
}

/// 16kHz・1ch のマイクが並んだ机。抜き差しできる
#[derive(Clone, Default)]
pub struct FakeMics(Arc<Mutex<Desk>>);

impl FakeMics {
    pub fn with(ids: &[&str]) -> Self {
        let mics = Self::default();
        for id in ids {
            mics.plug(id);
        }
        mics
    }
    pub fn plug(&self, id: &str) {
        self.0.lock().unwrap().connected.push(id.into());
    }
    pub fn unplug(&self, id: &str) {
        self.0.lock().unwrap().connected.retain(|c| c != id);
    }
    pub fn hear(&self, piece: MicPiece) {
        self.0.lock().unwrap().waiting.push_back(piece);
    }
    pub fn freeze_once(&self, length: Duration) {
        self.0.lock().unwrap().freeze = Some(length);
    }
    pub fn opened(&self) -> Vec<String> {
        self.0.lock().unwrap().opened.clone()
    }
    pub fn is_awake(&self) -> bool {
        self.0.lock().unwrap().awake
    }
    /// 送った音が全部受け取られるまで待つ
    pub fn wait_until_heard(&self) {
        let limit = Instant::now() + WAIT;
        while !self.0.lock().unwrap().waiting.is_empty() {
            assert!(Instant::now() < limit, "音が受け取られない");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

struct FakeInput {
    desk: FakeMics,
    id: String,
}

impl MicInput for FakeInput {
    fn sample_rate(&self) -> u32 {
        16_000
    }
    fn read(&mut self) -> Result<Option<MicPiece>, MicError> {
        let freeze = self.desk.0.lock().unwrap().freeze.take();
        if let Some(length) = freeze {
            std::thread::sleep(length);
        }
        let mut desk = self.desk.0.lock().unwrap();
        if let Some(piece) = desk.waiting.pop_front() {
            return Ok(Some(piece));
        }
        if desk.connected.contains(&self.id) {
            Ok(None)
        } else {
            Err(MicError::NotFound)
        }
    }
    fn stop(&mut self) {}
}

impl Microphones for FakeMics {
    fn list(&self) -> Result<Vec<MicInfo>, MicError> {
        let desk = self.0.lock().unwrap();
        let mic = |(index, id): (usize, &String)| MicInfo {
            id: id.clone(),
            name: format!("マイク{id}"),
            is_default: index == 0,
        };
        Ok(desk.connected.iter().enumerate().map(mic).collect())
    }
    fn open(&self, id: &str) -> Result<Box<dyn MicInput>, MicError> {
        let mut desk = self.0.lock().unwrap();
        if !desk.connected.iter().any(|c| c == id) {
            return Err(MicError::NotFound);
        }
        desk.opened.push(id.into());
        Ok(Box::new(FakeInput {
            desk: self.clone(),
            id: id.into(),
        }))
    }
    fn keep_awake(&self, on: bool) {
        self.0.lock().unwrap().awake = on;
    }
}

// ---- 知らせ ----

pub struct Events(Mutex<Sender<CoreEvent>>);
impl EventSink for Events {
    fn emit(&self, event: CoreEvent) {
        let _ = self.0.lock().unwrap().send(event);
    }
}

pub fn event_channel() -> (Arc<Events>, Receiver<CoreEvent>) {
    let (sender, receiver) = mpsc::channel();
    (Arc::new(Events(Mutex::new(sender))), receiver)
}

// ---- アプリ全体の台 ----

/// 「aaaa」という中身の、試験用のモデル
pub const FAKE_MODELS: &[KnownModel] = &[KnownModel {
    variant: ModelVariant::Ternary,
    file_name: "fake.safetensors",
    bytes: 4,
    sha256: "61be55a8e2f6b4e172338bddf184d6dbee29c98853e0a0485ecee7f27b9af0b4",
}];

/// 待ち時間だけを縮めた決まり。順番と回数は本物と同じになる
pub fn quick_timings() -> RecorderTimings {
    RecorderTimings {
        tick: Duration::from_millis(2),
        level_every: Duration::from_millis(5),
        reconnect_every: Duration::from_millis(40),
        reconnect_for: Duration::from_millis(600),
        stalled_after: Duration::from_secs(60),
        slept_after: Duration::from_secs(60),
        ..RecorderTimings::default()
    }
}

/// 身代わりの取得。`fetch-plan` に書かれた中身を4回に分けて届ける。`fetch-plan` が無ければ失敗、
/// 中身が「wait」なら、取りやめるまで待つ
fn fake_fetch(
    _: &KnownFile,
    dest: &Path,
    on_progress: &mut dyn FnMut(u64),
    cancel: &AtomicBool,
) -> Result<(), FetchError> {
    let app_data = dest.parent().and_then(Path::parent).unwrap();
    let Ok(bytes) = std::fs::read(app_data.join("fetch-plan")) else {
        return Err(FetchError::Failed("つながらない".into()));
    };
    std::fs::write(dest, &bytes).unwrap();
    for received in 1..=bytes.len() as u64 {
        on_progress(received);
    }
    if bytes != b"wait" {
        return Ok(());
    }
    while !cancel.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(2));
    }
    Err(FetchError::Cancelled)
}

pub struct Studio {
    pub service: MinutesService,
    pub mics: FakeMics,
    pub events: Receiver<CoreEvent>,
    pub seen: Vec<CoreEvent>,
    pub texts: Arc<TextLog>,
    /// 今メモリにある声の特徴の数
    pub voices: Arc<AtomicUsize>,
    pub temp: TempFolder,
}

impl Studio {
    /// モデルと保存先まで準備ができている台
    pub fn ready(name: &str, mics: FakeMics, timings: RecorderTimings) -> Self {
        let studio = Self::empty(name, mics, timings);
        studio.import_model();
        let check = studio.service.use_save_root(&studio.saved_root()).unwrap();
        assert!(check.accepted, "{check:?}");
        studio
    }

    pub fn empty(name: &str, mics: FakeMics, timings: RecorderTimings) -> Self {
        let temp = TempFolder::new(name);
        std::fs::create_dir(temp.path().join("saved")).unwrap();
        Self::open(temp, mics, timings, 0)
    }

    /// アプリを終えて、もう一度開く
    pub fn relaunch(self) -> Self {
        self.service.shutdown();
        Self::open(self.temp, self.mics, quick_timings(), 1_000_000)
    }

    /// `first_id` は、前の起動で作った ID と重ならないように変える
    pub fn open(temp: TempFolder, mics: FakeMics, timings: RecorderTimings, first_id: u64) -> Self {
        let (sink, events) = event_channel();
        let voices = Arc::new(AtomicUsize::new(0));
        let alive = voices.clone();
        let texts = Arc::new(TextLog::default());
        let log = texts.clone();
        let service = MinutesService::open(
            ServiceConfig {
                data_folder: temp.path().join("app-data"),
                user_folder: Some(temp.path().join("user")),
                app_version: "test".into(),
                known_models: FAKE_MODELS,
                speaker_model: FAKE_SPEAKER_MODEL,
                text_model: FAKE_TEXT_MODEL,
                timings,
            },
            ServicePorts {
                actor: ActorPorts {
                    clock: Arc::new(FixedClock),
                    ids: Arc::new(CountingIds::starting_at(first_id)),
                    events: sink,
                },
                mics: Arc::new(mics.clone()),
                load_recognizer: Box::new(|_, _| Ok(Box::new(LoudnessRecognizer::default()))),
                load_speaker: Arc::new(move |path| {
                    // 隣に「broken-speaker」があれば、読み込めない
                    if path.with_file_name("broken-speaker").exists() {
                        return Err("声を聞き分ける部品のモデルを読み込めません。".into());
                    }
                    Ok(Box::new(LoudnessVoices::counted_by(alive.clone())))
                }),
                load_text: Arc::new(move |weights, _| {
                    // 隣に「broken-text」があれば、読み込めない
                    if weights.with_file_name("broken-text").exists() {
                        return Err("文を調べる部品のモデルを読み込めません。".into());
                    }
                    log.alive.fetch_add(1, Ordering::SeqCst);
                    Ok(Box::new(FirstLetterReader(log.clone())))
                }),
                new_detector: Box::new(|| Box::new(Loudness)),
                fetch_model: Box::new(fake_fetch),
            },
        )
        .unwrap();
        Self {
            service,
            mics,
            events,
            seen: Vec::new(),
            texts,
            voices,
            temp,
        }
    }

    pub fn import_model(&self) {
        let source = self.temp.path().join("downloaded.safetensors");
        std::fs::write(&source, "aaaa").unwrap();
        self.service
            .import_model(ModelVariant::Ternary, &source)
            .unwrap();
    }

    /// 話者モデルの取得まで済ませる
    pub fn fetch_speaker_model(&self) {
        std::fs::write(self.temp.path().join("app-data").join("fetch-plan"), "aaaa").unwrap();
        let status = self.service.download_speaker_model(&mut |_| {}).unwrap();
        assert_eq!(status.state, minutes_core::service::ModelState::Ready);
    }

    /// 文を読むモデルの取得まで済ませる
    pub fn fetch_text_model(&self) {
        std::fs::write(self.temp.path().join("app-data").join("fetch-plan"), "aaaa").unwrap();
        let status = self.service.download_text_model(&mut |_| {}).unwrap();
        assert_eq!(status.state, minutes_core::service::ModelState::Ready);
    }

    /// 重要な発言を選ぶ計算が `wanted` になるまで待つ
    pub fn wait_text(&self, id: &str, wanted: TextProgress) -> SessionView {
        let limit = Instant::now() + WAIT;
        loop {
            let view = self.service.session_view(id).unwrap();
            if view.text_progress == wanted {
                return view;
            }
            let now = view.text_progress;
            assert!(
                Instant::now() < limit,
                "{wanted:?} にならない（今は {now:?}）"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// 話者の整理が済むまで待つ
    pub fn wait_speakers(&self, id: &str, wanted: SpeakerProgress) -> SessionView {
        let limit = Instant::now() + WAIT;
        loop {
            let view = self.service.session_view(id).unwrap();
            if view.speaker_progress == wanted {
                return view;
            }
            let now = view.speaker_progress;
            assert!(
                Instant::now() < limit,
                "{wanted:?} にならない（今は {now:?}）"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// 声の特徴が全部捨てられるまで待つ
    pub fn wait_no_voices(&self) {
        let limit = Instant::now() + WAIT;
        while self.voices.load(Ordering::SeqCst) > 0 {
            assert!(Instant::now() < limit, "声の特徴がメモリに残っている");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub fn saved_root(&self) -> PathBuf {
        self.temp.path().join("saved")
    }

    pub fn sessions_folder(&self) -> PathBuf {
        self.temp.path().join("app-data").join("sessions")
    }

    pub fn start(&self) -> SessionView {
        self.service
            .start_recording(&request("試験", None))
            .unwrap()
    }

    /// 行の数だけ話して止め、`texts` の文字に直した議事録を作る
    pub fn record_talk(&mut self, texts: &[&str]) -> String {
        const SECOND: usize = 16_000;
        let id = self.start().summary.id;
        for _ in texts {
            self.mics.hear(mic_audio(5_000, 3 * SECOND));
            self.mics.hear(mic_audio(0, 2 * SECOND));
        }
        self.mics.wait_until_heard();
        self.service.stop_recording(&id).unwrap();
        self.wait_state(SessionState::Ready);
        let view = self.service.session_view(&id).unwrap();
        assert_eq!(view.segments.len(), texts.len());
        for (line, text) in view.segments.iter().zip(texts) {
            self.service.edit_segment(&id, &line.id, text).unwrap();
        }
        id
    }

    /// 「AI とつなぐ」をオンにし、試験の相手を1つつなぐ
    pub fn link_ai(&self) {
        self.service.set_ai_link(true).unwrap();
        self.service.connect_ai(AiPeerKind::Desktop, PASS).unwrap();
    }

    /// つないだ相手として、道具を1つ使う
    pub fn ask_ai(&self, tool: &str, args: Value) -> Result<String, String> {
        self.service.answer_ai(PASS, tool, &args)
    }

    /// 返事が JSON の道具を使う
    pub fn ask_ai_json(&self, tool: &str, args: Value) -> Value {
        serde_json::from_str(&self.ask_ai(tool, args).unwrap()).unwrap()
    }

    /// `read_minutes` が返す版
    pub fn version(&self, id: &str) -> String {
        let text = self.ask_ai("read_minutes", json!({ "id": id })).unwrap();
        let after = text.split("版：").nth(1).unwrap();
        after.split('　').next().unwrap().to_owned()
    }

    /// 議事録の記録の、そのままの中身
    pub fn session_bytes(&self, id: &str) -> Vec<u8> {
        std::fs::read(self.sessions_folder().join(id).join("session.json")).unwrap()
    }

    /// 議事録を、書き手なしの記録として置く
    pub fn put_doc(&self, doc: &SessionDoc) {
        let folder = self.sessions_folder().join(doc.id().as_str());
        std::fs::create_dir_all(&folder).unwrap();
        SessionRepo::new(&folder).save(doc).unwrap();
    }

    /// 議事録.md が書き直されるまで待って読む
    pub fn markdown(&self, id: &str) -> String {
        self.wait_saved(id);
        let folder = self.service.saved_folder(id).unwrap();
        assert_eq!(super::file_names(&folder), ["議事録.md", "音声.wav"]);
        std::fs::read_to_string(folder.join("議事録.md")).unwrap()
    }

    pub fn doc(&self, id: &str) -> SessionDoc {
        SessionRepo::new(&self.sessions_folder().join(id))
            .load()
            .unwrap()
            .doc
    }

    pub fn wait_for(&mut self, mut found: impl FnMut(&CoreEvent) -> bool) -> CoreEvent {
        // 音量の知らせは届き続けるので、1つごとではなく全体で締め切る
        let limit = Instant::now() + WAIT;
        loop {
            let left = limit.saturating_duration_since(Instant::now());
            let event = self.events.recv_timeout(left).expect("知らせが来ない");
            self.seen.push(event.clone());
            if found(&event) {
                return event;
            }
        }
    }

    pub fn wait_state(&mut self, state: SessionState) -> SessionSummary {
        let event = self.wait_for(
            |e| matches!(e, CoreEvent::SessionUpdated { summary, .. } if summary.state == state),
        );
        match event {
            CoreEvent::SessionUpdated { summary, .. } => summary,
            _ => unreachable!(),
        }
    }

    /// 編集のあとの書き直しが済むまで待つ。編集の返事の時点で「待ち」になっているので、
    /// 知らせではなく今の状態を見る（前の「保存済み」の知らせと取り違えない）
    pub fn wait_saved(&self, id: &str) {
        let limit = Instant::now() + WAIT;
        loop {
            let status = self.service.session_view(id).unwrap().summary.export_status;
            if matches!(status, ExportStatus::Saved { .. }) {
                return;
            }
            assert!(Instant::now() < limit, "書き直しが終わらない：{status:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn wait_alert(&mut self, wanted: &str) {
        self.wait_for(|e| matches!(e, CoreEvent::Alert { code, .. } if code == wanted));
    }

    pub fn alert_count(&self, wanted: &str) -> usize {
        let is_wanted =
            |e: &&CoreEvent| matches!(e, CoreEvent::Alert { code, .. } if code == wanted);
        self.seen.iter().filter(is_wanted).count()
    }

    /// 仕上がった議事録の音声を読む
    pub fn exported_audio(&self, id: &str) -> Vec<i16> {
        let folder = self.doc(id).export().folder.clone().unwrap();
        read_wav(&folder.join("音声.wav"))
    }
}

pub fn read_wav(path: &Path) -> Vec<i16> {
    use minutes_core::store::audio::WavSource;
    WavSource::open(path)
        .unwrap()
        .read_frames(usize::MAX / 8)
        .unwrap()
}

pub fn request(title: &str, device_id: Option<&str>) -> RecordingRequest {
    RecordingRequest {
        title: title.into(),
        course_name: Some("試験の授業".into()),
        device_id: device_id.map(str::to_owned),
    }
}
