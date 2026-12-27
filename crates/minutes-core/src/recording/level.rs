//! 音量の数字と、「無信号」の見張り。計算だけで、外には触らない。

/// 画面の棒が0になる音量（dB）。静かな部屋の雑音がこのあたり
const FLOOR_DB: f32 = -60.0;

/// 音量を測る。音そのものは溜めず、合計だけを持つ
#[derive(Debug, Clone, Copy, Default)]
pub struct LevelMeter {
    power: f64,
    count: u64,
}

impl LevelMeter {
    pub fn push(&mut self, samples: &[f32]) {
        self.power += samples.iter().map(|v| f64::from(v * v)).sum::<f64>();
        self.count += samples.len() as u64;
    }

    /// 前に呼んでから今までの音量を0〜1で返し、測り直す。0は -60dB 以下、1は最大。空なら0
    pub fn take(&mut self) -> f32 {
        let Self { power, count } = std::mem::take(self);
        let mean = power / count.max(1) as f64;
        if mean <= 0.0 || !mean.is_finite() {
            return 0.0;
        }
        (1.0 - 10.0 * mean.log10() as f32 / FLOOR_DB).clamp(0.0, 1.0)
    }
}

/// ひとかたまりの音の音量（0〜1）
pub fn loudness(samples: &[f32]) -> f32 {
    let mut meter = LevelMeter::default();
    meter.push(samples);
    meter.take()
}

/// 値がすべて0の状態が続いているかを見張る。
///
/// 約束：`push` が真を返すのは、無信号が `limit` に達した時の1回だけ。音が戻れば数え直す
#[derive(Debug)]
pub struct SilenceWatch {
    limit: u64,
    zeros: u64,
}

impl SilenceWatch {
    /// `limit` は1以上のサンプル数
    pub fn new(limit: u64) -> Self {
        Self {
            limit: limit.max(1),
            zeros: 0,
        }
    }

    pub fn push(&mut self, samples: &[f32]) -> bool {
        let trailing = samples.iter().rev().take_while(|v| **v == 0.0).count() as u64;
        let before = if trailing == samples.len() as u64 {
            self.zeros
        } else {
            0
        };
        self.zeros = before + trailing;
        before < self.limit && self.zeros >= self.limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loudness_stays_between_0_and_1() {
        assert_eq!(loudness(&[]), 0.0);
        assert_eq!(loudness(&[0.0; 100]), 0.0);
        assert_eq!(loudness(&[1.0; 100]), 1.0);
        assert_eq!(loudness(&[5.0; 100]), 1.0);
        assert_eq!(loudness(&[f32::NAN; 4]), 0.0);
        assert_eq!(loudness(&[0.001; 100]), 0.0, "-60dB");
        let quiet = loudness(&[0.01; 100]);
        let loud = loudness(&[0.1; 100]);
        assert!(0.0 < quiet && quiet < loud && loud < 1.0);
        let mut meter = LevelMeter::default();
        meter.push(&[0.1; 50]);
        meter.push(&[0.1; 50]);
        assert!((meter.take() - loud).abs() < 1e-6, "分けて渡しても同じ");
        assert_eq!(meter.take(), 0.0, "読んだら測り直す");
    }

    #[test]
    fn no_signal_is_told_once_at_the_limit() {
        let mut watch = SilenceWatch::new(100);
        assert!(!watch.push(&[0.0; 99]));
        assert!(watch.push(&[0.0; 1]), "ちょうど100で知らせる");
        assert!(!watch.push(&[0.0; 500]), "続いても2回目は無い");
        assert!(!watch.push(&[0.1]));
        assert!(!watch.push(&[]));
        assert!(!watch.push(&[0.0; 99]));
        assert!(watch.push(&[0.0; 50]), "音が戻った後は数え直す");
        assert!(!SilenceWatch::new(10).push(&[0.0, 0.0, 0.1, 0.0]));
    }
}
