//! アプリ全体の取りまとめ：設定・モデル・マイク・録音中の議事録。
//!
//! `app/src-tauri` には判断を書かない決まり（設計書 4.1）なので、「始めてよいか」はここで決める。
//! 録った後の議事録（一覧・編集・書き出し・復旧）は `service/library.rs`、
//! 辞書と一括修正は `service/correction.rs` に分けた。

mod ai_link;
mod correction;
mod highlights;
mod import;
mod library;
mod speakers;
mod summary;

pub use ai_link::{
    AiLinkView, AiPeerView, AiReadView, AI_READS_LEFT_CODE, LINKED_AI, MAX_REPLY_CHARS,
    NOT_CONNECTED,
};
pub use correction::{
    DictionaryCandidate, DictionaryEntryInput, DictionaryEntryView, LineSpan, ListeningUse,
    DICTIONARY_UNREADABLE_CODE,
};
pub use highlights::TextModelStatus;
pub use import::IMPORT_DAMAGED_CODE;
pub use library::{MODEL_NEEDED_CODE, SESSION_UNREADABLE_CODE};
pub use speakers::SpeakerModelStatus;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use minutes_contract::{SpeakerEngine, TextEncoder};
use serde::{Deserialize, Serialize};

use crate::actor::{
    app_error, ActorPorts, ActorSettings, RunningSession, SessionActor, SessionHandle,
};
use crate::domain::session::{NewSession, SessionDoc, SessionState, TrackSource};
use crate::domain::view::{AppError, ErrorCode, SessionSummary, SessionView};
use crate::domain::{CourseId, DomainError, SessionId, TrackId};
use crate::engine::catalog::{KnownFile, KnownModel, ModelVariant};
use crate::engine::haas::SpellingCheck;
use crate::engine::turns::WorkTurns;
use crate::engine::worker::{spawn_recognition_worker, RecognitionThreads};
use crate::engine::{RecognizeError, Recognizer};
use crate::recording::mic::{MicError, MicInfo, MicInput, Microphones};
use crate::recording::mic_test::{start_mic_test, RunningMicTest};
use crate::recording::recorder::{start_recorder, RecorderParts, RecorderTimings, RunningRecorder};
use crate::speech::detector::SpeechDetector;
use crate::speech::segmenter::SegmenterConfig;
use crate::store::ai_reads::AiReadLog;
use crate::store::courses::{normalize_course_name, CourseStore};
use crate::store::dictionary::DictionaryStore;
use crate::store::models::{ModelFile, ModelStore};
use crate::store::save_root::{
    check_save_root, free_bytes, SaveRootCheck, DEFAULT_FOLDER_NAME, NEEDED_FREE_BYTES,
};
use crate::store::settings::{RecordingThreads, Settings, SettingsPatch, SettingsStore};
use crate::store::StoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum ModelState {
    Absent,
    Downloading,
    Ready,
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct ModelStatus {
    pub variant: ModelVariant,
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub bytes: u64,
    pub state: ModelState,
    pub selected: bool,
}

/// モデルの取得の進み具合
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct DownloadProgress {
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub received_bytes: u64,
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub total_bytes: u64,
}

/// 起動時に画面へ渡すもの（設計書 7.3 の `app_bootstrap`）
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct Bootstrap {
    pub settings: Settings,
    pub models: Vec<ModelStatus>,
    pub speaker_model: SpeakerModelStatus,
    pub text_model: TextModelStatus,
    pub active_session_id: Option<String>,
    /// 前回、録音か仕上げの途中で終わっていて、今回の起動で復旧した議事録
    pub recovered_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct RecordingRequest {
    pub title: String,
    pub course_name: Option<String>,
    /// null は設定のマイク。それも null なら Windows の既定
    pub device_id: Option<String>,
}

/// 照合済みのモデルから認識の部品を作る
pub type LoadRecognizer =
    dyn Fn(&Path, &KnownModel) -> Result<Box<dyn Recognizer>, RecognizeError> + Send + Sync;

/// 照合済みのモデルから、声を覚える係を作る。録音ごとに新しく作る。失敗したら、画面に出せる理由
pub type LoadSpeaker = dyn Fn(&Path) -> Result<Box<dyn SpeakerEngine>, String> + Send + Sync;

/// 照合済みの重みと語の表から、文を読む部品を作る。失敗したら、画面に出せる理由
pub type LoadText = dyn Fn(&Path, &Path) -> Result<Box<dyn TextEncoder>, String> + Send + Sync;

/// モデルを取得できなかった理由
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// 人が取りやめた
    Cancelled,
    Failed(String),
}

/// モデル1つを、渡した場所へ取得する。通信する部品はこのクレートの外にある（P1）。
/// 受け取った大きさを随時知らせ、取りやめの印が立ったら止まる
pub type FetchModel = dyn Fn(&KnownFile, &Path, &mut dyn FnMut(u64), &AtomicBool) -> Result<(), FetchError>
    + Send
    + Sync;

/// 差し替え口のまとまり
pub struct ServicePorts {
    pub actor: ActorPorts,
    pub mics: Arc<dyn Microphones>,
    pub load_recognizer: Box<LoadRecognizer>,
    pub load_speaker: Arc<LoadSpeaker>,
    pub load_text: Arc<LoadText>,
    pub new_detector: Box<dyn Fn() -> Box<dyn SpeechDetector> + Send + Sync>,
    pub fetch_model: Box<FetchModel>,
}

pub struct ServiceConfig {
    /// アプリ内のデータの置き場（`%LOCALAPPDATA%\<識別名>\data\`）
    pub data_folder: PathBuf,
    /// 利用者のフォルダ。保存先の既定の候補はこの下に作る
    pub user_folder: Option<PathBuf>,
    pub app_version: String,
    pub known_models: &'static [KnownModel],
    pub speaker_model: KnownFile,
    /// 文を読むモデルの、重みと語の表
    pub text_model: [KnownFile; 2],
    pub timings: RecorderTimings,
}

struct ActiveRecording {
    session_id: String,
    recorder: RunningRecorder,
}

/// 書き手が動いている議事録
struct OpenSession {
    running: RunningSession,
    /// 認識係がいるか。直すために開いただけなら、いない
    has_worker: bool,
}

impl OpenSession {
    fn handle(&self) -> &SessionHandle {
        self.running.handle()
    }
    /// 放っておけば進む仕上げの途中か。モデルが無くて止まっているものは含めない
    fn is_finishing(&self) -> bool {
        self.handle().progress().is_ok_and(|p| {
            p.state == SessionState::Finalizing && (self.has_worker || !p.has_pending_recognition)
        })
    }
}

#[derive(Default)]
struct Running {
    recording: Option<ActiveRecording>,
    /// 書き手がいる議事録：録音中、仕上げ中、今回の起動で直したもの
    sessions: HashMap<String, OpenSession>,
    mic_test: Option<RunningMicTest>,
}

/// アプリ全体の窓口。画面からの依頼は、すべてここを通る。
///
/// 約束：
///   - 同時に録音できるのは1件
///   - 開始前の検査に1つでも落ちたら、録音を始めず、議事録のフォルダも作らない
///   - 保存先の設定に入るのは、検査に通ったフォルダだけ
///   - 1つの議事録の書き手は、いつも1人以下。直す依頼が来た時に、いなければ始める
pub struct MinutesService {
    config: ServiceConfig,
    ports: ServicePorts,
    settings_store: SettingsStore,
    courses: CourseStore,
    /// 読んで・変えて・書くまでを、1つずつ行う
    dictionary: Mutex<DictionaryStore>,
    /// 言葉をモデルが書けるかを調べる道具。モデルごとに1度だけ読む
    spelling: Mutex<Option<(ModelVariant, SpellingCheck)>>,
    models: Arc<ModelStore>,
    settings: Mutex<Settings>,
    running: Mutex<Running>,
    /// 今回の起動で復旧した議事録。まだ復旧していなければ `None`
    recovered: Mutex<Option<Vec<String>>>,
    /// 取得中のモデルのファイル名と、取りやめの印
    downloads: Mutex<HashMap<&'static str, Arc<AtomicBool>>>,
    /// 音声ファイルを取り込んでいる間だけ、取りやめの印を持つ。`running` の後に押さえる
    importing: Mutex<Option<Arc<AtomicBool>>>,
    /// 裏の計算の順番。話者係と、文を読む係で分け合う
    work_turns: Arc<WorkTurns>,
    /// つないだ AI の頼みごとを、1つずつ片付けるための順番
    ai_turn: Mutex<()>,
    ai_reads: Mutex<AiReadLog>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl MinutesService {
    pub fn open(config: ServiceConfig, ports: ServicePorts) -> Result<Self, StoreError> {
        fs::create_dir_all(&config.data_folder).map_err(|source| StoreError::Io {
            action: "アプリのデータの置き場の作成",
            path: config.data_folder.clone(),
            source,
        })?;
        let settings_store = SettingsStore::new(&config.data_folder);
        let models = ModelStore::new(&config.data_folder.join("models"), config.known_models);
        models.remove_leftovers();
        Ok(Self {
            settings: Mutex::new(settings_store.load()?),
            settings_store,
            courses: CourseStore::new(&config.data_folder),
            dictionary: Mutex::new(DictionaryStore::new(&config.data_folder)),
            spelling: Mutex::default(),
            models: Arc::new(models),
            running: Mutex::default(),
            recovered: Mutex::default(),
            downloads: Mutex::default(),
            importing: Mutex::default(),
            work_turns: Arc::default(),
            ai_turn: Mutex::default(),
            ai_reads: Mutex::new(AiReadLog::new(&config.data_folder)),
            config,
            ports,
        })
    }

    /// 画面が最初に呼ぶ。前回の録音が途中で終わっていれば、返す前に復旧する（設計書 9.5）
    pub fn bootstrap(&self) -> Bootstrap {
        let recovered_ids = self.recover_once();
        let settings = locked(&self.settings).clone();
        Bootstrap {
            models: self.model_statuses(&settings),
            speaker_model: self.speaker_model_status(),
            text_model: self.text_model_status(),
            settings,
            active_session_id: locked(&self.running)
                .recording
                .as_ref()
                .map(|r| r.session_id.clone()),
            recovered_ids,
        }
    }

    // ---- 設定 ----

    /// 辞書を聞き取りに使うかを変えた時は、動いている議事録の次の行から効く
    pub fn update_settings(&self, patch: SettingsPatch) -> Result<Settings, AppError> {
        // 先に押さえておき、変えた値と伝える値が入れ替わらないようにする
        let running = locked(&self.running);
        let changes_speakers = patch.separate_speakers.is_some();
        let changes_highlights = patch.pick_highlights.is_some();
        let changes_sections = patch.section_method.is_some();
        let settings = self.change_settings(|settings| settings.with(patch))?;
        for session in running.sessions.values() {
            tell_settings(session.handle(), &settings);
        }
        drop(running);
        if changes_speakers {
            self.follow_speaker_setting();
        }
        if changes_highlights {
            self.follow_highlight_setting();
        }
        if changes_sections {
            self.start_missing_text_workers();
        }
        Ok(settings)
    }

    fn change_settings(
        &self,
        change: impl FnOnce(&Settings) -> Settings,
    ) -> Result<Settings, AppError> {
        let mut settings = locked(&self.settings);
        let changed = change(&settings);
        if changed != *settings {
            self.settings_store.save(&changed).map_err(store_error)?;
            *settings = changed.clone();
        }
        Ok(changed)
    }

    /// 人が選んだフォルダを調べ、通れば保存先にする
    pub fn use_save_root(&self, folder: &Path) -> Result<SaveRootCheck, AppError> {
        let check = check_save_root(folder);
        if check.accepted {
            self.change_settings(|settings| Settings {
                save_root: Some(check.path.clone()),
                ..settings.clone()
            })?;
        }
        Ok(check)
    }

    /// 既定の候補（`%USERPROFILE%\議事録`）を作り、同じ検査をして保存先にする
    pub fn use_default_save_root(&self) -> Result<SaveRootCheck, AppError> {
        let user_folder = self.config.user_folder.as_ref().ok_or_else(|| AppError {
            code: ErrorCode::NotFound,
            message: "利用者のフォルダが見つかりません。フォルダを選んでください".into(),
            retryable: false,
        })?;
        let folder = user_folder.join(DEFAULT_FOLDER_NAME);
        fs::create_dir_all(&folder).map_err(|e| AppError {
            code: ErrorCode::SaveRootUnwritable,
            message: format!(
                "{} を作れませんでした。別のフォルダを選んでください（{e}）",
                folder.display()
            ),
            retryable: true,
        })?;
        self.use_save_root(&folder)
    }

    // ---- モデル ----

    pub fn import_model(
        &self,
        variant: ModelVariant,
        source: &Path,
    ) -> Result<ModelStatus, AppError> {
        let model = self.known_model(variant)?;
        self.models
            .import(&model.file(), source)
            .map_err(model_error)?;
        self.start_missing_workers();
        Ok(self.model_status(model, &locked(&self.settings)))
    }

    /// モデルを取得し、照合に合えば使えるようにする。終わるまで戻らない（設計書 7.3）。
    ///
    /// 約束：
    ///   - 照合に合わないファイルは使わずに消す。前からあるモデルは変えない
    ///   - 取りやめたら途中のファイルを消し、今の様子をそのまま返す
    ///   - 同じモデルを同時に2つは取得しない
    pub fn download_model(
        &self,
        variant: ModelVariant,
        on_progress: &mut dyn FnMut(DownloadProgress),
    ) -> Result<ModelStatus, AppError> {
        let model = self.known_model(variant)?;
        self.download_file(&model.file(), on_progress)?;
        self.start_missing_workers();
        Ok(self.model_status(model, &locked(&self.settings)))
    }

    fn download_file(
        &self,
        file: &KnownFile,
        on_progress: &mut dyn FnMut(DownloadProgress),
    ) -> Result<(), AppError> {
        let mut tell = |received_bytes| {
            on_progress(DownloadProgress {
                received_bytes,
                total_bytes: file.bytes,
            });
        };
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut downloads = locked(&self.downloads);
            if downloads.contains_key(file.file_name) {
                return Err(AppError {
                    code: ErrorCode::InvalidState,
                    message: "このモデルは、もう取得しています".into(),
                    retryable: false,
                });
            }
            downloads.insert(file.file_name, cancel.clone());
        }
        let result = self.fetch_and_adopt(file, &mut tell, &cancel);
        locked(&self.downloads).remove(file.file_name);
        result
    }

    fn fetch_and_adopt(
        &self,
        file: &KnownFile,
        on_progress: &mut dyn FnMut(u64),
        cancel: &AtomicBool,
    ) -> Result<(), AppError> {
        self.require_free_space(NEEDED_FREE_BYTES + file.bytes)?;
        let place = self.models.download_place(file).map_err(model_error)?;
        match (self.ports.fetch_model)(file, &place, on_progress, cancel) {
            Ok(()) => self.models.adopt_download(file).map_err(model_error),
            Err(reason) => {
                let _ = fs::remove_file(&place);
                match reason {
                    FetchError::Cancelled => Ok(()),
                    FetchError::Failed(why) => Err(AppError {
                        code: ErrorCode::DownloadFailed,
                        message: format!(
                            "モデルを取得できませんでした。ネットワークにつながっているか確かめて、もう一度押してください（{why}）"
                        ),
                        retryable: true,
                    }),
                }
            }
        }
    }

    /// 取得を取りやめる。取得していなければ何もしない
    pub fn cancel_model_download(&self, variant: ModelVariant) {
        if let Ok(model) = self.known_model(variant) {
            self.cancel_download(&model.file());
        }
    }

    fn cancel_download(&self, file: &KnownFile) {
        if let Some(cancel) = locked(&self.downloads).get(file.file_name) {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// 使うモデルを替える。まだ取り込んでいないものも選べる（録音は始められない）
    pub fn select_model(&self, variant: ModelVariant) -> Result<Vec<ModelStatus>, AppError> {
        self.known_model(variant)?;
        // 替え終わるまで録音を始めさせない
        let running = locked(&self.running);
        if running.recording.is_some() {
            return Err(AppError {
                code: ErrorCode::InvalidState,
                message: "録音中はモデルを替えられません。停止してから選んでください".into(),
                retryable: false,
            });
        }
        let settings = self.change_settings(|settings| Settings {
            model_variant: variant,
            ..settings.clone()
        })?;
        drop(running);
        self.start_missing_workers();
        Ok(self.model_statuses(&settings))
    }

    /// 選んでいるモデルの照合を先に済ませておく。録音を始める時に待たせないため
    pub fn warm_up_model(&self) {
        let variant = locked(&self.settings).model_variant;
        if let Ok(model) = self.known_model(variant) {
            let _ = self.models.verified_path(&model.file());
        }
        if locked(&self.settings).separate_speakers {
            let _ = self.models.verified_path(&self.config.speaker_model);
        }
    }

    fn known_model(&self, variant: ModelVariant) -> Result<&'static KnownModel, AppError> {
        let known = self.models.known().iter().find(|m| m.variant == variant);
        known.ok_or_else(|| AppError {
            code: ErrorCode::ModelMissing,
            message: "この種類のモデルは使えません。別のモデルを選んでください".into(),
            retryable: false,
        })
    }

    fn model_statuses(&self, settings: &Settings) -> Vec<ModelStatus> {
        let known = self.models.known().iter();
        known.map(|m| self.model_status(m, settings)).collect()
    }

    fn model_status(&self, model: &KnownModel, settings: &Settings) -> ModelStatus {
        ModelStatus {
            variant: model.variant,
            bytes: model.bytes,
            state: self.file_state(&model.file()),
            selected: model.variant == settings.model_variant,
        }
    }

    fn file_state(&self, file: &KnownFile) -> ModelState {
        match self.models.look(file) {
            _ if locked(&self.downloads).contains_key(file.file_name) => ModelState::Downloading,
            ModelFile::Absent => ModelState::Absent,
            ModelFile::Invalid => ModelState::Invalid,
            ModelFile::Present => ModelState::Ready,
        }
    }

    // ---- マイク ----

    pub fn list_mics(&self) -> Result<Vec<MicInfo>, AppError> {
        self.ports.mics.list().map_err(|e| e.to_app_error())
    }

    /// 音量だけ見る。録音しない。録音中は始めない
    pub fn start_mic_test(&self, device_id: Option<&str>) -> Result<(), AppError> {
        let mut running = locked(&self.running);
        if running.recording.is_some() {
            return Err(already_recording());
        }
        if let Some(previous) = running.mic_test.take() {
            previous.stop();
        }
        let (_, input) = self.open_mic(device_id)?;
        let test = start_mic_test(input, self.ports.actor.events.clone(), &self.config.timings)
            .map_err(|e| MicError::Failed(e.to_string()).to_app_error())?;
        running.mic_test = Some(test);
        Ok(())
    }

    pub fn stop_mic_test(&self) {
        let test = locked(&self.running).mic_test.take();
        if let Some(test) = test {
            test.stop();
        }
    }

    /// 使うマイクを1台に決めて開く。選んだものが無くても、別のマイクでは代用しない
    fn open_mic(&self, device_id: Option<&str>) -> Result<(MicInfo, Box<dyn MicInput>), AppError> {
        let chosen = device_id
            .map(str::to_owned)
            .or_else(|| locked(&self.settings).mic_device_id.clone());
        let mic = self
            .list_mics()?
            .into_iter()
            .find(|mic| match &chosen {
                Some(id) => mic.id == *id,
                None => mic.is_default,
            })
            .ok_or_else(|| MicError::NotFound.to_app_error())?;
        let input = self
            .ports
            .mics
            .open(&mic.id)
            .map_err(|e| e.to_app_error())?;
        Ok((mic, input))
    }

    // ---- 録音 ----

    /// 設計書 6.2 の検査をしてから録音を始める
    pub fn start_recording(&self, request: &RecordingRequest) -> Result<SessionView, AppError> {
        let mut running = locked(&self.running);
        if running.recording.is_some() {
            return Err(already_recording());
        }
        if let Some(test) = running.mic_test.take() {
            test.stop();
        }
        retire_ready_sessions(&mut running);

        let settings = locked(&self.settings).clone();
        let course_name = normalize_course_name(request.course_name.as_deref().unwrap_or(""))
            .map_err(app_error)?;
        let model = self.known_model(settings.model_variant)?;
        let model_path = self
            .models
            .verified_path(&model.file())
            .map_err(model_error)?;
        let save_root = usable_save_root(&settings)?;
        self.require_free_space(NEEDED_FREE_BYTES)?;
        let (mic, mut input) = self.open_mic(request.device_id.as_deref())?;

        // ここから先の失敗では、開いたマイクを閉じてから返す
        let started = self
            .new_doc(
                &request.title,
                course_name.as_deref(),
                TrackSource::Microphone {
                    device_name: mic.name.clone(),
                },
            )
            .and_then(|mut doc| {
                self.give_dictionary(&mut doc);
                let recognizer = self.load_recognizer(&model_path, model)?;
                self.start_session(doc, save_root, course_name, recognizer, &settings)
            });
        let session = match started {
            Ok(session) => session,
            Err(error) => {
                input.stop();
                return Err(error);
            }
        };
        self.start_recorder(&mut running, session, mic, input)
    }

    fn load_recognizer(
        &self,
        path: &Path,
        model: &KnownModel,
    ) -> Result<Box<dyn Recognizer>, AppError> {
        (self.ports.load_recognizer)(path, model).map_err(|e| AppError {
            code: ErrorCode::ModelInvalid,
            message: format!("モデルを読み込めませんでした。取り込み直してください。{e}"),
            retryable: false,
        })
    }

    fn new_doc(
        &self,
        title: &str,
        course_name: Option<&str>,
        source: TrackSource,
    ) -> Result<SessionDoc, AppError> {
        let now = self.ports.actor.clock.now_rfc3339();
        let next_id = || self.ports.actor.ids.next_id();
        let build = |course_id: Option<CourseId>| -> Result<SessionDoc, DomainError> {
            SessionDoc::new(NewSession {
                id: SessionId::new(next_id())?,
                track_id: TrackId::new(next_id())?,
                title: title.to_owned(),
                course_id,
                created_at: now.clone(),
                source: source.clone(),
            })
        };
        // 題名がだめなら、授業を足す前に断る
        let without_course = build(None).map_err(app_error)?;
        match course_name {
            Some(name) => build(Some(self.course_named(name)?)).map_err(app_error),
            None => Ok(without_course),
        }
    }

    /// 授業の名前（整えた後のもの）から ID を引く。無ければ足す
    fn course_named(&self, name: &str) -> Result<CourseId, AppError> {
        let new_id = CourseId::new(self.ports.actor.ids.next_id()).map_err(app_error)?;
        let now = self.ports.actor.clock.now_rfc3339();
        let course = self.courses.find_or_add(name, new_id, now);
        course.map(|course| course.id).map_err(store_error)
    }

    fn start_session(
        &self,
        doc: SessionDoc,
        save_root: PathBuf,
        course_name: Option<String>,
        recognizer: Box<dyn Recognizer>,
        settings: &Settings,
    ) -> Result<StartedSession, AppError> {
        let id = doc.id().to_string();
        let folder = self.sessions_folder().join(&id);
        fs::create_dir_all(&folder).map_err(|e| start_failed(&e))?;
        let session = SessionActor::start(
            doc,
            ActorSettings {
                session_folder: folder.clone(),
                save_root: Some(save_root),
                course_name,
                app_version: self.config.app_version.clone(),
            },
            self.ports.actor.clone(),
        )
        .map_err(|e| {
            let _ = fs::remove_dir_all(&folder); // 今作ったばかりで、音声はまだ無い
            store_error(e)
        })?;
        tell_settings(session.handle(), settings);
        let worker = spawn_recognition_worker(
            session.handle().clone(),
            recognizer,
            recognition_threads(settings.recording_threads),
        );
        if let Err(error) = worker {
            session.shutdown();
            let _ = fs::remove_dir_all(&folder); // 同じく、音声はまだ無い
            return Err(start_failed(&error));
        }
        Ok(StartedSession {
            id,
            folder,
            session,
        })
    }

    fn start_recorder(
        &self,
        running: &mut Running,
        started: StartedSession,
        mic: MicInfo,
        input: Box<dyn MicInput>,
    ) -> Result<SessionView, AppError> {
        let StartedSession {
            id,
            folder,
            session,
        } = started;
        let handle = session.handle().clone();
        let recorder = start_recorder(RecorderParts {
            mics: self.ports.mics.clone(),
            input,
            mic_id: mic.id,
            session: handle.clone(),
            session_id: id.clone(),
            session_folder: folder.clone(),
            events: self.ports.actor.events.clone(),
            detector: (self.ports.new_detector)(),
            segmenter: SegmenterConfig::default(),
            timings: self.config.timings.clone(),
        });
        let recorder = match recorder {
            Ok(recorder) => recorder,
            Err(error) => {
                session.shutdown();
                let _ = fs::remove_dir_all(&folder); // 録音は始まっていない
                return Err(start_failed(&error));
            }
        };
        // ほかの議事録の話者の整理は、この録音が終わるまで待たせる
        self.work_turns.set_recording(Some(&id));
        self.separate_live(&id, &handle);
        self.read_when_ready(&id, &handle);
        running.recording = Some(ActiveRecording {
            session_id: id.clone(),
            recorder,
        });
        let session = OpenSession {
            running: session,
            has_worker: true,
        };
        running.sessions.insert(id, session);
        handle.view()
    }

    pub fn pause_recording(&self, session_id: &str) -> Result<SessionSummary, AppError> {
        self.with_recorder(session_id, RunningRecorder::pause)
    }

    pub fn resume_recording(
        &self,
        session_id: &str,
        device_id: Option<String>,
    ) -> Result<SessionSummary, AppError> {
        self.require_free_space(NEEDED_FREE_BYTES)?;
        self.with_recorder(session_id, |recorder| recorder.resume(device_id))
    }

    /// 録音を続けたまま、別のマイクに替える。設定の「使うマイク」は変えない
    pub fn switch_mic(
        &self,
        session_id: &str,
        device_id: &str,
    ) -> Result<SessionSummary, AppError> {
        self.with_recorder(session_id, |r| r.switch_mic(device_id.to_owned()))?;
        self.writer(session_id)?.summary()
    }

    /// 今の録音に使っているマイクの番号
    pub fn recording_mic(&self, session_id: &str) -> Result<String, AppError> {
        self.with_recorder(session_id, RunningRecorder::mic_id)
    }

    /// `finalizing` になった時点で返る。完了は知らせで届く
    pub fn stop_recording(&self, session_id: &str) -> Result<SessionSummary, AppError> {
        let summary = self.with_recorder(session_id, RunningRecorder::stop)?;
        if let Some(recording) = locked(&self.running).recording.take() {
            recording.recorder.join();
            self.work_turns.set_recording(None);
        }
        Ok(summary)
    }

    fn with_recorder<T>(
        &self,
        session_id: &str,
        ask: impl FnOnce(&RunningRecorder) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let running = locked(&self.running);
        match &running.recording {
            Some(recording) if recording.session_id == session_id => ask(&recording.recorder),
            _ => Err(AppError {
                code: ErrorCode::NotRecording,
                message: "この議事録は録音していません".into(),
                retryable: false,
            }),
        }
    }

    // ---- 終わり方 ----

    /// 録音を始めてから、停止するまでの間か（一時停止を含む）
    pub fn is_recording(&self) -> bool {
        locked(&self.running).recording.is_some()
    }

    /// 録音中・仕上げ中の議事録か、取り込みの途中の音声ファイルがあるか。ウィンドウを閉じてよいかの判断に使う。
    /// モデルが無くて止まっている仕上げは、待っても終わらないので含めない
    pub fn is_busy(&self) -> bool {
        let running = locked(&self.running);
        self.is_importing()
            || running.recording.is_some()
            || running.sessions.values().any(OpenSession::is_finishing)
    }

    /// アプリを終える。録れた音と文字を全部書いてから戻る。仕上げの残りは次の起動の復旧が続ける
    pub fn shutdown(&self) {
        self.cancel_import();
        let Running {
            recording,
            sessions,
            mic_test,
        } = std::mem::take(&mut *locked(&self.running));
        if let Some(test) = mic_test {
            test.stop();
        }
        if let Some(recording) = recording {
            recording.recorder.join();
        }
        self.work_turns.close();
        for flag in locked(&self.downloads).values() {
            flag.store(true, Ordering::Relaxed);
        }
        for session in sessions.into_values() {
            session.running.shutdown();
        }
    }

    fn sessions_folder(&self) -> PathBuf {
        self.config.data_folder.join("sessions")
    }

    fn require_free_space(&self, needed: u64) -> Result<(), AppError> {
        let free = free_bytes(&self.config.data_folder).map_err(store_error)?;
        if free >= needed {
            return Ok(());
        }
        const MIB: u64 = 1024 * 1024;
        Err(AppError {
            code: ErrorCode::DiskLow,
            message: format!(
                "ディスクの空きが足りません（今は{}MB、{}MB以上必要です）。要らないファイルを消してください",
                free / MIB,
                needed / MIB
            ),
            retryable: true,
        })
    }
}

/// 書き手が知っておく設定を伝える。始めた時と、設定が変わった時に呼ぶ
fn tell_settings(handle: &SessionHandle, settings: &Settings) {
    handle.listen_for_dictionary(settings.dictionary_in_recognition);
    handle.use_section_method(settings.section_method);
}

struct StartedSession {
    id: String,
    folder: PathBuf,
    session: RunningSession,
}

/// 仕上げまで終わった議事録の書き手を終える。画面には、以後ファイルから読んで見せる。
/// 直し足りなければ、次の依頼の時にまた始まる
fn retire_ready_sessions(running: &mut Running) {
    let is_done = |session: &OpenSession| match session.handle().progress() {
        Ok(p) => {
            p.state == SessionState::Ready
                && !p.has_pending_recognition
                && !p.has_voice_worker
                && !p.is_reading_text
        }
        Err(_) => true,
    };
    let done: Vec<String> = running
        .sessions
        .iter()
        .filter(|(_, session)| is_done(session))
        .map(|(id, _)| id.clone())
        .collect();
    for id in done {
        if let Some(session) = running.sessions.remove(&id) {
            session.running.shutdown();
        }
    }
}

fn usable_save_root(settings: &Settings) -> Result<PathBuf, AppError> {
    let failed = |code, message: String| AppError {
        code,
        message,
        retryable: false,
    };
    let Some(path) = &settings.save_root else {
        return Err(failed(
            ErrorCode::SaveRootUnset,
            "保存先が決まっていません。設定で選んでください".into(),
        ));
    };
    let check = check_save_root(Path::new(path));
    if let Some(service) = check.sync_service {
        return Err(failed(
            ErrorCode::SaveRootSynced,
            format!("保存先が{service}と同期しています。音声が外へ出ないよう、別のフォルダを選んでください（{path}）"),
        ));
    }
    if !check.writable {
        return Err(failed(
            ErrorCode::SaveRootUnwritable,
            format!("保存先に書き込めません。つながっているか確かめるか、別のフォルダを選んでください（{path}）"),
        ));
    }
    Ok(PathBuf::from(path))
}

fn recognition_threads(setting: RecordingThreads) -> RecognitionThreads {
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    let recommended = RecognitionThreads::recommended(cpus);
    match setting {
        RecordingThreads::Auto => recommended,
        RecordingThreads::Fixed(live) => RecognitionThreads {
            live,
            ..recommended
        },
    }
}

fn already_recording() -> AppError {
    AppError {
        code: ErrorCode::AlreadyRecording,
        message: "録音中です。先に今の録音を停止してください".into(),
        retryable: false,
    }
}

fn start_failed(error: &dyn std::fmt::Display) -> AppError {
    AppError {
        code: ErrorCode::Internal,
        message: format!("録音を始められませんでした。アプリを開き直してください（{error}）"),
        retryable: true,
    }
}

fn model_error(error: StoreError) -> AppError {
    let (code, retryable) = match &error {
        StoreError::NoModel(_) => (ErrorCode::ModelMissing, false),
        StoreError::WrongModel(_) => (ErrorCode::ModelInvalid, false),
        _ => (ErrorCode::StoreWriteFailed, true),
    };
    AppError {
        code,
        message: format!("{error}。設定でモデルを用意してください"),
        retryable,
    }
}

fn store_error(error: StoreError) -> AppError {
    let code = match &error {
        StoreError::NoSession(_) => ErrorCode::NotFound,
        StoreError::NewerSchema { .. } | StoreError::NewerDictionary { .. } => ErrorCode::ReadOnly,
        _ => ErrorCode::StoreWriteFailed,
    };
    AppError {
        code,
        message: error.to_string(),
        retryable: code == ErrorCode::StoreWriteFailed,
    }
}
