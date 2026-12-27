//! 公式の話者ネットワーク（ReDimNet2-B6、speaker.onnx）を動かす。

use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::Arc;

use thiserror::Error;
use tract_onnx::prelude::*;

use crate::feature::{VoiceFeature, FEATURE_SIZE};

/// 1回に渡す音の長さ（16kHz・1ch で3秒ちょうど）
pub const WINDOW_SAMPLES: usize = minutes_contract::VOICE_WINDOW_SAMPLES;

/// 約束：声の特徴の数字と音の値を、文に含めない
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SpeakerError {
    #[error("声を聞き分ける部品のモデルを読み込めません")]
    ModelUnavailable,
    #[error("音に、数字ではない値が混ざっています")]
    InvalidAudio,
    #[error("声の特徴を計算できませんでした")]
    Failed,
    #[error("この音からは、声の特徴が決まりません")]
    UnusableFeature,
}

/// 読み込んだモデル。写しを作っても重みは共有するので、スレッドごとに1つ持てる。
///
/// 約束：1つの計算は1スレッドで終わる。渡された音は、計算が終わると残らない
#[derive(Clone)]
pub struct SpeakerModel {
    plan: Arc<TypedRunnableModel>,
}

impl fmt::Debug for SpeakerModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SpeakerModel")
    }
}

impl SpeakerModel {
    /// 計算ファイルを読む。中身の照合（SHA-256）は、呼ぶ側が先に済ませておくこと
    pub fn load(path: &Path) -> Result<Self, SpeakerError> {
        let build = || -> TractResult<Arc<TypedRunnableModel>> {
            tract_onnx::onnx()
                .model_for_path(path)?
                .with_input_fact(0, f32::fact([1, WINDOW_SAMPLES]).into())?
                .into_optimized()?
                .into_runnable()
        };
        catch_unwind(AssertUnwindSafe(build))
            .ok()
            .and_then(Result::ok)
            .map(|plan| Self { plan })
            .ok_or(SpeakerError::ModelUnavailable)
    }

    /// 3秒の音から、声の特徴を1つ作る。
    ///
    /// 約束：音は 16kHz・1ch の有限値（およそ -1〜1）。中で異常終了しても、エラーとして返す
    pub fn describe(&self, window: &[f32; WINDOW_SAMPLES]) -> Result<VoiceFeature, SpeakerError> {
        if window.iter().any(|v| !v.is_finite()) {
            return Err(SpeakerError::InvalidAudio);
        }
        let run = || -> TractResult<Option<[f32; FEATURE_SIZE]>> {
            let input = Tensor::from_shape(&[1, WINDOW_SAMPLES], window)?;
            let output = self.plan.run(tvec!(input.into()))?;
            let values = output[0].to_plain_array_view::<f32>()?;
            Ok(values.as_slice().and_then(|v| v.try_into().ok()))
        };
        let values = catch_unwind(AssertUnwindSafe(run))
            .map_err(|_| SpeakerError::Failed)?
            .map_err(|_| SpeakerError::Failed)?
            .ok_or(SpeakerError::Failed)?;
        VoiceFeature::from_values(&values)
    }
}
