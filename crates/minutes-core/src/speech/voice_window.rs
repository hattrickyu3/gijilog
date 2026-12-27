//! 声の特徴を作るための、3秒の窓を選ぶ（設計書 Phase 2 の 5.4・5.5節）。

use super::detector::{SpeechDetector, FRAME_SAMPLES};

/// 窓の長さ（3秒ちょうど）
pub const WINDOW_SAMPLES: usize = minutes_contract::VOICE_WINDOW_SAMPLES;
/// これより長い行は、前半と後半から窓を1つずつ選ぶ
const TWO_WINDOWS_FROM: usize = 2 * WINDOW_SAMPLES;
/// 窓に丸ごと入る、話し声の判定の数
const WINDOW_FRAMES: usize = WINDOW_SAMPLES / FRAME_SAMPLES;

/// 話し声とみなす値と、話し続けとみなす値。区切り係（`SegmenterConfig`）と同じ
const SPEECH_ON: f32 = 0.50;
const SPEECH_OFF: f32 = 0.35;

/// 選んだ窓。位置は、渡した音の先頭から数えたサンプル数
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceWindow {
    pub start: usize,
    /// 窓の中の話し声の長さ（サンプル数）
    pub speech: usize,
}

/// 16ミリ秒ごとに、話し声かどうかを判定する。256サンプルに満たない終わりの端数は判定しない
pub fn speech_frames(detector: &mut dyn SpeechDetector, pcm: &[i16]) -> Vec<bool> {
    detector.reset();
    let mut speaking = false;
    let (frames, _) = pcm.as_chunks::<FRAME_SAMPLES>();
    frames
        .iter()
        .map(|frame| {
            let score = detector.score(frame);
            speaking = score >= if speaking { SPEECH_OFF } else { SPEECH_ON };
            speaking
        })
        .collect()
}

/// 話し声の長さ（サンプル数）
pub fn speech_len(speech: &[bool]) -> usize {
    speech.iter().filter(|s| **s).count() * FRAME_SAMPLES
}

/// 話し声が最も多い3秒を選ぶ。同じなら先の方。
///
/// 約束：全体の話し声が3秒に足りない時と、音が3秒に足りない時は、選ばない（`None`）。
/// 選んだ窓は、必ず渡した音の中に収まる
pub fn pick_voice_window(speech: &[bool], pcm_len: usize) -> Option<VoiceWindow> {
    if pcm_len < WINDOW_SAMPLES || speech_len(speech) < WINDOW_FRAMES * FRAME_SAMPLES {
        return None;
    }
    let mut count = speech[..WINDOW_FRAMES].iter().filter(|s| **s).count();
    let (mut best_start, mut best_count) = (0, count);
    for start in 1..=speech.len() - WINDOW_FRAMES {
        count =
            count + usize::from(speech[start + WINDOW_FRAMES - 1]) - usize::from(speech[start - 1]);
        if count > best_count {
            (best_start, best_count) = (start, count);
        }
    }
    Some(VoiceWindow {
        // 窓は判定187個ぶんより半端に長いので、終わりがはみ出す時だけ前へずらす
        start: (best_start * FRAME_SAMPLES).min(pcm_len - WINDOW_SAMPLES),
        speech: best_count * FRAME_SAMPLES,
    })
}

/// 行の中から、声を聞く窓を選ぶ。6秒より長い行は前半と後半から1つずつ、それ以外は1つ。
/// 位置は行の先頭から数える。話し声が足りなければ空
pub fn pick_row_windows(detector: &mut dyn SpeechDetector, row: &[i16]) -> Vec<VoiceWindow> {
    let speech = speech_frames(detector, row);
    let pick = |from: usize, to: usize| {
        let part = &speech[from / FRAME_SAMPLES..to / FRAME_SAMPLES];
        pick_voice_window(part, to - from).map(|window| VoiceWindow {
            start: from + window.start,
            ..window
        })
    };
    if row.len() > TWO_WINDOWS_FROM {
        let half = row.len() / 2 / FRAME_SAMPLES * FRAME_SAMPLES;
        let halves: Vec<_> = [pick(0, half), pick(half, row.len())]
            .into_iter()
            .flatten()
            .collect();
        if !halves.is_empty() {
            return halves;
        }
    }
    pick(0, row.len()).into_iter().collect()
}

