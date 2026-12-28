//! 音声ファイルの取り込み：選ばれたファイルから、録音した物と同じ形の議事録を作る。
//!
//! たとえると、下書き用の机で全部そろえてから、本棚に1回で差し込む。そろう前に落ちたり
//! 取りやめたりしても、本棚には何も増えない。差し込んだ後は、録音を停止した議事録と同じ道
//! （仕上げ・復旧・再生・直し）を通る。

use std::fs;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::{
    already_recording, locked, model_error, retire_ready_sessions, store_error, usable_save_root,
    MinutesService,
};
use crate::actor::app_error;
use crate::domain::session::{title_from_file_name, SessionDoc, TrackSource};
use crate::domain::view::{AppError, ErrorCode, SessionView};
use crate::domain::SegmentId;
use crate::speech::segmenter::SegmenterConfig;
use crate::store::atomic::rename_with_retry;
use crate::store::audio::{AudioReader, WORKING_AUDIO_NAME};
use crate::store::audio_file::{convert_to_working, AudioFileError};
use crate::store::recovery::cut_audio;
use crate::store::save_root::NEEDED_FREE_BYTES;
use crate::store::session_repo::SessionRepo;
use crate::store::IoContext;

/// 取り込んだファイルに、読めない所があった時の知らせの印
pub const IMPORT_DAMAGED_CODE: &str = "IMPORT_DAMAGED";
/// 下書きのフォルダに付ける印。ID の形でなくなるので、一覧にも復旧にも出てこない
pub(super) const IMPORTING_SUFFIX: &str = ".importing";

/// 取り込みの番。捨てると、次の取り込みを始められる
struct ImportTurn<'a> {
    service: &'a MinutesService,
    is_cancelled: Arc<AtomicBool>,
}

impl Drop for ImportTurn<'_> {
    fn drop(&mut self) {
        *locked(&self.service.importing) = None;
    }
}

/// 下書きのフォルダ。本棚に移す前に捨てると、中身ごと消える
struct Draft(PathBuf);

impl Drop for Draft {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0); // 移した後なら、もう無い
    }
}

impl MinutesService {
    /// 音声ファイルから議事録を1件作り、聞き取りを始める。取りやめたら `None`。
    ///
    /// 約束：
    ///   - 返るのは、音声を写して区切り終えた時。文字は、この後1行ずつ届く
    ///   - 失敗か取りやめなら、議事録もフォルダも残らない。元のファイルは読むだけで変えない
    ///   - 名前は、元のファイルの名前。日時は、取り込んだ時
    ///   - 録音中と、ほかの取り込みの途中は断る。モデルか保存先が無い時も断る。マイクは要らない
    ///   - `on_progress` には、進んだ割合（0〜100）が、増える順に届く
    pub fn import_audio(
        &self,
        source: &Path,
        on_progress: &mut dyn FnMut(u8),
    ) -> Result<Option<SessionView>, AppError> {
        let turn = self.begin_import()?;
        {
            let settings = locked(&self.settings).clone();
            let model = self.known_model(settings.model_variant)?;
            self.models
                .verified_path(&model.file())
                .map_err(model_error)?;
            usable_save_root(&settings)?;
            self.require_free_space(NEEDED_FREE_BYTES)?;
        }
        let doc = self.new_doc(&imported_title(source), None, imported_from(source))?;
        let folder = self.sessions_folder().join(doc.id().as_str());
        let draft = Draft(with_suffix(&folder, IMPORTING_SUFFIX));
        fs::create_dir_all(&draft.0)
            .at("取り込みの準備", &draft.0)
            .map_err(store_error)?;

        let is_cancelled = || turn.is_cancelled.load(Ordering::Relaxed);
        // 壊れたファイルで読み解く部品が落ちても、アプリは続ける
        let converted = catch_unwind(AssertUnwindSafe(|| {
            convert_to_working(source, &draft.0, on_progress, &is_cancelled)
        }))
        .unwrap_or(Err(AudioFileError::Unsupported));
        let converted = match converted {
            Ok(converted) => converted,
            Err(AudioFileError::Cancelled) => return Ok(None),
            Err(error) => return Err(import_error(error)),
        };
        let doc = self.fill_doc(doc, &draft.0, converted.samples)?;
        if is_cancelled() {
            return Ok(None);
        }
        rename_with_retry(&draft.0, &folder)
            .at("取り込んだ音声の登録", &folder)
            .map_err(store_error)?;
        self.open_imported(doc, converted.is_damaged).map(Some)
    }

