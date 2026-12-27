//! 音の流れを、認識に渡す範囲に切り分ける（設計書 6.3）。

use thiserror::Error;

use super::detector::FRAME_SAMPLES;
use crate::domain::segment::CutReason;
use crate::domain::time::{ms_to_samples, SampleRange};

/// 話の途中で切る時に探す「最も静かな所」の長さ（40ミリ秒）
const QUIET_WINDOW: usize = ms_to_samples(40) as usize;

/// 区切りの値。長さの単位はサンプル
#[derive(Debug, Clone, PartialEq)]
pub struct SegmenterConfig {
    /// 話し始めとみなす値
    pub speech_on: f32,
    /// 話し続けとみなす値
    pub speech_off: f32,
    /// これより短い間は、ふつうの間では切らない
    pub min_len: u64,
    /// ここから短い間でも切る
    pub soft_len: u64,
    /// 必ず切る
    pub max_len: u64,
    /// `min_len` 以降に切る間
    pub pause: u64,
    /// `soft_len` 以降に切る間（実際は `pad` 以上を待つ）
    pub short_pause: u64,
    /// 短い発話でも確定させる間
    pub lone_pause: u64,
    /// 前後に残す余白
    pub pad: u64,
}

impl Default for SegmenterConfig {
    fn default() -> Self {
        Self {
            speech_on: 0.50,
            speech_off: 0.35,
            min_len: ms_to_samples(5_000),
            soft_len: ms_to_samples(10_000),
            max_len: ms_to_samples(15_000),
            pause: ms_to_samples(500),
            short_pause: ms_to_samples(250),
            lone_pause: ms_to_samples(1_500),
            pad: ms_to_samples(300),
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
#[error("区切りの値が正しくありません：{0}")]
pub struct SegmenterConfigError(&'static str);

/// 切り出した範囲と、その理由（`Pause`・`Forced`・`Stop` のどれか）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cut {
    pub range: SampleRange,
    pub reason: CutReason,
}

/// 音の流れを区切る。
///
/// 約束（いつでも成り立つこと）：
///   - 出す範囲は重ならず、時刻の順で、`max_len` を超えない
///   - 話し声と判定した部分は、必ずどれか1つの範囲に入る（最後に `finish` を呼んだ場合）
///   - `min_len` より短い `Pause` は、`lone_pause` 以上黙った時だけ
pub struct Segmenter {
    config: SegmenterConfig,
    /// 次に渡される音の位置
    position: u64,
    /// 前の区切りの終わり。ここより前へは戻らない
    previous_end: u64,
    speaking: bool,
    open: Option<OpenSpan>,
}

/// まだ確定していない範囲
struct OpenSpan {
    start: u64,
    last_speech_end: u64,
    /// `start + soft_len` から後ろの音。話の途中で切る場所を探すために持つ
    after_soft: Vec<i16>,
}

impl Segmenter {
    /// `start_position` から始まる音を区切る
    pub fn new(config: SegmenterConfig, start_position: u64) -> Result<Self, SegmenterConfigError> {
        if !(0.0 < config.speech_off
            && config.speech_off <= config.speech_on
            && config.speech_on <= 1.0)
        {
            return Err(SegmenterConfigError(
                "0 < speech_off ≦ speech_on ≦ 1 にする",
            ));
        }
        if !(config.min_len <= config.soft_len
            && config.soft_len + (QUIET_WINDOW + FRAME_SAMPLES) as u64 <= config.max_len)
        {
            return Err(SegmenterConfigError(
                "min_len ≦ soft_len、かつ max_len は soft_len より56ミリ秒以上長くする",
            ));
        }
        if !(config.pad <= config.pause && config.pause <= config.lone_pause) {
            return Err(SegmenterConfigError("pad ≦ pause ≦ lone_pause にする"));
        }
        Ok(Self {
            config,
            position: start_position,
            previous_end: start_position,
            speaking: false,
            open: None,
        })
    }

    /// 次に渡される音の位置
    pub fn position(&self) -> u64 {
        self.position
    }

    /// 今、話し声の途中か
    pub fn is_in_speech(&self) -> bool {
        self.speaking
    }

    /// 音を1つ進める。
    ///
    /// 約束：frame は1〜256サンプル（256未満は最後の端数だけ）。`score` はその「話し声らしさ」
    pub fn push(&mut self, frame: &[i16], score: f32) -> Option<Cut> {
        assert!(
            (1..=FRAME_SAMPLES).contains(&frame.len()),
            "1回に渡す音は1〜256サンプル"
        );
        let frame_start = self.position;
        self.position += frame.len() as u64;

        self.speaking = if self.speaking {
            score >= self.config.speech_off
        } else {
            score >= self.config.speech_on
        };
        if self.speaking {
            let earliest = self.previous_end;
            let pad = self.config.pad;
            let open = self.open.get_or_insert_with(|| OpenSpan {
                start: frame_start.saturating_sub(pad).max(earliest),
                last_speech_end: frame_start,
                after_soft: Vec::new(),
            });
            open.last_speech_end = self.position;
        }

        let open = self.open.as_mut()?;
        let soft_start = open.start + self.config.soft_len;
        if self.position > soft_start {
            let skip = soft_start.saturating_sub(frame_start) as usize;
            open.after_soft.extend_from_slice(&frame[skip..]);
        }

        if let Some(end) = pause_cut_end(&self.config, open, self.position) {
            return self.close(end, CutReason::Pause);
        }
        if self.position + FRAME_SAMPLES as u64 > open.start + self.config.max_len {
            let end = soft_start + quietest_center(&open.after_soft) as u64;
            return self.close(end, CutReason::Forced);
        }
        None
    }

    /// 停止・一時停止。残りを長さに関係なく切る。続けて `push` すれば、次の話から区切り直す
    pub fn finish(&mut self) -> Option<Cut> {
        let was_speaking = std::mem::replace(&mut self.speaking, false);
        let open = self.open.as_ref()?;
        let end = if was_speaking {
            self.position
        } else {
            (open.last_speech_end + self.config.pad).min(self.position)
        };
        let cut = self.close(end, CutReason::Stop);
        self.open = None;
        self.previous_end = self.position;
        cut
    }

    fn close(&mut self, end: u64, reason: CutReason) -> Option<Cut> {
        let open = self.open.take()?;
        self.previous_end = end;
        // 話の途中で切った時は、残りの話し声を隙間なく次の範囲で受ける
        if open.last_speech_end > end {
            self.open = Some(OpenSpan {
                start: end,
                last_speech_end: open.last_speech_end,
                after_soft: Vec::new(),
            });
        }
        SampleRange::new(open.start, end)
            .ok()
            .map(|range| Cut { range, reason })
    }
}

/// 話の間で切ってよいなら、その終わりの位置を返す
fn pause_cut_end(config: &SegmenterConfig, open: &OpenSpan, position: u64) -> Option<u64> {
    let silence = position - open.last_speech_end;
    let end = open.last_speech_end + config.pad;
    let len = end - open.start;
    let needed_silence = if len >= config.soft_len {
        config.short_pause.max(config.pad)
    } else if len >= config.min_len {
        config.pause
    } else {
        config.lone_pause
    };
    (silence >= needed_silence).then_some(end)
}

/// 最も静かな40ミリ秒の中央の位置を返す
fn quietest_center(samples: &[i16]) -> usize {
    let power = |v: i16| (i64::from(v) * i64::from(v)) as u64;
    let window = QUIET_WINDOW.min(samples.len());
    let mut sum: u64 = samples[..window].iter().map(|v| power(*v)).sum();
    let (mut best_start, mut best_sum) = (0, sum);
    for start in 1..=samples.len() - window {
        sum = sum - power(samples[start - 1]) + power(samples[start + window - 1]);
        if sum < best_sum {
            (best_start, best_sum) = (start, sum);
        }
    }
    best_start + window / 2
}