// ---- 周りの音との差 ----

/// 周りの静かさを見る、窓より前の長さ（約20秒）
const QUIET_FRAMES: usize = 1_250;
/// 窓を聞く時に、行の始まりより前から読んでおく長さ
pub const QUIET_SAMPLES: usize = (QUIET_FRAMES + 1) * FRAME_SAMPLES;
/// 窓の大きい方2割の音量が、静かな5%よりこれだけ大きければ「確か」になれる（設計書 5.3節）
const CLEAR_DB: f64 = 13.0;

/// 窓の声が、周りの音より十分大きいか。`pcm` は録音の `pcm_start` からの音、`at` はその中の窓の位置。
///
/// 約束：窓より後ろの音は見ない。だから、録音中に聞いた時と、停止後に聞き直した時で答えが同じになる
pub fn stands_out(pcm_start: u64, pcm: &[i16], at: usize) -> bool {
    level_gap_db(pcm_start, pcm, at).is_some_and(|gap| gap >= CLEAR_DB)
}

fn level_gap_db(pcm_start: u64, pcm: &[i16], at: usize) -> Option<f64> {
    // 録音の先頭から16ミリ秒ごとに刻んだ位置にそろえる。どこから読んでも同じ刻みになる
    let frame = |sample: u64| (sample / FRAME_SAMPLES as u64) as usize;
    let window = frame(pcm_start + at as u64);
    let first = window
        .saturating_sub(QUIET_FRAMES)
        .max(frame(pcm_start + FRAME_SAMPLES as u64 - 1));
    let from = (first * FRAME_SAMPLES).checked_sub(pcm_start as usize)?;
    let to = (window + WINDOW_FRAMES) * FRAME_SAMPLES - pcm_start as usize;
    let (frames, _) = pcm.get(from..to)?.as_chunks::<FRAME_SAMPLES>();
    let mut levels: Vec<f64> = frames.iter().map(level_db).collect();
    let mut voice = levels.split_off(levels.len().checked_sub(WINDOW_FRAMES)?);
    let loud = quantile(&mut voice, 0.80);
    levels.append(&mut voice);
    Some(loud - quantile(&mut levels, 0.05))
}

fn level_db(frame: &[i16; FRAME_SAMPLES]) -> f64 {
    let power: f64 = frame.iter().map(|v| f64::from(*v).powi(2)).sum();
    10.0 * (power / FRAME_SAMPLES as f64 + 1.0).log10()
}

