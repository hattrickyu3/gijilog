//! 録った後の議事録：復旧、一覧、編集、書き出し直し、再生する音声の場所。
//!
//! 議事録を変える時は必ず書き手（`SessionActor`）を通す。いなければここで始める。

use std::fs;
use std::path::{Path, PathBuf};

use super::highlights::wants_text_worker;
use super::import::{with_suffix, IMPORTING_SUFFIX};
use super::{
    locked, model_error, recognition_threads, store_error, tell_settings, usable_save_root,
    MinutesService, OpenSession, Running,
};
use crate::actor::{
    app_error, ActorSettings, MemoReply, OnConflict, RelistenReply, SavedPlace, SectionReply,
    SegmentReply, SessionActor, SessionHandle,
};
use crate::domain::session::{SessionDoc, SessionState};
use crate::domain::time::ms_to_samples;
use crate::domain::view::{
    session_view, AppError, ErrorCode, ExportStatus, SessionSummary, SessionView,
};
use crate::domain::{DomainError, MemoId, SectionId, SegmentId, SessionId};
use crate::engine::worker::spawn_recognition_worker;
use crate::ports::{CoreEvent, Severity};
use crate::recording::recorder::RunningRecorder;
use crate::speech::segmenter::SegmenterConfig;
use crate::store::audio::playable_audio;
use crate::store::courses::normalize_course_name;
use crate::store::export::{AUDIO_NAME, MARKDOWN_NAME};
use crate::store::recovery::{recover_session, RecoveryTools};
use crate::store::session_list::{list_session, session_folders, session_name, LeftWork};
use crate::store::session_repo::{LoadedSession, SessionRepo};
use crate::store::StoreError;

/// モデルが無くて、残りの聞き取りを進められない時の知らせの印
pub const MODEL_NEEDED_CODE: &str = "MODEL_NEEDED";
/// 開けない議事録があった時の知らせの印
pub const SESSION_UNREADABLE_CODE: &str = "SESSION_UNREADABLE";
/// 消している途中のフォルダに付ける印。ID の形でなくなるので、一覧にも復旧にも出てこない
const DELETING_SUFFIX: &str = ".deleted";

impl MinutesService {
    // ---- 復旧（設計書 9.5） ----

    /// 約束：実際に復旧するのは、1回の起動につき1回だけ。2回目からは同じ答えを返す
    pub(super) fn recover_once(&self) -> Vec<String> {
        let mut recovered = locked(&self.recovered);
        recovered.get_or_insert_with(|| self.recover()).clone()
    }

    /// やり残しのある議事録の続きを始め、復旧した議事録の ID を返す。
    /// 1件が直せなくても、知らせてほかを続ける
    fn recover(&self) -> Vec<String> {
        self.remove_half_done();
        let mut recovered = Vec::new();
        let folders = session_folders(&self.sessions_folder()).unwrap_or_else(|error| {
            self.warn(SESSION_UNREADABLE_CODE, error.to_string(), None);
            Vec::new()
        });
        for folder in folders {
            let id = session_name(&folder).unwrap_or_default().to_owned();
            let found = list_session(&folder, &|course| self.courses.name_of(course)).found;
            let result = match found {
                Ok((_, LeftWork::None)) => Ok(false),
                Ok((_, LeftWork::Unwritten)) => self.writer(&id).map(|_| false),
                Ok((_, LeftWork::Interrupted))
                | Err(StoreError::Invalid { .. } | StoreError::NoSession(_)) => {
                    self.recover_one(&folder)
                }
                Err(error) => Err(store_error(error)),
            };
            match result {
                Ok(true) => recovered.push(id),
                Ok(false) => {}
                Err(error) => self.warn(
                    SESSION_UNREADABLE_CODE,
                    format!(
                        "開けない議事録がありました。記録は消さずに残しています。{}",
                        error.message
                    ),
                    Some(id),
                ),
            }
        }
        self.start_missing_workers();
        self.start_missing_voice_workers();
        recovered
    }

