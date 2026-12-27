//! 任意の周波数・チャンネル数の音を、16kHz・1チャンネルに変える。

use audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};
use thiserror::Error;

use crate::domain::time::SAMPLE_RATE;

/// 変換を1回に行う長さ（入力側）
const CHUNK_FRAMES: usize = 1024;

#[derive(Debug, Error)]
#[error("音の変換に失敗しました：{0}")]
pub struct ResampleError(String);

/// 16kHz・1チャンネルへの変換器。
///
/// 約束：
///   - 事前条件：周波数は1以上、チャンネル数は1以上
///   - 全チャンネルを平均して1本にする
///   - `finish()` までに返す長さの合計は、入力の長さ × 16000 ÷ 元の周波数（四捨五入）と一致する。
///     変換器の遅れは取り除くので、時刻のずれは1サンプル未満
///   - もともと 16kHz なら周波数の変換はせず、値を変えない
pub struct ToMono16k {
    channels: usize,
    input_rate: u64,
    converter: Option<Converter>,
    input_frames: u64,
    output_samples: u64,
}

struct Converter {
    fft: Fft<f32>,
    waiting: Vec<f32>,
    delay_left: usize,
}

impl ToMono16k {
    pub fn new(input_rate: u32, channels: u16) -> Result<Self, ResampleError> {
        if input_rate == 0 || channels == 0 {
            return Err(ResampleError(format!(
                "周波数とチャンネル数は1以上にしてください（{input_rate}Hz、{channels}ch）"
            )));
        }
        let converter = if u64::from(input_rate) == SAMPLE_RATE {
            None
        } else {
            let fft = Fft::new(
                input_rate as usize,
                SAMPLE_RATE as usize,
                CHUNK_FRAMES,
                1,
                FixedSync::Input,
            )
            .map_err(|e| ResampleError(e.to_string()))?;
            Some(Converter {
                delay_left: fft.output_delay(),
                fft,
                waiting: Vec::new(),
            })
        };
        Ok(Self {
            channels: usize::from(channels),
            input_rate: u64::from(input_rate),
            converter,
            input_frames: 0,
            output_samples: 0,
        })
    }

    /// チャンネルが交互に並んだ音を渡し、変換し終えた分を受け取る
    pub fn push(&mut self, interleaved: &[f32]) -> Result<Vec<f32>, ResampleError> {
        if !interleaved.len().is_multiple_of(self.channels) {
            return Err(ResampleError("チャンネルの数で割り切れない長さです".into()));
        }
        let mono: Vec<f32> = interleaved
            .chunks_exact(self.channels)
            .map(|frame| frame.iter().sum::<f32>() / self.channels as f32)
            .collect();
        self.input_frames += mono.len() as u64;
        let out = match &mut self.converter {
            None => mono,
            Some(converter) => {
                converter.waiting.extend_from_slice(&mono);
                converter.convert_waiting()?
            }
        };
        self.output_samples += out.len() as u64;
        Ok(out)
    }

    /// 中に残っている分を出し切る
    pub fn finish(mut self) -> Result<Vec<f32>, ResampleError> {
        let expected = (self.input_frames * SAMPLE_RATE + self.input_rate / 2) / self.input_rate;
        let Some(converter) = &mut self.converter else {
            return Ok(Vec::new());
        };
        let missing = expected.saturating_sub(self.output_samples) as usize;
        let mut out = Vec::new();
        while out.len() < missing {
            // 後ろに無音を足して押し出す
            let padded = converter
                .waiting
                .len()
                .next_multiple_of(CHUNK_FRAMES)
                .max(CHUNK_FRAMES);
            converter.waiting.resize(padded, 0.0);
            out.extend(converter.convert_waiting()?);
        }
        out.truncate(missing);
        Ok(out)
    }
}

