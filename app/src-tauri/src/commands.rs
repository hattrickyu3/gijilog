//! 画面から呼べる命令（設計書 7.3 の 1A と、7.4 の 1B）。
//!
//! 約束：
//!   - 判断はしない。`MinutesService` に渡し、返事をそのまま返す
//!   - 画面からファイルのパスを受け取らない。選ぶ窓は Rust 側が開く
//!   - すべて画面とは別のスレッドで動く（`async`）。待っても画面は固まらない

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use minutes_core::actor::{
    CorrectionReply, MemoReply, OnConflict, ReapplyReply, RelistenReply, SectionReply, SegmentReply,
};
use minutes_core::correction::rules::CorrectionPreview;
use minutes_core::correction::suggest::{CorrectionSuggestion, WordChange};
use minutes_core::domain::summary::SummaryScope;
use minutes_core::domain::view::{AppError, ErrorCode, ExportStatus, SessionSummary, SessionView};
use minutes_core::engine::catalog::ModelVariant;
use minutes_core::ports::{CoreEvent, EventSink, Severity};
use minutes_core::recording::mic::MicInfo;
#[cfg(windows)]
use minutes_core::service::{AiLinkView, AiReadView};
use minutes_core::service::{
    Bootstrap, DictionaryCandidate, DictionaryEntryInput, DictionaryEntryView, DownloadProgress,
    LineSpan, MinutesService, ModelStatus, RecordingRequest, SpeakerModelStatus, TextModelStatus,
};
use minutes_core::store::audio_file::AUDIO_EXTENSIONS;
use minutes_core::store::save_root::SaveRootCheck;
#[cfg(windows)]
use minutes_core::store::settings::AiPeerKind;
use minutes_core::store::settings::{Settings, SettingsPatch};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};
#[cfg(windows)]
use tauri_plugin_dialog::{DialogExt, FilePath};

#[cfg(windows)]
use crate::ai_link::AiDoor;
#[cfg(target_os = "android")]
use crate::phone::Phone;
use crate::system;
#[cfg(windows)]
use crate::windows;

/// アプリの中身
pub struct Running {
    pub service: Arc<MinutesService>,
    #[cfg(windows)]
    pub ai_door: AiDoor,
    /// 開いた時にうまくいかなかったこと。画面ができてから、1回だけ知らせる
    pub troubles: Mutex<Vec<AppError>>,
    /// 前の置き場のまま動いている間、前の版のアプリと同時に書かないために持つ
    #[cfg(windows)]
    pub _old_app_stopped: Option<windows::OldAppStopped>,
}

/// アプリの中身。データの置き場を開けなかった時は、その理由を持つ。
///
/// 約束：
///   - 前の版からの引っ越しは長くかかることがあるので、画面とは別のスレッドで開く
///   - 画面からの命令は、開き終わるまで待つ。窓の出来事は待たない（`if_open`）
#[derive(Default)]
pub struct Core(OnceLock<Result<Running, AppError>>);

impl Core {
    /// 開いた結果を入れる。呼ぶのは起動時の1回だけ
    pub fn set(&self, opened: Result<Running, AppError>) {
        let _ = self.0.set(opened);
    }

    /// 開き終わっていて、使える時だけ返す
    pub fn if_open(&self) -> Option<&Running> {
        self.0.get()?.as_ref().ok()
    }

    fn running(&self) -> Result<&Running, AppError> {
        self.0.wait().as_ref().map_err(Clone::clone)
    }

    fn service(&self) -> Result<&MinutesService, AppError> {
        self.running().map(|running| running.service.as_ref())
    }
}

type Answer<T> = Result<T, AppError>;

#[tauri::command(async)]
pub fn app_bootstrap(app: AppHandle, core: State<Core>) -> Answer<Bootstrap> {
    let running = core.running()?;
    let mut troubles = running
        .troubles
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    for error in troubles.drain(..) {
        system::ToWindow(app.clone()).emit(CoreEvent::alert(error, Severity::Warning, None));
    }
    drop(troubles);
    Ok(running.service.bootstrap())
}

// ---- AI とつなぐ ----

#[cfg(windows)]
#[tauri::command(async)]
pub fn ai_link_get(core: State<Core>) -> Answer<AiLinkView> {
    core.service()?.ai_link_view()
}