/// 小さい順に並べた時の、`at`（0〜1）の位置の値。間はまっすぐつなぐ。`values` は空でないこと
fn quantile(values: &mut [f64], at: f64) -> f64 {
    values.sort_unstable_by(f64::total_cmp);
    let place = at * (values.len() - 1) as f64;
    let below = place.floor() as usize;
    let above = (below + 1).min(values.len() - 1);
    values[below] + (values[above] - values[below]) * (place - below as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENOUGH: usize = WINDOW_FRAMES;

    fn frames(parts: &[(bool, usize)]) -> (Vec<bool>, usize) {
        let speech: Vec<bool> = parts
            .iter()
            .flat_map(|(on, count)| std::iter::repeat_n(*on, *count))
            .collect();
        let len = speech.len() * FRAME_SAMPLES;
        (speech, len)
    }

    #[test]
    fn needs_three_seconds_of_speech() {
        let (speech, len) = frames(&[(true, ENOUGH - 1), (false, 100)]);
        assert_eq!(pick_voice_window(&speech, len), None);
        let (speech, len) = frames(&[(true, ENOUGH), (false, 100)]);
        let window = pick_voice_window(&speech, len).unwrap();
        assert_eq!((window.start, window.speech), (0, ENOUGH * FRAME_SAMPLES));
    }

    #[test]
    fn a_long_line_is_heard_in_both_halves() {
        struct Loud;
        impl SpeechDetector for Loud {
            fn score(&mut self, frame: &[i16]) -> f32 {
                f32::from(u8::from(frame[0] != 0))
            }
            fn reset(&mut self) {}
        }
        let starts = |row: &[i16]| -> Vec<usize> {
            let windows = pick_row_windows(&mut Loud, row);
            windows.iter().map(|w| w.start).collect()
        };
        assert_eq!(
            starts(&vec![1; TWO_WINDOWS_FROM]).len(),
            1,
            "6秒ちょうどまでは1つ"
        );
        let long = starts(&vec![1; TWO_WINDOWS_FROM + 2 * FRAME_SAMPLES]);
        assert_eq!(long, [0, 188 * FRAME_SAMPLES], "後半は、真ん中の刻みから");
        // どちらの半分でも足りなければ、全体から1つ
        let mut middle = vec![0; TWO_WINDOWS_FROM * 2];
        let at = 282 * FRAME_SAMPLES;
        middle[at..][..WINDOW_SAMPLES].fill(1);
        assert_eq!(starts(&middle), [at]);
        assert!(starts(&[]).is_empty());
    }

    /// 大きさ `loud` の窓の前に、大きさ `quiet` の音が続く録音
    fn quiet_then_loud(quiet: i16, loud: i16, before: usize) -> Vec<i16> {
        let mut pcm = vec![quiet; before];
        pcm.extend(vec![loud; WINDOW_SAMPLES]);
        pcm
    }

    #[test]
    fn a_voice_must_stand_out_from_the_quiet_part() {
        let before = 100 * FRAME_SAMPLES;
        // 13dB は、音の大きさでは約4.47倍
        assert!(stands_out(
            0,
            &quiet_then_loud(1_000, 4_500, before),
            before
        ));
        assert!(!stands_out(
            0,
            &quiet_then_loud(1_000, 4_400, before),
            before
        ));
        assert!(!stands_out(
            0,
            &quiet_then_loud(1_000, 1_000, before),
            before
        ));
        assert!(
            !stands_out(0, &[0; 100], 0),
            "音が足りなければ「確か」にしない"
        );
    }

    /// 録音のどこから読んでも、同じ窓なら同じ値になる
    #[test]
    fn the_answer_does_not_depend_on_where_reading_starts() {
        let mut seed = 7_u32;
        let pcm: Vec<i16> = (0..QUIET_SAMPLES * 2 + WINDOW_SAMPLES)
            .map(|n| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((seed >> 20) as i16 - 2_048) / (1 + (n / 40_000 % 3) as i16)
            })
            .collect();
        for window in [QUIET_SAMPLES, QUIET_SAMPLES + 77, QUIET_SAMPLES * 2 - 1] {
            let whole = level_gap_db(0, &pcm, window).unwrap();
            for from in [0, 1, 255, 256, window - QUIET_SAMPLES] {
                let part = level_gap_db(from as u64, &pcm[from..], window - from).unwrap();
                assert_eq!(
                    part.to_bits(),
                    whole.to_bits(),
                    "窓 {window}、読み始め {from}"
                );
            }
        }
    }

    #[test]
    fn needs_three_seconds_of_sound() {
        let speech = vec![true; ENOUGH];
        assert_eq!(pick_voice_window(&speech, WINDOW_SAMPLES - 1), None);
        assert!(pick_voice_window(&speech, WINDOW_SAMPLES).is_some());
        assert_eq!(pick_voice_window(&[], 0), None);
    }

    #[test]
    fn picks_the_part_with_the_most_speech_and_stays_inside() {
        let (speech, len) = frames(&[(true, 60), (false, 150), (true, ENOUGH), (false, 3)]);
        let window = pick_voice_window(&speech, len).unwrap();
        assert_eq!(window.start, 210 * FRAME_SAMPLES);
        assert_eq!(window.speech, ENOUGH * FRAME_SAMPLES);
        let (speech, len) = frames(&[(false, 50), (true, ENOUGH)]);
        let window = pick_voice_window(&speech, len).unwrap();
        assert!(window.start + WINDOW_SAMPLES <= len);
    }
}
