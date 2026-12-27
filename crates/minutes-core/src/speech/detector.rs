//! 「話し声らしさ」を測る部品の差し込み口と、MVP の仮の実装（採用の確定は U-4）。

/// 1回に渡す長さ（16ミリ秒）
pub const FRAME_SAMPLES: usize = 256;

/// 約束：frame はちょうど256サンプル（16ミリ秒、16kHz・1ch）。0.0〜1.0 の「話し声らしさ」を返す
pub trait SpeechDetector: Send {
    fn score(&mut self, frame: &[i16]) -> f32;
    /// 前の音の影響を消す。録音の開始・再開の時に呼ぶ
    fn reset(&mut self);
}

/// `earshot` による実装
#[derive(Default)]
pub struct EarshotDetector {
    inner: earshot::Detector,
}

impl SpeechDetector for EarshotDetector {
    fn score(&mut self, frame: &[i16]) -> f32 {
        assert_eq!(frame.len(), FRAME_SAMPLES, "1回に渡す音は256サンプル");
        self.inner.predict(frame).as_f32().clamp(0.0, 1.0)
    }
    fn reset(&mut self) {
        self.inner.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_scores_low_and_in_range() {
        let mut detector = EarshotDetector::default();
        for _ in 0..100 {
            let score = detector.score(&[0; FRAME_SAMPLES]);
            assert!((0.0..0.35).contains(&score), "{score}");
        }
    }
}