/// オンにすると、つないだ AI が議事録を読めるようになる。**説明を見せてから呼ぶ**
#[cfg(windows)]
#[tauri::command(async)]
pub fn ai_link_turn(core: State<Core>, is_on: bool) -> Answer<()> {
    core.running()?.ai_door.turn(is_on)
}

/// つなぐ部品を作る。返すのは、AI の側に貼る文字。ファイルを渡す相手なら、そのフォルダを開いて null を返す
#[cfg(windows)]
#[tauri::command(async)]
pub fn ai_connect(core: State<Core>, kind: AiPeerKind) -> Answer<Option<String>> {
    let made = core.running()?.ai_door.connect(kind)?;
    if made.paste.is_none() {
        windows::hand_over(&made.file).map_err(cannot_open)?;
    }
    Ok(made.paste)
}

#[cfg(windows)]
#[tauri::command(async)]
pub fn ai_disconnect(core: State<Core>, kind: AiPeerKind) -> Answer<()> {
    core.running()?.ai_door.disconnect(kind)
}

/// その議事録を AI が読んだ記録。新しい順
#[cfg(windows)]
#[tauri::command(async)]
pub fn ai_reads(core: State<Core>, session_id: String) -> Answer<Vec<AiReadView>> {
    core.service()?.ai_reads_of(&session_id)
}

// ---- 設定と録音 ----

#[tauri::command(async)]
pub fn settings_update(core: State<Core>, patch: SettingsPatch) -> Answer<Settings> {
    core.service()?.update_settings(patch)
}

#[cfg(windows)]
#[tauri::command(async)]
pub fn save_root_pick(app: AppHandle, core: State<Core>) -> Answer<Option<SaveRootCheck>> {
    let service = core.service()?;
    let picked = in_front_of_window(&app)
        .set_title("議事録の保存先を選ぶ")
        .blocking_pick_folder();
    picked
        .map(|folder| service.use_save_root(&local_path(folder)?))
        .transpose()
}

#[tauri::command(async)]
pub fn save_root_use_default(core: State<Core>) -> Answer<SaveRootCheck> {
    core.service()?.use_default_save_root()
}

#[cfg(windows)]
#[tauri::command(async)]
pub fn model_import(
    app: AppHandle,
    core: State<Core>,
    variant: ModelVariant,
) -> Answer<Option<ModelStatus>> {
    let service = core.service()?;
    let picked = in_front_of_window(&app)
        .set_title("聞き取りモデルのファイルを選ぶ")
        .add_filter("聞き取りモデル（.safetensors）", &["safetensors"])
        .blocking_pick_file();
    picked
        .map(|file| service.import_model(variant, &local_path(file)?))
        .transpose()
}

/// モデルを取得する。受け取るだけで、利用者の物は送らない
#[tauri::command(async)]
pub fn model_download(
    core: State<Core>,
    variant: ModelVariant,
    on_progress: Channel<DownloadProgress>,
) -> Answer<ModelStatus> {
    core.service()?.download_model(variant, &mut |progress| {
        // 画面が受け取れなくても、取得は続ける
        let _ = on_progress.send(progress);
    })
}

#[tauri::command(async)]
pub fn model_download_cancel(core: State<Core>, variant: ModelVariant) -> Answer<()> {
    core.service()?.cancel_model_download(variant);
    Ok(())
}

#[tauri::command(async)]
pub fn model_select(core: State<Core>, variant: ModelVariant) -> Answer<Vec<ModelStatus>> {
    core.service()?.select_model(variant)
}

#[tauri::command(async)]
pub fn mic_list(core: State<Core>) -> Answer<Vec<MicInfo>> {
    core.service()?.list_mics()
}

/// Windows では、マイクを開いた時に、使えるかどうかが分かる
#[cfg(windows)]
fn ask_mic(_: &AppHandle) -> Answer<()> {
    Ok(())
}

/// Android では、開く前に許可をもらう。前に許していれば、何も出ない
#[cfg(target_os = "android")]
fn ask_mic(app: &AppHandle) -> Answer<()> {
    app.state::<Phone>().ask_mic()
}

#[tauri::command(async)]
pub fn mic_test_start(app: AppHandle, core: State<Core>, device_id: Option<String>) -> Answer<()> {
    ask_mic(&app)?;
    core.service()?.start_mic_test(device_id.as_deref())
}

#[tauri::command(async)]
pub fn mic_test_stop(core: State<Core>) -> Answer<()> {
    core.service()?.stop_mic_test();
    Ok(())
}

