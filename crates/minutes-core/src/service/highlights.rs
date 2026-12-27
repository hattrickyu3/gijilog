//! 文を読んで作るもの（重要な発言と、話題の変わり目と、区切りの代表文）：モデルの用意、文を読む係を付ける・帰す、
//! 重要な発言を人が「残す」「外す」（設計書 Phase 2 の 7.3・7.4節）。
//!
//! 約束：ここの失敗で、録音と文字起こしを止めない。端末の外へは何も送らない

use std::sync::Arc;

use serde::Serialize;

use super::library::line;
use super::{locked, model_error, DownloadProgress, MinutesService, ModelState};
use crate::actor::{SessionHandle, HIGHLIGHTS_UNAVAILABLE_CODE};
use crate::domain::view::{AppError, ErrorCode};
use crate::engine::texts::{spawn_text_worker, PrepareText, TextNeeds};
use crate::store::models::ModelFile;

/// 文を読むモデルの様子。2つのファイル（重みと語の表）を合わせて1つに見せる
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct TextModelStatus {
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub bytes: u64,
    pub state: ModelState,
}

impl MinutesService {
    pub fn text_model_status(&self) -> TextModelStatus {
        let files = &self.config.text_model;
        let states = files.map(|file| self.file_state(&file));
        let has = |state| states.contains(&state);
        TextModelStatus {
            bytes: files.iter().map(|file| file.bytes).sum(),
            state: if has(ModelState::Downloading) {
                ModelState::Downloading
            } else if has(ModelState::Invalid) {
                ModelState::Invalid
            } else if has(ModelState::Absent) {
                ModelState::Absent
            } else {
                ModelState::Ready
            },
        }
    }

    /// 文を読むモデルを取得する。終わるまで戻らない。約束は `download_model` と同じ。
    /// もう正しくそろっているファイルは、取り直さない
    pub fn download_text_model(
        &self,
        on_progress: &mut dyn FnMut(DownloadProgress),
    ) -> Result<TextModelStatus, AppError> {
        let files = self.config.text_model;
        let total_bytes = files.iter().map(|file| file.bytes).sum();
        let mut done = 0;
        for file in &files {
            if self.models.verified_path(file).is_err() {
                self.download_file(file, &mut |progress| {
                    on_progress(DownloadProgress {
                        received_bytes: done + progress.received_bytes,
                        total_bytes,
                    });
                })?;
                if self.models.look(file) != ModelFile::Present {
                    break; // 人が取りやめた
                }
            }
            done += file.bytes;
        }
        self.start_missing_text_workers();
        Ok(self.text_model_status())
    }

    /// 取得を取りやめる。取得していなければ何もしない
    pub fn cancel_text_model_download(&self) {
        for file in &self.config.text_model {
            self.cancel_download(file);
        }
    }

    /// 録り終えた議事録から、重要な発言を選ぶ。人に頼まれた時だけ呼ぶ。計算は裏で進む。
    /// 区切りの代表文も一緒に選ぶ。選び方が「話の中身」なら、区切りの候補も付け直す
    ///
    /// 約束：モデルが無ければ、何も変えずに断る
    pub fn pick_highlights(&self, session_id: &str) -> Result<(), AppError> {
        for file in &self.config.text_model {
            self.models.verified_path(file).map_err(model_error)?;
        }
        let handle = self.writer(session_id)?;
        self.attach_text_worker(session_id, &handle, reads_all(true))
    }

    /// 行を重要な発言に「残す」「外す」。`None` なら自動に任せる
    pub fn choose_highlight(
        &self,
        session_id: &str,
        segment_id: &str,
        keep: Option<bool>,
    ) -> Result<u64, AppError> {
        self.writer(session_id)?
            .choose_highlight(&line(segment_id)?, keep)
    }

    fn has_text_model(&self) -> bool {
        let mut files = self.config.text_model.iter();
        files.all(|file| self.models.look(file) == ModelFile::Present)
    }

