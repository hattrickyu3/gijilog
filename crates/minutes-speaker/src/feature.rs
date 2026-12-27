//! 声の特徴。誰の声らしいかを表す、192個の数字の列。

use crate::model::SpeakerError;

pub const FEATURE_SIZE: usize = 192;

/// 声の特徴1つ。メモリの中だけで使う。
///
/// 約束（いつでも成り立つこと）：
///   - 長さは1（0.1% 以内）。だから、2つの内積がそのまま類似度になる
///   - `Serialize`・`Debug`・`Display` を付けない。記録・画面・エラー文に混ざると、組み立てが止まる（P7）
///   - 数字の列を取り出す関数は、この部品の外へ公開しない
///
/// ```compile_fail
/// fn needs_debug<T: std::fmt::Debug>() {}
/// needs_debug::<minutes_speaker::VoiceFeature>();
/// ```
pub struct VoiceFeature {
    values: Box<[f32; FEATURE_SIZE]>,
}

impl VoiceFeature {
    /// 数字の列から作る。長さは1にそろえる。
    ///
    /// 約束：数字ではない値がある時と、全部が0に近くて向きが決まらない時は断る
    pub fn from_values(values: &[f32; FEATURE_SIZE]) -> Result<Self, SpeakerError> {
        let length = values.iter().map(|v| v * v).sum::<f32>().sqrt();
        if !length.is_finite() || length < 1e-6 {
            return Err(SpeakerError::UnusableFeature);
        }
        let mut unit = Box::new(*values);
        unit.iter_mut().for_each(|v| *v /= length);
        Ok(Self { values: unit })
    }

    /// どれだけ似ているか。-1〜1 で、1に近いほど似ている
    pub fn similarity(&self, other: &Self) -> f32 {
        self.values
            .iter()
            .zip(other.values.iter())
            .map(|(a, b)| a * b)
            .sum::<f32>()
            .clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feature(set: &[(usize, f32)]) -> Result<VoiceFeature, SpeakerError> {
        let mut values = [0.0; FEATURE_SIZE];
        for (at, value) in set {
            values[*at] = *value;
        }
        VoiceFeature::from_values(&values)
    }

    #[test]
    fn similarity_ignores_the_size_and_sees_the_direction() {
        let a = feature(&[(0, 3.0)]).ok().unwrap();
        let same = feature(&[(0, 0.5)]).ok().unwrap();
        let other = feature(&[(1, 1.0)]).ok().unwrap();
        let opposite = feature(&[(0, -1.0)]).ok().unwrap();
        assert!((a.similarity(&same) - 1.0).abs() < 1e-6);
        assert!(a.similarity(&other).abs() < 1e-6);
        assert!((a.similarity(&opposite) + 1.0).abs() < 1e-6);
    }

    #[test]
    fn unusable_numbers_are_refused() {
        assert!(feature(&[]).is_err());
        assert!(feature(&[(0, f32::NAN)]).is_err());
        assert!(feature(&[(0, f32::INFINITY)]).is_err());
    }
}
