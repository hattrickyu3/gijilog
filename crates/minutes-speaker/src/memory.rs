//! 1つの録音の声を覚えておく係。

use minutes_contract::{HeardVoice, SpeakerEngine, VoiceUnusable};

use crate::feature::VoiceFeature;
use crate::group::{are_close, group_voices, CLOSE_VOICE, SAME_VOICE};
use crate::model::{SpeakerModel, WINDOW_SAMPLES};

/// 声の特徴を、メモリの中にだけ覚える係（P7）。
///
/// 約束：
///   - 外へ返すのは、まとまりの番号と、よく似ているかどうかだけ
///   - 録音ごとに新しく作り、終わったら捨てる。捨てると、覚えた特徴は全部消える
///
/// ```compile_fail
/// fn needs_debug<T: std::fmt::Debug>() {}
/// needs_debug::<minutes_speaker::VoiceMemory>();
/// ```
pub struct VoiceMemory {
    model: SpeakerModel,
    features: Vec<VoiceFeature>,
}

impl VoiceMemory {
    pub fn new(model: SpeakerModel) -> Self {
        Self {
            model,
            features: Vec::new(),
        }
    }

    /// 先に作っておいた特徴から始める。測る道具が、特徴を何本ものスレッドで作る時に使う
    pub fn with_features(model: SpeakerModel, features: Vec<VoiceFeature>) -> Self {
        Self { model, features }
    }
}

impl SpeakerEngine for VoiceMemory {
    fn remember(&mut self, window: &[f32; WINDOW_SAMPLES]) -> Result<(), VoiceUnusable> {
        let feature = self.model.describe(window).map_err(|_| VoiceUnusable)?;
        self.features.push(feature);
        Ok(())
    }

    fn group(&self) -> Vec<HeardVoice> {
        let groups = group_voices(&self.features, SAME_VOICE);
        let close = are_close(&self.features, &groups, CLOSE_VOICE);
        groups
            .into_iter()
            .zip(close)
            .map(|(group, is_close)| HeardVoice { group, is_close })
            .collect()
    }
}
