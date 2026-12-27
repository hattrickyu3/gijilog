//! 認識エンジンの差し込み口（設計書 4.4）。

pub mod catalog;
pub mod haas;
pub mod texts;
pub mod turns;
pub mod vocabulary;
pub mod voices;
pub mod worker;

use std::sync::Arc;

use thiserror::Error;

use self::vocabulary::WordList;
use crate::domain::segment::VocabularyStamp;
use crate::domain::time::SAMPLE_RATE;

/// 1回に渡せる音の長さの上限（30秒）
pub const MAX_INPUT_SAMPLES: usize = 30 * SAMPLE_RATE as usize;

/// どのエンジン・どのモデルか
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineInfo {
    pub name: String,
    pub variant: String,
    pub model_sha256: String,
}

/// 追加の手がかりに対応しているか
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Capabilities {
    pub vocabulary: bool,
    pub speaker: bool,
    pub style: bool,
}

/// 認識への手がかり。後段で speaker / style が増える
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct RecognitionHints {
    /// 単語帳。`None` なら、ふつうに聞き取る
    pub vocabulary: Option<Arc<WordList>>,
}

/// 渡した単語帳がどうなったか
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VocabularyUse {
    /// 渡していない、または聞き取りで使える言葉が1つも無かった
    NotUsed,
    Used {
        stamp: VocabularyStamp,
        /// 単語帳で文字が変わった時だけ：ふつうに聞き取った文字
        plain_text: Option<String>,
    },
    /// 単語帳を使えなかったので、ふつうに聞き取った。中身は理由
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Recognition {
    pub text: String,
    pub elapsed_ms: f64,
    pub vocabulary: VocabularyUse,
}

impl Recognition {
    /// 約束：前後の空白を除いて持つ
    pub fn new(text: &str, elapsed_ms: f64) -> Self {
        Self {
            text: text.trim().to_owned(),
            elapsed_ms,
            vocabulary: VocabularyUse::NotUsed,
        }
    }

    /// 単語帳つきの聞き取りの結果。
    ///
    /// 約束：`plain_text` が残るのは、`text` と違う時だけ
    pub fn with_vocabulary(
        text: &str,
        plain: &str,
        stamp: VocabularyStamp,
        elapsed_ms: f64,
    ) -> Self {
        let result = Self::new(text, elapsed_ms);
        let plain = plain.trim();
        Self {
            vocabulary: VocabularyUse::Used {
                stamp,
                plain_text: (plain != result.text).then(|| plain.to_owned()),
            },
            ..result
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RecognizeError {
    #[error("認識に渡す音が正しくありません：{0}")]
    InvalidAudio(String),
    #[error("このエンジンが対応していない手がかりです：{0}")]
    UnsupportedHint(String),
    #[error("認識の部品が異常終了しました")]
    Crashed,
    #[error("モデルを読み込めません：{0}")]
    ModelUnavailable(String),
    #[error("認識に失敗しました：{0}")]
    Engine(String),
}

impl RecognizeError {
    /// 記録に残す短い印
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidAudio(_) => "INVALID_AUDIO",
            Self::UnsupportedHint(_) => "UNSUPPORTED_HINT",
            Self::Crashed => "CRASHED",
            Self::ModelUnavailable(_) => "MODEL_UNAVAILABLE",
            Self::Engine(_) => "ENGINE",
        }
    }
}

/// 約束：
///   - 事前条件：pcm は 16kHz・1ch・有限値、長さは 1サンプル以上 30秒以下
///   - 事後条件：text は前後の空白を除いた文字列。話し声が無ければ空文字
///   - capabilities() に無い hints を渡されたら、無視せず UnsupportedHint を返す
pub trait Recognizer: Send {
    fn info(&self) -> EngineInfo;
    fn capabilities(&self) -> Capabilities;
    fn recognize(
        &self,
        pcm: &[f32],
        hints: &RecognitionHints,
    ) -> Result<Recognition, RecognizeError>;
}

/// `Recognizer` の事前条件を確かめる。実装の入口で呼ぶ
pub fn check_input(pcm: &[f32]) -> Result<(), RecognizeError> {
    if pcm.is_empty() || pcm.len() > MAX_INPUT_SAMPLES {
        return Err(RecognizeError::InvalidAudio(format!(
            "長さは1サンプル以上30秒以下にしてください（{}サンプル）",
            pcm.len()
        )));
    }
    if pcm.iter().any(|v| !v.is_finite()) {
        return Err(RecognizeError::InvalidAudio(
            "数字ではない値が混ざっています".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_boundaries() {
        assert!(check_input(&[]).is_err());
        assert!(check_input(&[0.0]).is_ok());
        assert!(check_input(&vec![0.0; MAX_INPUT_SAMPLES]).is_ok());
        assert!(check_input(&vec![0.0; MAX_INPUT_SAMPLES + 1]).is_err());
        assert!(check_input(&[0.0, f32::NAN]).is_err());
        assert!(check_input(&[f32::INFINITY]).is_err());
    }
}
