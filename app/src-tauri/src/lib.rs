//! アプリの殻。部品を組み立てて、画面とつなぐだけにする（設計書 4.1）。

#[cfg(windows)]
mod ai_link;
mod commands;
#[cfg(debug_assertions)]
mod dev_commands;
#[cfg(target_os = "android")]
mod phone;
mod system;
#[cfg(windows)]
mod windows;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[cfg(windows)]
use ai_link::AiDoor;
use commands::{Core, Running};
use minutes_capture::SystemMicrophones;
use minutes_core::actor::ActorPorts;
use minutes_core::domain::view::{AppError, ErrorCode};
use minutes_core::engine::catalog::{KNOWN_MODELS, SPEAKER_MODEL, TEXT_MODEL};
use minutes_core::engine::haas::HaasRecognizer;
use minutes_core::recording::recorder::RecorderTimings;
use minutes_core::service::{MinutesService, ServiceConfig, ServicePorts};
use minutes_core::speech::detector::EarshotDetector;
#[cfg(windows)]
use minutes_core::store::data_home::{needs_move, settle, Move};
use minutes_speaker::{SpeakerModel, VoiceMemory};
use minutes_text_encoder::NexteraBert;
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};

/// 録音中・仕上げ中にウィンドウを閉じようとした時、画面へ送る知らせ（設計書 6.6）
const CLOSE_REQUESTED: &str = "app:close-requested";

/// 公開する前の識別名。この名前の置き場があれば、最初に開いた時に引っ越す
#[cfg(windows)]
const OLD_IDENTIFIER: &str = "local.realtime.minutes";

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    // 二重起動の検査は、ほかの部品より先に入れる決まり
    #[cfg(windows)]
    let builder = builder
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init());
    #[cfg(target_os = "android")]
    let builder = builder.plugin(phone::plugin());
    let builder = builder
        .setup(|app| {
            app.manage(Core::default());
            let handle = app.handle().clone();
            // 前の版からの引っ越しも、モデルの照合も、画面を固まらせずに済ませる
            std::thread::spawn(move || {
                handle.state::<Core>().set(open_service(&handle));
                with_service(&handle, MinutesService::warm_up_model)
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if with_service(window.app_handle(), MinutesService::is_busy) == Some(true) {
                    api.prevent_close();
                    let _ = window.emit(CLOSE_REQUESTED, ());
                }
            }
        });
    #[cfg(debug_assertions)]
    let builder = builder.manage(std::sync::Mutex::new(dev_commands::ModelCache::default()));
    builder
        .invoke_handler(tauri::generate_handler![
            commands::app_bootstrap,
            #[cfg(windows)]
            commands::ai_link_get,
            #[cfg(windows)]
            commands::ai_link_turn,
            #[cfg(windows)]
            commands::ai_connect,
            #[cfg(windows)]
            commands::ai_disconnect,
            #[cfg(windows)]
            commands::ai_reads,
            commands::settings_update,
            #[cfg(windows)]
            commands::save_root_pick,
            commands::save_root_use_default,
            #[cfg(windows)]
            commands::model_import,
            commands::model_download,
            commands::model_download_cancel,
            commands::model_select,
            commands::mic_list,
            commands::mic_test_start,
            commands::mic_test_stop,
            commands::recording_start,
            commands::audio_import,
            commands::audio_import_cancel,
            commands::recording_pause,
            commands::recording_resume,
            commands::recording_stop,
            commands::recording_mic,
            commands::recording_switch_mic,
            commands::session_list,
            commands::session_get,
            commands::session_rename,
            commands::session_delete,
            commands::session_export,
            #[cfg(windows)]
            commands::session_open_folder,
            #[cfg(target_os = "android")]
            commands::session_share,
            #[cfg(target_os = "android")]
            commands::session_save_copy,
            commands::session_audio_path,
            commands::storage_used,
            commands::memo_add,
            commands::memo_remove,
            commands::course_list,
            commands::segment_edit,
            commands::segment_revert,
            commands::segment_retry,
            commands::session_relisten,
            commands::segment_set_speaker,
            commands::speaker_name,
            commands::speaker_separate,
            commands::speaker_model_download,
            commands::speaker_model_download_cancel,
            commands::text_model_download,
            commands::text_model_download_cancel,
            commands::highlight_pick,
            commands::highlight_choose,
            commands::summary_edit,
            commands::summary_revert,
            commands::section_add,
            commands::section_update,
            commands::section_remove,
            commands::section_move,
            commands::section_hint_accept,
            commands::section_hint_decline,
            commands::correction_suggest,
            commands::correction_preview,
            commands::correction_apply,
            commands::correction_remove,
            commands::dictionary_list,
            commands::dictionary_upsert,
            commands::dictionary_delete,
            commands::dictionary_reapply,
            commands::dictionary_candidates,
            commands::dictionary_candidate_accept,
            commands::dictionary_candidate_dismiss,
            commands::dictionary_candidate_restore,
            #[cfg(debug_assertions)]
            dev_commands::get_engine_status,
            #[cfg(debug_assertions)]
            dev_commands::transcribe_wav_file,
        ])
        .build(tauri::generate_context!())
        .expect("アプリの起動中に問題が起きました")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                // 先に窓口を閉じ、書き終えてから終わる
                if let Some(running) = app.state::<Core>().if_open() {
                    #[cfg(windows)]
                    running.ai_door.close();
                    running.service.shutdown();
                }
                // 書き終えたので、すぐに終わる。ふつうに終わると、Android の画面の部品が片づけの順番を誤って落ちる
                // 安全：引数は終わりの番号だけ。残っているスレッドも、ここで一緒に終わる
                #[cfg(target_os = "android")]
                unsafe {
                    libc::_exit(0)
                }
            }
        });
}

