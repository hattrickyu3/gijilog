//! マイクの差し込み口。本物は `minutes-capture` が作る。

use serde::Serialize;
use thiserror::Error;

use crate::domain::view::{AppError, ErrorCode};

/// 画面に出すマイク1台
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct MicInfo {
    /// 挿し直しても変わらない、その機器だけの番号
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MicError {
    #[error("マイクが見つかりません。つながっているか確かめるか、別のマイクを選んでください")]
    NotFound,
    #[cfg_attr(not(target_os = "android"), error("マイクを使う許可がありません。Windows の「設定」→「プライバシーとセキュリティ」→「マイク」で、デスクトップ アプリの使用をオンにしてください"))]
    #[cfg_attr(target_os = "android", error("マイクを使う許可がありません。スマホの「設定」→「アプリ」→「ぎじログ」→「権限」→「マイク」で、許可してください"))]
    Denied,
    #[error("マイクを使えませんでした。ほかのアプリが使っていないか確かめて、もう一度試してください（{0}）")]
    Failed(String),
}

impl MicError {
    pub fn to_app_error(&self) -> AppError {
        AppError {
            code: match self {
                Self::NotFound => ErrorCode::MicNotFound,
                Self::Denied => ErrorCode::MicDenied,
                Self::Failed(_) => ErrorCode::MicFailed,
            },
            message: self.to_string(),
            retryable: true,
        }
    }
}

/// マイクから届いたもの。順番は録れた順
#[derive(Debug, Clone, PartialEq)]
pub enum MicPiece {
    /// 1チャンネルにまとめた音（-1.0〜1.0）
    Audio(Vec<f32>),
    /// 受け取りきれず失った長さ（サンプル数、マイクの周波数で数える）
    Dropped(u64),
}

/// 開いているマイク1台。
///
/// 約束：
///   - 開いた後に別の機器へ切り替わらない
///   - `read` は待たない。届いた順に返し、今は何も無ければ `None`
///   - 機器が消えたら、それまでに届いた音を全部返した後で `Err` を返す
///   - `stop` の後の `read` は、止めるまでに届いていた残りを返す
pub trait MicInput: Send {
    /// 1秒あたりのサンプル数
    fn sample_rate(&self) -> u32;
    fn read(&mut self) -> Result<Option<MicPiece>, MicError>;
    fn stop(&mut self);
}

/// マイクの一覧と、開く操作
pub trait Microphones: Send + Sync {
    fn list(&self) -> Result<Vec<MicInfo>, MicError>;
    /// 約束：その番号の機器だけを開く。無ければ `NotFound`（代わりの機器は開かない）
    fn open(&self, id: &str) -> Result<Box<dyn MicInput>, MicError>;
    /// 自動スリープを止める・戻す。呼んだスレッドにだけ効き、そのスレッドが終われば戻る
    fn keep_awake(&self, on: bool);
}
