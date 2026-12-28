//! 時計・ID・画面への知らせ・モデルの取得の、本物の実装。Windows と Android で同じ物を使う。

use std::path::Path;
use std::sync::atomic::AtomicBool;

use minutes_core::engine::catalog::KnownFile;
use minutes_core::ports::{Clock, CoreEvent, EventSink, IdSource};
use minutes_core::service::FetchError;
use minutes_fetch::{fetch_verified, KnownAsset};
use tauri::{AppHandle, Emitter};

pub struct LocalClock;

impl Clock for LocalClock {
    fn now_rfc3339(&self) -> String {
        chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
    }
}

pub struct Ulids;

impl IdSource for Ulids {
    fn next_id(&self) -> String {
        ulid::Ulid::generate().to_string()
    }
}

/// 知らせを画面へ送る。画面が閉じていて届かなくても、録音には関わらないので無視する
pub struct ToWindow(pub AppHandle);

impl EventSink for ToWindow {
    fn emit(&self, event: CoreEvent) {
        #[cfg(target_os = "android")]
        if matches!(event, CoreEvent::SessionUpdated { .. }) {
            crate::phone::tell_work_changed(&self.0);
        }
        let _ = self.0.emit(event.name(), &event);
    }
}

/// 受け取るだけの通信の部品（`minutes-fetch`）に取得を頼む。渡せるのは、一覧のどれかだけ
pub fn fetch_model(
    file: &KnownFile,
    dest: &Path,
    on_progress: &mut dyn FnMut(u64),
    cancel: &AtomicBool,
) -> Result<(), FetchError> {
    let asset = KnownAsset::ALL
        .into_iter()
        .find(|asset| asset.sha256() == file.sha256)
        .ok_or_else(|| FetchError::Failed("取得できるものの一覧に無い".into()))?;
    fetch_verified(asset, dest, on_progress, cancel).map_err(|error| match error {
        minutes_fetch::FetchError::Cancelled => FetchError::Cancelled,
        other => FetchError::Failed(other.to_string()),
    })
}