/// 開き終わっている時だけ動かす。待たない
fn with_service<T>(app: &AppHandle, action: impl FnOnce(&MinutesService) -> T) -> Option<T> {
    let core = app.state::<Core>();
    core.if_open().map(|running| action(&running.service))
}

/// アプリのデータの置き場と、利用者のフォルダ
struct Folders {
    /// 識別名のフォルダには画面の部品（WebView2）も作業用の物を作るので、その中の `data` を使う
    data: PathBuf,
    /// 識別名を変える前の置き場
    #[cfg(windows)]
    old_data: PathBuf,
    user: Option<PathBuf>,
}

impl Folders {
    fn find(app: &AppHandle) -> tauri::Result<Self> {
        // 開発ビルドだけ、試験用の別の場所で動かせる
        #[cfg(debug_assertions)]
        if let Some(root) = std::env::var_os("MINUTES_TEST_HOME").map(PathBuf::from) {
            return Ok(Self {
                data: root.join("data"),
                #[cfg(windows)]
                old_data: root.join("old-data"),
                user: Some(root.join("user")),
            });
        }
        #[cfg(windows)]
        return Ok(Self {
            data: app.path().app_local_data_dir()?.join("data"),
            old_data: app.path().local_data_dir()?.join(OLD_IDENTIFIER),
            user: app.path().home_dir().ok(),
        });
        // ほかのアプリからは見えない、アプリの中の置き場だけを使う。
        // 書き出した物は files の中に置き、「共有」の時だけ、その1件をほかのアプリへ渡す（file_paths.xml）
        #[cfg(target_os = "android")]
        {
            let home = app.path().app_local_data_dir()?;
            Ok(Self {
                data: home.join("data"),
                user: Some(home.join("files")),
            })
        }
    }
}

/// アプリに埋め込んだ、AI の側が起動する中継ぎ。`npm run build:exe` が先に組み立て、場所を渡す
#[cfg(all(windows, not(debug_assertions)))]
fn relay_bytes() -> std::io::Result<Vec<u8>> {
    Ok(include_bytes!(env!("GIJILOG_RELAY_EXE")).to_vec())
}

/// 開発ビルドでは、`cargo build -p minutes-mcp` で作った物を使う
#[cfg(all(windows, debug_assertions))]
fn relay_bytes() -> std::io::Result<Vec<u8>> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../target/debug/gijilog-mcp.exe"
    ))
}

/// 開いたデータの置き場
struct Opened {
    data: PathBuf,
    /// 引っ越せなかった理由
    trouble: Option<AppError>,
    /// 前の置き場のまま使う間、持っておく
    #[cfg(windows)]
    old_app_stopped: Option<windows::OldAppStopped>,
}

/// Android 版には、前の識別名の版が無い
#[cfg(target_os = "android")]
fn open_data(folders: &Folders, _: impl Fn(String) -> AppError) -> Result<Opened, AppError> {
    Ok(Opened {
        data: folders.data.clone(),
        trouble: None,
    })
}

