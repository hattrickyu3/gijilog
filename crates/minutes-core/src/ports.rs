//! 差し替え口。時刻・ID・画面への通知をテストで固定できるようにする。

use serde::Serialize;

use crate::domain::view::{AppError, SegmentView, SessionSummary};

/// 約束：`now_rfc3339()` は時差つきの日時（例：2026-12-24T10:30:00+09:00）を返す
pub trait Clock: Send + Sync {
    fn now_rfc3339(&self) -> String;
}

/// 約束：`next_id()` は呼ぶたびに違う ULID（英大文字と数字の26文字）を返す
pub trait IdSource: Send + Sync {
    fn next_id(&self) -> String;
}

/// 約束：`emit` はすぐ戻る（書き手の `SessionActor` を待たせない）
pub trait EventSink: Send + Sync {
    fn emit(&self, event: CoreEvent);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum Severity {
    Info,
    Warning,
    Error,
}

/// 画面へ送る知らせ（設計書 7.5）。
///
/// 約束：`rev` を持つ変更1回につき、`SegmentUpserted` か `SessionUpdated` がちょうど1つ出る
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum CoreEvent {
    SegmentUpserted {
        session_id: String,
        #[cfg_attr(feature = "export-types", ts(type = "number"))]
        rev: u64,
        segment: SegmentView,
    },
    SessionUpdated {
        session_id: String,
        #[cfg_attr(feature = "export-types", ts(type = "number"))]
        rev: u64,
        summary: SessionSummary,
        reload: bool,
    },
    RecognitionBacklog {
        session_id: String,
        pending_count: usize,
        #[cfg_attr(feature = "export-types", ts(type = "number"))]
        pending_ms: u64,
    },
    /// 0.1秒ごと。音そのものは渡さず、音量の数字だけにする（P1）
    RecordingLevel {
        /// null はマイク試験
        session_id: Option<String>,
        /// 0〜1
        level: f32,
        in_speech: bool,
        #[cfg_attr(feature = "export-types", ts(type = "number"))]
        elapsed_ms: u64,
    },
    Alert {
        code: String,
        message: String,
        severity: Severity,
        session_id: Option<String>,
    },
}

impl CoreEvent {
    /// 失敗や注意を `app:alert` の形にする
    pub fn alert(error: AppError, severity: Severity, session_id: Option<String>) -> Self {
        Self::Alert {
            code: error.code.as_str(),
            message: error.message,
            severity,
            session_id,
        }
    }

    /// 画面で受け取る時の名前
    pub fn name(&self) -> &'static str {
        match self {
            Self::SegmentUpserted { .. } => "segment:upserted",
            Self::SessionUpdated { .. } => "session:updated",
            Self::RecognitionBacklog { .. } => "recognition:backlog",
            Self::RecordingLevel { .. } => "recording:level",
            Self::Alert { .. } => "app:alert",
        }
    }
}