#[tauri::command(async)]
pub fn recording_start(
    app: AppHandle,
    core: State<Core>,
    request: RecordingRequest,
) -> Answer<SessionView> {
    ask_mic(&app)?;
    core.service()?.start_recording(&request)
}

/// 音声ファイルを選ぶ窓を開き、選ばれた1つを取り込む。取り消したか、取りやめたら null。
/// `on_progress` には、進んだ割合（0〜100）が届く。音は PC の中だけで変え、通信しない
#[tauri::command(async)]
pub fn audio_import(
    app: AppHandle,
    core: State<Core>,
    on_progress: Channel<u8>,
) -> Answer<Option<SessionView>> {
    let service = core.service()?;
    let Some(file) = pick_audio(&app)? else {
        return Ok(None);
    };
    let mut tell = |percent| {
        // 画面が受け取れなくても、取り込みは続ける
        let _ = on_progress.send(percent);
    };
    tell(0);
    let imported = service.import_audio(&file, &mut tell);
    // 選んだファイルを、いったん写した物。もう要らない
    #[cfg(target_os = "android")]
    let _ = std::fs::remove_file(&file);
    imported
}

#[cfg(windows)]
fn pick_audio(app: &AppHandle) -> Answer<Option<PathBuf>> {
    in_front_of_window(app)
        .set_title("取り込む音声ファイルを選ぶ")
        .add_filter("音声ファイル（wav・mp3・m4a）", &AUDIO_EXTENSIONS)
        .blocking_pick_file()
        .map(local_path)
        .transpose()
}

#[cfg(target_os = "android")]
fn pick_audio(app: &AppHandle) -> Answer<Option<PathBuf>> {
    app.state::<Phone>().pick_audio(&AUDIO_EXTENSIONS)
}

#[tauri::command(async)]
pub fn audio_import_cancel(core: State<Core>) -> Answer<()> {
    core.service()?.cancel_import();
    Ok(())
}

#[tauri::command(async)]
pub fn recording_pause(core: State<Core>, session_id: String) -> Answer<SessionSummary> {
    core.service()?.pause_recording(&session_id)
}

#[tauri::command(async)]
pub fn recording_resume(
    core: State<Core>,
    session_id: String,
    device_id: Option<String>,
) -> Answer<SessionSummary> {
    core.service()?.resume_recording(&session_id, device_id)
}

#[tauri::command(async)]
pub fn recording_stop(core: State<Core>, session_id: String) -> Answer<SessionSummary> {
    core.service()?.stop_recording(&session_id)
}

/// 今の録音に使っているマイクの番号
#[tauri::command(async)]
pub fn recording_mic(core: State<Core>, session_id: String) -> Answer<String> {
    core.service()?.recording_mic(&session_id)
}

/// 録音を続けたまま、別のマイクに替える
#[tauri::command(async)]
pub fn recording_switch_mic(
    core: State<Core>,
    session_id: String,
    device_id: String,
) -> Answer<SessionSummary> {
    core.service()?.switch_mic(&session_id, &device_id)
}

/// 録音が使っている量（バイト）
#[tauri::command(async)]
pub fn storage_used(core: State<Core>) -> Answer<u64> {
    core.service()?.storage_used()
}

/// 自分のメモを足す。`at_ms` が無ければ、録音の「今の位置」に入れる
#[tauri::command(async)]
pub fn memo_add(
    core: State<Core>,
    session_id: String,
    at_ms: Option<u64>,
    text: String,
) -> Answer<MemoReply> {
    core.service()?.add_memo(&session_id, at_ms, &text)
}

/// 返すのは変更の番号（rev）
#[tauri::command(async)]
pub fn memo_remove(core: State<Core>, session_id: String, memo_id: String) -> Answer<u64> {
    core.service()?.remove_memo(&session_id, &memo_id)
}

#[tauri::command(async)]
pub fn session_list(core: State<Core>) -> Answer<Vec<SessionSummary>> {
    core.service()?.list_sessions()
}

/// 今までに使った授業の名前。録音を始める欄と、題名の変更で選べるようにする
#[tauri::command(async)]
pub fn course_list(core: State<Core>) -> Answer<Vec<String>> {
    core.service()?.course_names()
}

#[tauri::command(async)]
pub fn session_get(core: State<Core>, session_id: String) -> Answer<SessionView> {
    core.service()?.session_view(&session_id)
}

