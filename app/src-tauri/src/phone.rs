//! スマホ（Android）の仕組みに頼む所。相手は Kotlin の `PhonePlugin` と `WorkService`。
//!
//! 約束：
//!   - 録音・仕上げ・取り込みの間だけ、常駐の知らせを出す。済めば消す
//!   - 外へ渡すのは、利用者が「共有」か「端末に保存」を押した1件の2ファイルだけ。相手と場所は利用者が選ぶ
//!   - 記録の係のスレッドを待たせない。常駐の切り替えは、ここのスレッドが受け持つ

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::Duration;

use minutes_core::domain::view::{AppError, ErrorCode};
use minutes_core::ports::{CoreEvent, EventSink, Severity};
use minutes_core::service::MinutesService;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{AppHandle, Manager, Wry};

use crate::commands::Core;
use crate::system::ToWindow;

/// Kotlin の側のパッケージ名と、受け持つクラス
const PACKAGE: &str = "local.gijilog";
const KOTLIN: &str = "PhonePlugin";
/// 知らせが届かなくても、この間隔で様子を見直す
const LOOK_AGAIN: Duration = Duration::from_secs(5);

/// 画面を消しても続けてほしい仕事
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Work {
    Nothing,
    Recording,
    /// 文字にしている（録音の仕上げか、取り込み）
    Writing,
}

impl Work {
    fn now(service: &MinutesService) -> Self {
        if service.is_recording() {
            Self::Recording
        } else if service.is_busy() {
            Self::Writing
        } else {
            Self::Nothing
        }
    }
}

pub struct Phone {
    kotlin: PluginHandle<Wry>,
    work_changed: Sender<()>,
}

#[derive(Deserialize)]
struct MicAnswer {
    granted: bool,
}

#[derive(Deserialize)]
struct Picked {
    path: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Saved {
    saved: bool,
}

#[derive(Deserialize)]
struct MicSilence {
    silenced: bool,
}

pub fn plugin() -> TauriPlugin<Wry> {
    Builder::new("phone")
        .setup(|app, api| {
            let kotlin = api.register_android_plugin(PACKAGE, KOTLIN)?;
            watch_silence(app, &kotlin);
            let work_changed = keep_running_while_busy(app.clone(), kotlin.clone());
            app.manage(Phone {
                kotlin,
                work_changed,
            });
            Ok(())
        })
        .build()
}

/// 議事録の様子が変わった。待たずに戻る
pub fn tell_work_changed(app: &AppHandle) {
    if let Some(phone) = app.try_state::<Phone>() {
        let _ = phone.work_changed.send(());
    }
}

/// 仕事がある間だけ、Android に「続けている」と伝える係を始める
fn keep_running_while_busy(app: AppHandle, kotlin: PluginHandle<Wry>) -> Sender<()> {
    let (work_changed, changes) = channel();
    std::thread::spawn(move || {
        let mut told = Work::Nothing;
        loop {
            if let Err(RecvTimeoutError::Disconnected) = changes.recv_timeout(LOOK_AGAIN) {
                return;
            }
            // たまった知らせは、まとめて1回で見る
            while changes.try_recv().is_ok() {}
            let core = app.state::<Core>();
            let work = core
                .if_open()
                .map_or(Work::Nothing, |running| Work::now(&running.service));
            if work == told {
                continue;
            }
            told = work;
            let answer = kotlin.run_mobile_plugin::<()>("keepRunning", json!({ "work": work }));
            if let Err(error) = answer {
                ToWindow(app.clone()).emit(CoreEvent::alert(
                    failed(format!(
                        "画面を消している間は、止まることがあります。終わるまで、このアプリを開いたままにしてください（{error}）"
                    )),
                    Severity::Warning,
                    None,
                ));
            }
        }
    });
    work_changed
}

/// 録音中に、ほかのアプリや通話にマイクを取られて無音になった時と、戻った時に、画面に知らせる
fn watch_silence(app: &AppHandle, kotlin: &PluginHandle<Wry>) {
    let window = ToWindow(app.clone());
    let on_change: Channel<serde_json::Value> = Channel::new(move |body| {
        let InvokeResponseBody::Json(text) = body else {
            return Ok(());
        };
        if let Ok(mic) = serde_json::from_str::<MicSilence>(&text) {
            // 同じ印の知らせは置きかわるので、戻った時に「入っていません」が残らない
            let (message, severity) = if mic.silenced {
                ("通話やほかのアプリがマイクを使っているため、いま音が入っていません。録音は続いています。相手のアプリを終えると、また入ります", Severity::Warning)
            } else {
                (
                    "マイクの音が、また入るようになりました。録音は続いています",
                    Severity::Info,
                )
            };
            window.emit(CoreEvent::alert(
                AppError {
                    code: ErrorCode::MicSilenced,
                    message: message.into(),
                    retryable: true,
                },
                severity,
                None,
            ));
        }
        Ok(())
    });
    let kotlin = kotlin.clone();
    std::thread::spawn(move || {
        let _ = kotlin.run_mobile_plugin::<()>("watchMic", json!({ "onChange": on_change }));
    });
}

impl Phone {
    /// マイクを使ってよいかを聞く。前に許していれば、何も出さずに済む
    pub fn ask_mic(&self) -> Result<(), AppError> {
        let answer: MicAnswer = self.call("askMic", json!({}))?;
        if answer.granted {
            return Ok(());
        }
        Err(AppError {
            code: ErrorCode::MicDenied,
            message: "マイクを使う許可がありません。スマホの「設定」→「アプリ」→「ぎじログ」→「権限」→「マイク」で、許可してください".into(),
            retryable: true,
        })
    }

    /// 音声ファイルを選んでもらい、アプリの中へ写した場所を返す。取り消したら `None`。**使い終わったら消す**
    pub fn pick_audio(&self, extensions: &[&str]) -> Result<Option<PathBuf>, AppError> {
        let picked: Picked = self.call("pickAudio", json!({ "extensions": extensions }))?;
        Ok(picked.path)
    }

    pub fn share(&self, folder: &Path) -> Result<(), AppError> {
        self.call("share", json!({ "folder": folder }))
    }

    pub fn save_copy(&self, folder: &Path) -> Result<bool, AppError> {
        let answer: Saved = self.call("saveCopy", json!({ "folder": folder }))?;
        Ok(answer.saved)
    }

    fn call<T: serde::de::DeserializeOwned>(
        &self,
        command: &str,
        payload: serde_json::Value,
    ) -> Result<T, AppError> {
        self.kotlin
            .run_mobile_plugin(command, payload)
            .map_err(|error| failed(format!("スマホの機能を使えませんでした（{error}）")))
    }
}

fn failed(message: String) -> AppError {
    AppError {
        code: ErrorCode::Internal,
        message,
        retryable: true,
    }
}