/// 使う置き場を決める。要れば、前の版のアプリが動いていないことを確かめてから引っ越す
#[cfg(windows)]
fn open_data(folders: &Folders, failed: impl Fn(String) -> AppError) -> Result<Opened, AppError> {
    let as_is = |data| Opened {
        data,
        trouble: None,
        old_app_stopped: None,
    };
    if !needs_move(&folders.data, &folders.old_data).map_err(|e| failed(e.to_string()))? {
        return Ok(as_is(folders.data.clone()));
    }
    let stopped =
        windows::OldAppStopped::hold(OLD_IDENTIFIER).map_err(|e| failed(e.to_string()))?;
    let Some(stopped) = stopped else {
        return Err(AppError {
            code: ErrorCode::InvalidState,
            message: "前の版のぎじログが開いています。前の版を閉じてから、このアプリを開き直してください。録音や辞書は、開き直した時に引き継ぎます".into(),
            retryable: true,
        });
    };
    let home = settle(&folders.data, &folders.old_data).map_err(|e| failed(e.to_string()))?;
    let Move::Failed(why) = home.moved else {
        return Ok(as_is(home.folder));
    };
    Ok(Opened {
        data: home.folder,
        trouble: Some(AppError {
            code: ErrorCode::DataNotMoved,
            message: format!(
                "データを新しい置き場へ写せなかったので、今までの置き場のまま動いています。録音も辞書も、そのまま使えます。次に開いた時に、もう一度写します（{why}）"
            ),
            retryable: true,
        }),
        old_app_stopped: Some(stopped),
    })
}

fn open_service(app: &AppHandle) -> Result<Running, AppError> {
    let failed = |reason: String| AppError {
        code: ErrorCode::Internal,
        message: format!(
            "アプリのデータを開けませんでした。アプリを開き直してください（{reason}）"
        ),
        retryable: true,
    };
    let folders = Folders::find(app).map_err(|e| failed(e.to_string()))?;
    let opened = open_data(&folders, failed)?;
    #[cfg(windows)]
    let parts = opened.data.join("connect");
    let config = ServiceConfig {
        data_folder: opened.data,
        user_folder: folders.user,
        app_version: app.package_info().version.to_string(),
        known_models: KNOWN_MODELS,
        speaker_model: SPEAKER_MODEL,
        text_model: TEXT_MODEL,
        timings: RecorderTimings::default(),
    };
    let ports = ServicePorts {
        actor: ActorPorts {
            clock: Arc::new(system::LocalClock),
            ids: Arc::new(system::Ulids),
            events: Arc::new(system::ToWindow(app.clone())),
        },
        mics: Arc::new(SystemMicrophones),
        load_recognizer: Box::new(|path, model| {
            let recognizer =
                HaasRecognizer::load_verified(path, model.variant.as_str(), model.sha256)?;
            Ok(Box::new(recognizer))
        }),
        load_speaker: Arc::new(|path| {
            let model = SpeakerModel::load(path).map_err(|e| e.to_string())?;
            Ok(Box::new(VoiceMemory::new(model)))
        }),
        load_text: Arc::new(|weights, words| {
            let model = NexteraBert::load(weights, words).map_err(|e| format!("{e}。"))?;
            Ok(Box::new(model))
        }),
        new_detector: Box::new(|| Box::new(EarshotDetector::default())),
        fetch_model: Box::new(system::fetch_model),
    };
    let service = MinutesService::open(config, ports).map_err(|e| failed(e.to_string()))?;
    let service = Arc::new(service);
    let troubles = opened.trouble.into_iter();
    #[cfg(windows)]
    let (ai_door, troubles) = {
        let pipe = minutes_link::pipe_name().map_err(|e| failed(e.to_string()))?;
        let ai_door = AiDoor::new(service.clone(), pipe, parts, relay_bytes);
        let trouble = ai_door.resume().err();
        (ai_door, troubles.chain(trouble))
    };
    // 保存先は選べない（アプリの中だけ）ので、最初に開いた時に決めておく
    #[cfg(target_os = "android")]
    let troubles = troubles.chain(settle_save_root(&service).err());
    Ok(Running {
        service,
        #[cfg(windows)]
        ai_door,
        troubles: Mutex::new(troubles.collect()),
        #[cfg(windows)]
        _old_app_stopped: opened.old_app_stopped,
    })
}

#[cfg(target_os = "android")]
fn settle_save_root(service: &MinutesService) -> Result<(), AppError> {
    if service.bootstrap().settings.save_root.is_none() {
        service.use_default_save_root()?;
    }
    Ok(())
}