#[tauri::command(async)]
pub fn session_rename(
    core: State<Core>,
    session_id: String,
    title: String,
    course_name: Option<String>,
) -> Answer<SessionSummary> {
    core.service()?
        .rename_session(&session_id, &title, course_name.as_deref())
}

#[tauri::command(async)]
pub fn session_delete(core: State<Core>, session_id: String) -> Answer<()> {
    let service = core.service()?;
    // 書き出した物もアプリの中にあり、ほかでは消せない。記録と一緒に消す
    #[cfg(target_os = "android")]
    let saved = service.saved_folder(&session_id);
    service.delete_session(&session_id)?;
    #[cfg(target_os = "android")]
    if let Ok(folder) = saved {
        std::fs::remove_dir_all(&folder).map_err(|error| AppError {
            code: ErrorCode::Internal,
            message: format!(
                "一覧からは消しましたが、書き出した音声と文字を消せませんでした（{error}）"
            ),
            retryable: false,
        })?;
    }
    Ok(())
}

#[tauri::command(async)]
pub fn session_export(
    core: State<Core>,
    session_id: String,
    on_conflict: OnConflict,
) -> Answer<ExportStatus> {
    core.service()?.export_session(&session_id, on_conflict)
}

/// 書き出したフォルダをエクスプローラーで開く。場所は記録から読み、画面からは受け取らない
#[cfg(windows)]
#[tauri::command(async)]
pub fn session_open_folder(core: State<Core>, session_id: String) -> Answer<()> {
    let folder = core.service()?.saved_folder(&session_id)?;
    windows::open_in_explorer(&folder).map_err(cannot_open)
}

#[cfg(windows)]
fn cannot_open(error: std::io::Error) -> AppError {
    AppError {
        code: ErrorCode::Internal,
        message: format!("フォルダを開けませんでした（{error}）"),
        retryable: true,
    }
}

/// 書き出した2ファイルを、利用者が選んだアプリへ渡す。選ぶ画面は Android が出す
#[cfg(target_os = "android")]
#[tauri::command(async)]
pub fn session_share(phone: State<Phone>, core: State<Core>, session_id: String) -> Answer<()> {
    phone.share(&core.service()?.saved_folder(&session_id)?)
}

/// 書き出した2ファイルの写しを、利用者が選んだ端末の中のフォルダに置く。取り消したら false
#[cfg(target_os = "android")]
#[tauri::command(async)]
pub fn session_save_copy(
    phone: State<Phone>,
    core: State<Core>,
    session_id: String,
) -> Answer<bool> {
    phone.save_copy(&core.service()?.saved_folder(&session_id)?)
}

/// 再生する音声の場所。画面には、この1ファイルを読むことだけを許す
#[tauri::command(async)]
pub fn session_audio_path(
    app: AppHandle,
    core: State<Core>,
    session_id: String,
) -> Answer<Option<PathBuf>> {
    let Some(path) = core.service()?.playable_audio(&session_id)? else {
        return Ok(None);
    };
    app.asset_protocol_scope()
        .allow_file(&path)
        .map_err(|e| AppError {
            code: ErrorCode::Internal,
            message: format!("音声を開けませんでした（{e}）"),
            retryable: true,
        })?;
    Ok(Some(path))
}

#[tauri::command(async)]
pub fn segment_edit(
    core: State<Core>,
    session_id: String,
    segment_id: String,
    text: String,
) -> Answer<SegmentReply> {
    core.service()?
        .edit_segment(&session_id, &segment_id, &text)
}

#[tauri::command(async)]
pub fn segment_revert(
    core: State<Core>,
    session_id: String,
    segment_id: String,
) -> Answer<SegmentReply> {
    core.service()?.revert_segment(&session_id, &segment_id)
}

/// 行の話者を決める。`name` が空なら話者なし
#[tauri::command(async)]
pub fn segment_set_speaker(
    core: State<Core>,
    session_id: String,
    segment_id: String,
    name: String,
) -> Answer<SegmentReply> {
    core.service()?.set_speaker(&session_id, &segment_id, &name)
}

/// その行と同じ番号の行ぜんぶに、名前を付ける。`name` が空なら番号に戻す。返すのは変更の番号（rev）
#[tauri::command(async)]
pub fn speaker_name(
    core: State<Core>,
    session_id: String,
    segment_id: String,
    name: String,
) -> Answer<u64> {
    core.service()?
        .name_speaker(&session_id, &segment_id, &name)
}