    /// 途中で終わった1件を直し、仕上げの続きを始める。記録も音声も無いフォルダなら `false`
    fn recover_one(&self, folder: &Path) -> Result<bool, AppError> {
        let doc = recover_session(
            folder,
            &mut RecoveryTools {
                detector: (self.ports.new_detector)().as_mut(),
                segmenter: SegmenterConfig::default(),
                ids: self.ports.actor.ids.as_ref(),
                clock: self.ports.actor.clock.as_ref(),
            },
        );
        match doc {
            Ok(Some(doc)) => self
                .open_writer(&mut locked(&self.running), doc)
                .map(|_| true),
            // 録音を始める前に落ちた跡。知らせるほどの中身が無い
            Ok(None) | Err(StoreError::NoSession(_)) => Ok(false),
            Err(error) => Err(store_error(error)),
        }
    }

    /// 前の起動で、消している途中か、取り込んでいる途中だったフォルダを消す。
    /// どちらも一覧に出ない物で、取り込みの元のファイルは別の所にそのままある
    fn remove_half_done(&self) {
        let Ok(entries) = fs::read_dir(self.sessions_folder()) else {
            return;
        };
        for path in entries.flatten().map(|entry| entry.path()) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let is_ours = [DELETING_SUFFIX, IMPORTING_SUFFIX]
                .iter()
                .filter_map(|suffix| name.strip_suffix(suffix))
                .any(|id| SessionId::new(id).is_ok());
            if is_ours {
                let _ = fs::remove_dir_all(&path);
            }
        }
    }

    pub(super) fn warn(&self, code: &str, message: String, session_id: Option<String>) {
        self.ports.actor.events.emit(CoreEvent::Alert {
            code: code.into(),
            message,
            severity: Severity::Warning,
            session_id,
        });
    }

    // ---- 書き手と認識係 ----

    /// 議事録の書き手。いなければファイルから読んで始める。
    ///
    /// 約束：探すところから始めるところまで、ほかの依頼を入れない（書き手が2人にならない）
    pub(super) fn writer(&self, session_id: &str) -> Result<SessionHandle, AppError> {
        let mut running = locked(&self.running);
        if let Some(session) = running.sessions.get(session_id) {
            return Ok(session.handle().clone());
        }
        let loaded = self.load(session_id)?;
        if loaded.read_only {
            return Err(store_error(StoreError::NewerSchema {
                found: u64::from(loaded.doc.schema_version()),
            }));
        }
        if loaded.doc.state() != SessionState::Ready {
            return Err(AppError {
                code: ErrorCode::InvalidState,
                message: "この議事録は、まだ復旧できていません。アプリを開き直してください".into(),
                retryable: false,
            });
        }
        self.open_writer(&mut running, loaded.doc)
    }

    pub(super) fn open_writer(
        &self,
        running: &mut Running,
        doc: SessionDoc,
    ) -> Result<SessionHandle, AppError> {
        let id = doc.id().to_string();
        let save_root = usable_save_root(&locked(&self.settings)).ok();
        let settings = ActorSettings {
            session_folder: self.sessions_folder().join(&id),
            save_root,
            course_name: self.course_name(&doc),
            app_version: self.config.app_version.clone(),
        };
        let session =
            SessionActor::start(doc, settings, self.ports.actor.clone()).map_err(store_error)?;
        let handle = session.handle().clone();
        tell_settings(&handle, &locked(&self.settings));
        running.sessions.insert(
            id.clone(),
            OpenSession {
                running: session,
                has_worker: false,
            },
        );
        // 前に読んだことのある議事録は、直すと作り直す
        if wants_text_worker(&handle) {
            self.read_when_ready(&id, &handle);
        } else if handle.progress().is_ok_and(|p| p.was_quoted) {
            self.quote_when_ready(&id, &handle);
        }
        Ok(handle)
    }

    /// 聞き取りの続きがあるのに認識係がいない議事録に、認識係を付ける。
    /// 使えるモデルが無ければ、何をすれば続くかを知らせる
    pub(super) fn start_missing_workers(&self) {
        let mut running = locked(&self.running);
        let is_waiting = |session: &OpenSession| {
            let progress = session.handle().progress();
            !session.has_worker && progress.is_ok_and(|p| p.has_pending_recognition)
        };
        for session in running.sessions.values_mut().filter(|s| is_waiting(s)) {
            if let Err(error) = self.attach_worker(session) {
                self.warn(
                    MODEL_NEEDED_CODE,
                    format!(
                        "文字にしていない音声が残っています。モデルを用意すると、自動で続きを文字にします。{}",
                        error.message
                    ),
                    None,
                );
                return;
            }
        }
    }

    fn attach_worker(&self, session: &mut OpenSession) -> Result<(), AppError> {
        if session.has_worker {
            return Ok(());
        }
        let settings = locked(&self.settings).clone();
        let model = self.known_model(settings.model_variant)?;
        let path = self
            .models
            .verified_path(&model.file())
            .map_err(model_error)?;
        let recognizer = self.load_recognizer(&path, model)?;
        let threads = recognition_threads(settings.recording_threads);
        spawn_recognition_worker(session.handle().clone(), recognizer, threads).map_err(|e| {
            AppError {
                code: ErrorCode::Internal,
                message: format!("聞き取りを始められませんでした（{e}）"),
                retryable: true,
            }
        })?;
        session.has_worker = true;
        Ok(())
    }

    // ---- 読む ----

    pub(super) fn load(&self, session_id: &str) -> Result<LoadedSession, AppError> {
        SessionRepo::new(&self.session_folder(session_id)?)
            .load()
            .map_err(store_error)
    }

    /// 約束：ID の形でない文字列は断る（ほかのフォルダを指せない）
    fn session_folder(&self, session_id: &str) -> Result<PathBuf, AppError> {
        let id = SessionId::new(session_id).map_err(app_error)?;
        Ok(self.sessions_folder().join(id.as_str()))
    }

    pub(super) fn live(&self, session_id: &str) -> Option<SessionHandle> {
        let running = locked(&self.running);
        running.sessions.get(session_id).map(|s| s.handle().clone())
    }

    pub(super) fn course_name(&self, doc: &SessionDoc) -> Option<String> {
        doc.course_id().and_then(|id| self.courses.name_of(id))
    }

    /// 議事録の一覧。新しい順。読めないものは除く（起動時に知らせてある）
    pub fn list_sessions(&self) -> Result<Vec<SessionSummary>, AppError> {
        // 見ている間に書き手が増えないようにする（書いている途中のファイルを読まない）
        let running = locked(&self.running);
        let mut listed: Vec<SessionSummary> = Vec::new();
        for folder in session_folders(&self.sessions_folder()).map_err(store_error)? {
            let id = session_name(&folder).unwrap_or_default();
            let summary = match running.sessions.get(id) {
                Some(session) => session.handle().summary().ok(),
                None => list_session(&folder, &|course| self.courses.name_of(course))
                    .found
                    .ok()
                    .map(|(summary, _)| summary),
            };
            listed.extend(summary);
        }
        // ID は作った時刻の順に大きくなる
        listed.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(listed)
    }

    /// 録音が使っている量（バイト）。アプリの中の記録と、書き出した2つのファイルの合計。
    ///
    /// 約束：保存先にある、ほかのファイルは数えない。読めない所は飛ばす
    pub fn storage_used(&self) -> Result<u64, AppError> {
        let size = |path: &Path| fs::metadata(path).map_or(0, |found| found.len());
        let mut used = 0;
        for folder in session_folders(&self.sessions_folder()).map_err(store_error)? {
            let files = fs::read_dir(&folder).into_iter().flatten().flatten();
            used += files.map(|file| size(&file.path())).sum::<u64>();
        }
        for listed in self.list_sessions()? {
            if let ExportStatus::Saved { folder, .. } | ExportStatus::Conflict { folder } =
                &listed.export_status
            {
                let folder = Path::new(folder);
                used += size(&folder.join(MARKDOWN_NAME)) + size(&folder.join(AUDIO_NAME));
            }
        }
        Ok(used)
    }

    /// 今までに使った授業の名前。新しい順
    pub fn course_names(&self) -> Result<Vec<String>, AppError> {
        let courses = self.courses.list().map_err(store_error)?;
        Ok(courses.into_iter().rev().map(|c| c.name).collect())
    }

    /// 議事録の全体。書き手がいればそこから、いなければファイルから読む
    pub fn session_view(&self, session_id: &str) -> Result<SessionView, AppError> {
        if let Some(handle) = self.live(session_id) {
            return handle.view();
        }
        let loaded = self.load(session_id)?;
        let method = locked(&self.settings).section_method;
        Ok(session_view(
            &loaded.doc,
            self.course_name(&loaded.doc).as_deref(),
            method,
            playable_audio(&loaded.doc).is_some(),
            loaded.read_only,
        ))
    }

    fn saved_place(&self, session_id: &str) -> Result<SavedPlace, AppError> {
        match self.live(session_id) {
            Some(handle) => handle.saved_place(),
            None => Ok(SavedPlace::of(&self.load(session_id)?.doc)),
        }
    }

    /// 再生する音声.wav の場所。無い、または長さが記録と違えば `None`。
    /// 仕上げが終わるまでも `None`（録音中の再生は、スピーカーの音がマイクに入る）
    pub fn playable_audio(&self, session_id: &str) -> Result<Option<PathBuf>, AppError> {
        Ok(self.saved_place(session_id)?.audio)
    }

    /// 書き出したフォルダ。今は無くなっていれば、その理由を返す
    pub fn saved_folder(&self, session_id: &str) -> Result<PathBuf, AppError> {
        let not_found = |message: String| AppError {
            code: ErrorCode::NotFound,
            message,
            retryable: false,
        };
        match self.saved_place(session_id)?.folder {
            Some(folder) if folder.is_dir() => Ok(folder),
            Some(folder) => Err(not_found(StoreError::ExportFolderGone(folder).to_string())),
            None => Err(not_found("この議事録は、まだ書き出していません".into())),
        }
    }

    // ---- 直す ----

    /// 人の編集。**ディスクに書けてから**成功を返す
    pub fn edit_segment(
        &self,
        session_id: &str,
        segment_id: &str,
        text: &str,
    ) -> Result<SegmentReply, AppError> {
        self.writer(session_id)?.edit(&line(segment_id)?, text)
    }

    /// 認識結果に戻す
    pub fn revert_segment(
        &self,
        session_id: &str,
        segment_id: &str,
    ) -> Result<SegmentReply, AppError> {
        self.writer(session_id)?.revert(&line(segment_id)?)
    }

    /// 行の話者を決める。空なら話者なし
    pub fn set_speaker(
        &self,
        session_id: &str,
        segment_id: &str,
        name: &str,
    ) -> Result<SegmentReply, AppError> {
        self.writer(session_id)?
            .set_speaker(&line(segment_id)?, name)
    }

    /// 聞き取りに失敗した行を、もう一度認識待ちにする。
    ///
    /// 約束：聞き取れる準備（モデル）が無ければ、行を変えずに断る
    pub fn retry_segment(
        &self,
        session_id: &str,
        segment_id: &str,
    ) -> Result<SegmentReply, AppError> {
        let id = line(segment_id)?;
        self.listening_writer(session_id)?.retry(&id)
    }

    /// 今の辞書で、聞き取りからやり直す。人が直した行は変えない（設計書 Phase 2 の 6.5）。
    ///
    /// 約束：聞き取れる準備（モデル・音声）が無ければ、何も変えずに断る
    pub fn relisten(&self, session_id: &str) -> Result<RelistenReply, AppError> {
        let entries = self.dictionary_words()?;
        self.listening_writer(session_id)?.relisten(entries)
    }

    /// 認識係のいる書き手。モデルが無ければ断る
    fn listening_writer(&self, session_id: &str) -> Result<SessionHandle, AppError> {
        let handle = self.writer(session_id)?;
        if let Some(session) = locked(&self.running).sessions.get_mut(session_id) {
            self.attach_worker(session)?;
        }
        Ok(handle)
    }

    /// 区切りを足す。`at_ms` が無ければ、録音の「今の位置」に入れる
    pub fn add_section(
        &self,
        session_id: &str,
        at_ms: Option<u64>,
        title: &str,
    ) -> Result<SectionReply, AppError> {
        let handle = self.writer(session_id)?;
        let reply = match at_ms {
            Some(at_ms) => handle.add_section(at_ms, title),
            None => {
                let now = self.with_recorder(session_id, RunningRecorder::position)?;
                handle.add_section_now(now, title)
            }
        }?;
        self.quote_when_ready(session_id, &handle);
        Ok(reply)
    }

    /// 区切りの候補を認める
    pub fn accept_section_hint(
        &self,
        session_id: &str,
        at_ms: u64,
    ) -> Result<SectionReply, AppError> {
        let handle = self.writer(session_id)?;
        let reply = handle.accept_section_hint(at_ms)?;
        self.quote_when_ready(session_id, &handle);
        Ok(reply)
    }

    /// 区切りの候補を断る
    pub fn decline_section_hint(&self, session_id: &str, at_ms: u64) -> Result<u64, AppError> {
        self.writer(session_id)?.decline_section_hint(at_ms)
    }

    /// 区切りを、`at_ms` に始まる行の前へ動かす
    pub fn move_section(
        &self,
        session_id: &str,
        section_id: &str,
        at_ms: u64,
    ) -> Result<u64, AppError> {
        let handle = self.writer(session_id)?;
        let rev = handle.move_section(&section(section_id)?, at_ms)?;
        self.quote_when_ready(session_id, &handle);
        Ok(rev)
    }

    pub fn rename_section(
        &self,
        session_id: &str,
        section_id: &str,
        title: &str,
    ) -> Result<u64, AppError> {
        self.writer(session_id)?
            .rename_section(&section(section_id)?, title)
    }

    pub fn remove_section(&self, session_id: &str, section_id: &str) -> Result<u64, AppError> {
        self.writer(session_id)?
            .remove_section(&section(section_id)?)
    }

    /// 自分のメモを足す。`at_ms` が無ければ、録音の「今の位置」に入れる
    pub fn add_memo(
        &self,
        session_id: &str,
        at_ms: Option<u64>,
        text: &str,
    ) -> Result<MemoReply, AppError> {
        let handle = self.writer(session_id)?;
        let at_sample = match at_ms {
            Some(at_ms) => ms_to_samples(at_ms),
            None => self.with_recorder(session_id, RunningRecorder::position)?,
        };
        handle.add_memo(at_sample, text)
    }

    pub fn remove_memo(&self, session_id: &str, memo_id: &str) -> Result<u64, AppError> {
        let id = MemoId::new(memo_id).map_err(app_error)?;
        self.writer(session_id)?.remove_memo(&id)
    }

    /// 題名と授業を変える。授業は、同じ名前があればそれに、無ければ新しく足して結び付ける
    pub fn rename_session(
        &self,
        session_id: &str,
        title: &str,
        course_name: Option<&str>,
    ) -> Result<SessionSummary, AppError> {
        let name = normalize_course_name(course_name.unwrap_or("")).map_err(app_error)?;
        let handle = self.writer(session_id)?;
        let course = match name {
            Some(name) => Some((self.course_named(&name)?, name)),
            None => None,
        };
        let summary = handle.rename(title, course)?;
        // 授業が替わると、使う辞書も替わる（録音の途中だけ）
        self.tell_dictionary();
        Ok(summary)
    }

    // ---- 書き出す・消す ----

    /// 完了した議事録を書き出し直す（設計書 7.3・9.4）
    pub fn export_session(
        &self,
        session_id: &str,
        on_conflict: OnConflict,
    ) -> Result<ExportStatus, AppError> {
        let handle = self.writer(session_id)?;
        let save_root = usable_save_root(&locked(&self.settings)).ok();
        handle.export(on_conflict, save_root)
    }

    /// アプリ内の記録を消す。保存先の2ファイルには触らない。
    ///
    /// 約束：録音中・仕上げ中なら断る。消している途中で落ちても、次の起動で残りを消す
    pub fn delete_session(&self, session_id: &str) -> Result<(), AppError> {
        let folder = self.session_folder(session_id)?;
        let mut running = locked(&self.running);
        let is_recording = running
            .recording
            .as_ref()
            .is_some_and(|r| r.session_id == session_id);
        let is_finishing = running
            .sessions
            .get(session_id)
            .is_some_and(OpenSession::is_finishing);
        if is_recording || is_finishing {
            return Err(AppError {
                code: ErrorCode::InvalidState,
                message: "録音か仕上げの途中です。終わってから消してください".into(),
                retryable: false,
            });
        }
        if !folder.is_dir() {
            return Err(app_error(DomainError::NotFound("議事録".into())));
        }
        if let Some(session) = running.sessions.remove(session_id) {
            session.running.shutdown();
        }
        let doomed = with_suffix(&folder, DELETING_SUFFIX);
        fs::rename(&folder, &doomed).map_err(|e| AppError {
            code: ErrorCode::StoreWriteFailed,
            message: format!("消せませんでした。少し待って、もう一度試してください（{e}）"),
            retryable: true,
        })?;
        let _ = fs::remove_dir_all(&doomed);
        self.forget_ai_reads(session_id);
        Ok(())
    }
}

pub(super) fn line(raw: &str) -> Result<SegmentId, AppError> {
    SegmentId::new(raw).map_err(app_error)
}

fn section(raw: &str) -> Result<SectionId, AppError> {
    SectionId::new(raw).map_err(app_error)
}