    /// 文を読む係を付ける。もういれば、頼みごとを足すだけ。
    /// 係は、録音と文字起こしと話者の整理が済むまで待つので、録音の始まりに付けてよい
    fn attach_text_worker(
        &self,
        session_id: &str,
        handle: &SessionHandle,
        wanted: TextNeeds,
    ) -> Result<(), AppError> {
        if !handle.begin_text(wanted)? {
            return Ok(());
        }
        let (models, load) = (self.models.clone(), self.ports.load_text.clone());
        let files = self.config.text_model;
        // 照合と読み込みは係の中で行い、録音の開始も画面も待たせない
        let prepare: Box<PrepareText> = Box::new(move || {
            let path = |at: usize| models.verified_path(&files[at]);
            match (path(0), path(1)) {
                (Ok(weights), Ok(words)) => load(&weights, &words),
                (Err(error), _) | (_, Err(error)) => Err(format!("{error}。")),
            }
        });
        spawn_text_worker(
            handle.clone(),
            session_id.to_owned(),
            files[0].sha256,
            prepare,
            Arc::clone(&self.work_turns),
        )
        .map(drop)
        .map_err(|e| {
            handle.stop_text();
            AppError {
                code: ErrorCode::Internal,
                message: format!("文を読む処理を始められませんでした（{e}）"),
                retryable: true,
            }
        })
    }

    /// できれば文を読む係を付ける。付けられなくても、ほかは続ける
    pub(super) fn read_when_ready(&self, session_id: &str, handle: &SessionHandle) {
        let picks = locked(&self.settings).pick_highlights;
        self.try_reading(session_id, handle, reads_all(picks));
    }

    /// 人が区切りを置いたか動かした。代表文だけを選ぶ。
    /// 読んだことの無い古い議事録でも、重要な発言や候補の場所は、頼まれるまで変えない
    pub(super) fn quote_when_ready(&self, session_id: &str, handle: &SessionHandle) {
        self.try_reading(session_id, handle, TextNeeds::ONLY_QUOTES);
    }

    fn try_reading(&self, session_id: &str, handle: &SessionHandle, wanted: TextNeeds) {
        if !self.has_text_model() {
            return;
        }
        if let Err(error) = self.attach_text_worker(session_id, handle, wanted) {
            self.warn(
                HIGHLIGHTS_UNAVAILABLE_CODE,
                error.message,
                Some(session_id.to_owned()),
            );
        }
    }

    /// 書き手のいる議事録のうち、録音中・仕上げ中のものと、前に読んだことのあるものに、係を付ける。
    /// 読んだことの無い古い議事録は、人が頼むまで何もしない
    pub(super) fn start_missing_text_workers(&self) {
        let waiting: Vec<(String, SessionHandle)> = locked(&self.running)
            .sessions
            .iter()
            .filter(|(_, session)| wants_text_worker(session.handle()))
            .map(|(id, session)| (id.clone(), session.handle().clone()))
            .collect();
        for (id, handle) in waiting {
            self.read_when_ready(&id, &handle);
        }
    }

    /// 重要な発言を自動で選ぶ設定が変わった。オフなら、選ぶのをやめる（もう選んだものは残る）
    pub(super) fn follow_highlight_setting(&self) {
        if locked(&self.settings).pick_highlights {
            self.start_missing_text_workers();
        } else {
            for session in locked(&self.running).sessions.values() {
                session.handle().stop_picking();
            }
        }
    }
}

/// 文を読んで作るものの全部。重要な発言は、頼まれた時か、設定がオンの時だけ
fn reads_all(picks_highlights: bool) -> TextNeeds {
    TextNeeds {
        highlights: picks_highlights,
        topic_turns: true,
        section_quotes: true,
    }
}

pub(super) fn wants_text_worker(handle: &SessionHandle) -> bool {
    use crate::domain::session::SessionState;
    let progress = handle.progress();
    progress.is_ok_and(|progress| progress.was_read || progress.state != SessionState::Ready)
}