/// 録り終えた議事録の話者を、音声から分け始める。返すのは変更の番号（rev）
#[tauri::command(async)]
pub fn speaker_separate(core: State<Core>, session_id: String) -> Answer<u64> {
    core.service()?.separate_speakers(&session_id)
}

/// 声を聞き分けるモデルを取得する。`model_download` と同じく、受け取るだけ
#[tauri::command(async)]
pub fn speaker_model_download(
    core: State<Core>,
    on_progress: Channel<DownloadProgress>,
) -> Answer<SpeakerModelStatus> {
    core.service()?.download_speaker_model(&mut |progress| {
        // 画面が受け取れなくても、取得は続ける
        let _ = on_progress.send(progress);
    })
}

#[tauri::command(async)]
pub fn speaker_model_download_cancel(core: State<Core>) -> Answer<()> {
    core.service()?.cancel_speaker_model_download();
    Ok(())
}

/// 文を読むモデルを取得する。`model_download` と同じく、受け取るだけ
#[tauri::command(async)]
pub fn text_model_download(
    core: State<Core>,
    on_progress: Channel<DownloadProgress>,
) -> Answer<TextModelStatus> {
    core.service()?.download_text_model(&mut |progress| {
        // 画面が受け取れなくても、取得は続ける
        let _ = on_progress.send(progress);
    })
}

#[tauri::command(async)]
pub fn text_model_download_cancel(core: State<Core>) -> Answer<()> {
    core.service()?.cancel_text_model_download();
    Ok(())
}

/// 録り終えた議事録から、重要な発言を選び始める。通信しない
#[tauri::command(async)]
pub fn highlight_pick(core: State<Core>, session_id: String) -> Answer<()> {
    core.service()?.pick_highlights(&session_id)
}

/// 行を重要な発言に「残す」「外す」。`keep` が null なら自動に任せる。返すのは変更の番号（rev）
#[tauri::command(async)]
pub fn highlight_choose(
    core: State<Core>,
    session_id: String,
    segment_id: String,
    keep: Option<bool>,
) -> Answer<u64> {
    core.service()?
        .choose_highlight(&session_id, &segment_id, keep)
}

/// 要約を人が直す。返すのは変更の番号（rev）
#[tauri::command(async)]
pub fn summary_edit(
    core: State<Core>,
    session_id: String,
    scope: SummaryScope,
    text: String,
) -> Answer<u64> {
    core.service()?.edit_summary(&session_id, scope, &text)
}

/// 人が直した要約を、自動の要約に戻す
#[tauri::command(async)]
pub fn summary_revert(core: State<Core>, session_id: String, scope: SummaryScope) -> Answer<u64> {
    core.service()?.revert_summary(&session_id, scope)
}

/// 区切りを入れる。`at_ms` が無ければ、録音の「今の位置」に入れる
#[tauri::command(async)]
pub fn section_add(
    core: State<Core>,
    session_id: String,
    at_ms: Option<u64>,
    title: String,
) -> Answer<SectionReply> {
    core.service()?.add_section(&session_id, at_ms, &title)
}

/// 返すのは変更の番号（rev）
#[tauri::command(async)]
pub fn section_update(
    core: State<Core>,
    session_id: String,
    section_id: String,
    title: String,
) -> Answer<u64> {
    core.service()?
        .rename_section(&session_id, &section_id, &title)
}

/// 返すのは変更の番号（rev）
#[tauri::command(async)]
pub fn section_remove(core: State<Core>, session_id: String, section_id: String) -> Answer<u64> {
    core.service()?.remove_section(&session_id, &section_id)
}

/// 区切りを `at_ms` に始まる行の前へ動かす。返すのは変更の番号（rev）
#[tauri::command(async)]
pub fn section_move(
    core: State<Core>,
    session_id: String,
    section_id: String,
    at_ms: u64,
) -> Answer<u64> {
    core.service()?
        .move_section(&session_id, &section_id, at_ms)
}

#[tauri::command(async)]
pub fn section_hint_accept(
    core: State<Core>,
    session_id: String,
    at_ms: u64,
) -> Answer<SectionReply> {
    core.service()?.accept_section_hint(&session_id, at_ms)
}

/// 返すのは変更の番号（rev）
#[tauri::command(async)]
pub fn section_hint_decline(core: State<Core>, session_id: String, at_ms: u64) -> Answer<u64> {
    core.service()?.decline_section_hint(&session_id, at_ms)
}

