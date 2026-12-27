//! 話者分別：モデルの用意、話者係を付ける・帰す、まとまりに名前を付ける（設計書 Phase 2 の 5章）。
//!
//! 約束：ここの失敗で、録音と文字起こしを止めない。話者の機能だけが休む

use serde::Serialize;

use super::library::line;
use super::{locked, model_error, DownloadProgress, MinutesService, ModelState, OpenSession};
use crate::actor::{SessionHandle, SPEAKERS_UNAVAILABLE_CODE};
use crate::domain::view::{AppError, ErrorCode};
use crate::engine::voices::{spawn_voice_worker, PrepareSpeaker};
use crate::store::models::ModelFile;

/// 声を聞き分けるモデルの様子
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct SpeakerModelStatus {
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub bytes: u64,
    pub state: ModelState,
}

impl MinutesService {
    pub fn speaker_model_status(&self) -> SpeakerModelStatus {
        let model = &self.config.speaker_model;
        SpeakerModelStatus {
            bytes: model.bytes,
            state: self.file_state(model),
        }
    }

    /// 声を聞き分けるモデルを取得する。終わるまで戻らない。約束は `download_model` と同じ
    pub fn download_speaker_model(
        &self,
        on_progress: &mut dyn FnMut(DownloadProgress),
    ) -> Result<SpeakerModelStatus, AppError> {
        self.download_file(&self.config.speaker_model, on_progress)?;
        self.start_missing_voice_workers();
        Ok(self.speaker_model_status())
    }

    /// 取得を取りやめる。取得していなければ何もしない
    pub fn cancel_speaker_model_download(&self) {
        self.cancel_download(&self.config.speaker_model);
    }

    /// 録り終えた議事録の話者を、音声から分ける。人に頼まれた時だけ呼ぶ。返すのは変更の後の番号。
    ///
    /// 約束：モデルか音声が無ければ、何も変えずに断る。もう分けてあれば断る
    pub fn separate_speakers(&self, session_id: &str) -> Result<u64, AppError> {
        self.models
            .verified_path(&self.config.speaker_model)
            .map_err(model_error)?;
        if self.playable_audio(session_id)?.is_none() {
            return Err(AppError {
                code: ErrorCode::NotFound,
                message: "音声.wav が見つからないので、話者を分けられません".into(),
                retryable: false,
            });
        }
        let handle = self.writer(session_id)?;
        self.attach_voice_worker(session_id, &handle)
    }

    /// その行と同じ番号の行ぜんぶに、名前を付ける。空なら番号に戻す
    pub fn name_speaker(
        &self,
        session_id: &str,
        segment_id: &str,
        name: &str,
    ) -> Result<u64, AppError> {
        self.writer(session_id)?
            .name_speaker(&line(segment_id)?, name)
    }

    /// 自動で話者を分けてよいか。設定がオンで、モデルがある時だけ
    fn separates_automatically(&self) -> bool {
        locked(&self.settings).separate_speakers
            && self.models.look(&self.config.speaker_model) == ModelFile::Present
    }

    /// 話者係を付けて始める
    fn attach_voice_worker(
        &self,
        session_id: &str,
        handle: &SessionHandle,
    ) -> Result<u64, AppError> {
        let path = self
            .models
            .verified_path(&self.config.speaker_model)
            .map_err(model_error)?;
        let rev = handle.begin_voices(self.config.speaker_model.sha256)?;
        let load = self.ports.load_speaker.clone();
        let prepare: Box<PrepareSpeaker> = Box::new(move || load(&path));
        spawn_voice_worker(
            handle.clone(),
            session_id.to_owned(),
            prepare,
            (self.ports.new_detector)(),
            self.work_turns.clone(),
        )
        .map_err(|e| {
            handle.stop_voices();
            AppError {
                code: ErrorCode::Internal,
                message: format!("話者を分ける処理を始められませんでした（{e}）"),
                retryable: true,
            }
        })?;
        Ok(rev)
    }

    /// 録音を始めた議事録に、できれば話者係を付ける。付けられなくても録音は続ける
    pub(super) fn separate_live(&self, session_id: &str, handle: &SessionHandle) {
        if !self.separates_automatically() {
            return;
        }
        if let Err(error) = self.attach_voice_worker(session_id, handle) {
            self.warn(
                SPEAKERS_UNAVAILABLE_CODE,
                format!(
                    "話者を分けられません。録音と文字起こしは、いつもどおり使えます。{}",
                    error.message
                ),
                Some(session_id.to_owned()),
            );
        }
    }

    /// 録音中の議事録と、整理の途中の議事録に、いなければ話者係を付ける
    pub(super) fn start_missing_voice_workers(&self) {
        if !self.separates_automatically() {
            return;
        }
        let waiting: Vec<(String, SessionHandle)> = locked(&self.running)
            .sessions
            .iter()
            .filter(|(_, session)| needs_voice_worker(session))
            .map(|(id, session)| (id.clone(), session.handle().clone()))
            .collect();
        for (id, handle) in waiting {
            self.separate_live(&id, &handle);
        }
    }

    /// 話者を分ける設定が変わった。オフなら、今の話者係を帰す（途中の番号は残る）
    pub(super) fn follow_speaker_setting(&self) {
        if locked(&self.settings).separate_speakers {
            self.start_missing_voice_workers();
        } else {
            for session in locked(&self.running).sessions.values() {
                session.handle().stop_voices();
            }
        }
    }
}

fn needs_voice_worker(session: &OpenSession) -> bool {
    session.handle().progress().is_ok_and(|progress| {
        !progress.has_voice_worker
            && (progress.has_unsettled_speakers || progress.state.is_open_for_recording())
    })
}