impl Converter {
    fn convert_waiting(&mut self) -> Result<Vec<f32>, ResampleError> {
        let mut out = Vec::new();
        let mut used = 0;
        loop {
            let need = self.fft.input_frames_next();
            if self.waiting.len() - used < need {
                break;
            }
            let chunk = InterleavedSlice::new(&self.waiting[used..used + need], 1, need)
                .map_err(|e| ResampleError(e.to_string()))?;
            let converted = self
                .fft
                .process(&chunk, None)
                .map_err(|e| ResampleError(e.to_string()))?
                .take_data();
            used += need;
            let skip = self.delay_left.min(converted.len());
            self.delay_left -= skip;
            out.extend_from_slice(&converted[skip..]);
        }
        self.waiting.drain(..used);
        Ok(out)
    }
}

/// -1.0〜1.0 の音を16bit整数にする。範囲の外は端の値に丸める
pub fn to_i16(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|v| (v * 32768.0).round().clamp(-32768.0, 32767.0) as i16)
        .collect()
}

/// 16bit整数の音を -1.0〜1.0 にする
pub fn to_f32(samples: &[i16]) -> Vec<f32> {
    samples.iter().map(|v| f32::from(*v) / 32768.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, hz: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|i| (i as f32 * hz * std::f32::consts::TAU / rate as f32).sin() * 0.5)
            .collect()
    }

    fn convert(rate: u32, channels: u16, input: &[f32], step: usize) -> Vec<f32> {
        let mut converter = ToMono16k::new(rate, channels).unwrap();
        let mut out = Vec::new();
        for chunk in input.chunks(step * usize::from(channels)) {
            out.extend(converter.push(chunk).unwrap());
        }
        out.extend(converter.finish().unwrap());
        out
    }

    #[test]
    fn already_16k_is_untouched() {
        let input: Vec<i16> = (0..5000).map(|i| (i * 7 % 65536 - 32768) as i16).collect();
        assert_eq!(to_i16(&convert(16_000, 1, &to_f32(&input), 333)), input);
    }

    #[test]
    fn length_and_timing_are_kept() {
        for rate in [8_000u32, 44_100, 48_000, 96_000] {
            for frames in [1usize, 1_000, 48_000, 100_003] {
                let out = convert(rate, 1, &tone(rate, 440.0, frames), 480);
                let expected = (frames as f64 * 16_000.0 / f64::from(rate)).round() as usize;
                assert_eq!(out.len(), expected, "{rate}Hz {frames}");
            }
            // 遅れが残っていないこと：同じ音を直接 16kHz で作ったものと、真ん中の部分で重なる
            let out = convert(rate, 1, &tone(rate, 440.0, rate as usize), 480);
            let ideal = tone(16_000, 440.0, 16_000);
            let worst = (2_000..14_000)
                .map(|i| (out[i] - ideal[i]).abs())
                .fold(0.0f32, f32::max);
            // 440Hz・振幅0.5 の音は1サンプルで最大 0.0864 変わる。変換器の遅れは半端な値になるので、1サンプル未満のずれは許す
            assert!(worst < 0.0864, "{rate}Hz のずれ {worst}");
        }
    }

    #[test]
    fn sound_above_8khz_is_removed_instead_of_folding_back() {
        let out = convert(48_000, 1, &tone(48_000, 11_000.0, 48_000), 480);
        let peak = out[2_000..14_000]
            .iter()
            .fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak < 0.005, "折り返し雑音 {peak}");
    }

    #[test]
    fn channels_are_averaged() {
        let stereo: Vec<f32> = (0..100).flat_map(|_| [0.5, -0.25]).collect();
        assert_eq!(convert(16_000, 2, &stereo, 10), vec![0.125; 100]);
        assert!(ToMono16k::new(16_000, 2).unwrap().push(&[0.0; 3]).is_err());
        assert!(ToMono16k::new(0, 1).is_err());
        assert!(ToMono16k::new(16_000, 0).is_err());
    }
}