    /// 取り込みを取りやめる。取り込んでいなければ何もしない
    pub fn cancel_import(&self) {
        if let Some(flag) = locked(&self.importing).as_ref() {
            flag.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn is_importing(&self) -> bool {
        locked(&self.importing).is_some()
    }

    fn begin_import(&self) -> Result<ImportTurn<'_>, AppError> {
        let mut running = locked(&self.running);
        if running.recording.is_some() {
            return Err(already_recording());
        }
        let mut importing = locked(&self.importing);
        if importing.is_some() {
            return Err(AppError {
                code: ErrorCode::InvalidState,
                message: "ほかの音声ファイルを取り込んでいます。終わってから選んでください".into(),
                retryable: true,
            });
        }
        // 続けて取り込んでも、終わった議事録のモデルがメモリに溜まらないようにする
        retire_ready_sessions(&mut running);
        let is_cancelled = Arc::<AtomicBool>::default();
        *importing = Some(is_cancelled.clone());
        Ok(ImportTurn {
            service: self,
            is_cancelled,
        })
    }

    /// 写した音声を区切り、録音を停止した時と同じ形にして、下書きのフォルダに保存する
    fn fill_doc(
        &self,
        mut doc: SessionDoc,
        draft: &Path,
        samples: u64,
    ) -> Result<SessionDoc, AppError> {
        self.give_dictionary(&mut doc);
        let mut audio =
            AudioReader::open_pcm(&draft.join(WORKING_AUDIO_NAME)).map_err(store_error)?;
        let cuts = cut_audio(
            &mut audio,
            0,
            (self.ports.new_detector)().as_mut(),
            SegmenterConfig::default(),
        )
        .map_err(store_error)?;
        for cut in cuts {
            SegmentId::new(self.ports.actor.ids.next_id())
                .and_then(|id| doc.append_segment(id, cut.range, cut.reason))
                .map_err(app_error)?;
        }
        doc.begin_finalizing(samples).map_err(app_error)?;
        SessionRepo::new(draft).save(&doc).map_err(store_error)?;
        Ok(doc)
    }

    /// 登録した議事録の書き手と係を始める。係を付けられなくても、議事録は残り、続きは後で進む
    fn open_imported(&self, doc: SessionDoc, is_damaged: bool) -> Result<SessionView, AppError> {
        let id = doc.id().to_string();
        let opened = self.open_writer(&mut locked(&self.running), doc);
        let handle = opened.inspect_err(|_| {
            // 今写したばかりの物で、元のファイルは別の所にある
            let _ = fs::remove_dir_all(self.sessions_folder().join(&id));
        })?;
        self.separate_live(&id, &handle);
        self.start_missing_workers();
        if is_damaged {
            self.warn(
                IMPORT_DAMAGED_CODE,
                "選んだ音声ファイルに、読めない所がありました。読めた所だけを取り込んでいます。元のファイルを再生して、最後まで聞けるか確かめてください".into(),
                Some(id),
            );
        }
        handle.view()
    }
}

fn imported_title(source: &Path) -> String {
    title_from_file_name(&source.file_stem().unwrap_or_default().to_string_lossy())
}

fn imported_from(source: &Path) -> TrackSource {
    TrackSource::File {
        file_name: source
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
    }
}

pub(super) fn with_suffix(folder: &Path, suffix: &str) -> PathBuf {
    let mut name = folder.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn import_error(error: AudioFileError) -> AppError {
    let (code, retryable) = match error {
        AudioFileError::Store(error) => return store_error(error),
        AudioFileError::Unreadable(_) => (ErrorCode::NotFound, true),
        _ => (ErrorCode::InvalidInput, false),
    };
    AppError {
        code,
        message: error.to_string(),
        retryable,
    }
}