#[tauri::command(async)]
pub fn correction_suggest(
    core: State<Core>,
    session_id: String,
    segment_id: String,
) -> Answer<Vec<CorrectionSuggestion>> {
    core.service()?
        .suggest_corrections(&session_id, &segment_id)
}

/// 当てたらどこが変わるかを調べる。議事録は変えない
#[tauri::command(async)]
pub fn correction_preview(
    core: State<Core>,
    session_id: String,
    from: String,
    to: String,
    span: Option<LineSpan>,
) -> Answer<CorrectionPreview> {
    core.service()?
        .preview_correction(&session_id, &from, &to, span.as_ref())
}

#[tauri::command(async)]
pub fn correction_apply(
    core: State<Core>,
    session_id: String,
    from: String,
    to: String,
    span: Option<LineSpan>,
    excluded_segment_ids: Vec<String>,
) -> Answer<CorrectionReply> {
    core.service()?.apply_correction(
        &session_id,
        &from,
        &to,
        span.as_ref(),
        &excluded_segment_ids,
    )
}

/// 一括修正を取り消す。返すのは変更の番号（rev）
#[tauri::command(async)]
pub fn correction_remove(core: State<Core>, session_id: String, rule_id: String) -> Answer<u64> {
    core.service()?.remove_correction(&session_id, &rule_id)
}

#[tauri::command(async)]
pub fn dictionary_list(core: State<Core>) -> Answer<Vec<DictionaryEntryView>> {
    core.service()?.dictionary_entries()
}

#[tauri::command(async)]
pub fn dictionary_upsert(
    core: State<Core>,
    entry: DictionaryEntryInput,
) -> Answer<DictionaryEntryView> {
    core.service()?.save_dictionary_entry(&entry)
}

#[tauri::command(async)]
pub fn dictionary_delete(core: State<Core>, entry_id: String) -> Answer<()> {
    core.service()?.delete_dictionary_entry(&entry_id)
}

#[tauri::command(async)]
pub fn dictionary_reapply(core: State<Core>, session_id: String) -> Answer<ReapplyReply> {
    core.service()?.reapply_dictionary(&session_id)
}

/// 人が直した言葉から作った、辞書の候補。見せるだけで、登録はしない
#[tauri::command(async)]
pub fn dictionary_candidates(
    core: State<Core>,
    session_id: String,
) -> Answer<Vec<DictionaryCandidate>> {
    core.service()?.dictionary_candidates(&session_id)
}

#[tauri::command(async)]
pub fn dictionary_candidate_accept(
    core: State<Core>,
    from: String,
    to: String,
) -> Answer<DictionaryEntryView> {
    core.service()?.accept_candidate(&WordChange { from, to })
}

/// 候補を、これからは出さない
#[tauri::command(async)]
pub fn dictionary_candidate_dismiss(core: State<Core>, from: String, to: String) -> Answer<()> {
    core.service()?.dismiss_candidate(WordChange { from, to })
}

/// 「出さない」を取り消す
#[tauri::command(async)]
pub fn dictionary_candidate_restore(core: State<Core>, from: String, to: String) -> Answer<()> {
    core.service()?.restore_candidate(&WordChange { from, to })
}

#[tauri::command(async)]
pub fn segment_retry(
    core: State<Core>,
    session_id: String,
    segment_id: String,
) -> Answer<SegmentReply> {
    core.service()?.retry_segment(&session_id, &segment_id)
}

/// 今の辞書で、聞き取りからやり直す。新しい文字は、この後1行ずつ届く
#[tauri::command(async)]
pub fn session_relisten(core: State<Core>, session_id: String) -> Answer<RelistenReply> {
    core.service()?.relisten(&session_id)
}

#[cfg(windows)]
fn in_front_of_window(app: &AppHandle) -> tauri_plugin_dialog::FileDialogBuilder<tauri::Wry> {
    let dialog = app.dialog().file();
    match app.get_webview_window("main") {
        Some(window) => dialog.set_parent(&window),
        None => dialog,
    }
}

#[cfg(windows)]
fn local_path(picked: FilePath) -> Answer<PathBuf> {
    picked.into_path().map_err(|_| AppError {
        code: ErrorCode::InvalidInput,
        message: "この場所は使えません。このPCの中のフォルダやファイルを選んでください".into(),
        retryable: false,
    })
}
