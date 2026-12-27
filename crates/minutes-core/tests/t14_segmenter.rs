//! T-14：区切り。範囲が重ならず、時刻順で、15秒以下。話し声は必ずどれか1つに入る。

mod common;

use common::Random;
use minutes_core::domain::segment::CutReason;
use minutes_core::domain::time::ms_to_samples;
use minutes_core::speech::detector::FRAME_SAMPLES;
use minutes_core::speech::segmenter::{Cut, Segmenter, SegmenterConfig};

const FRAME: u64 = FRAME_SAMPLES as u64;

/// 話し声の点数の列を流し、出た範囲を全部返す
fn run(scores: &[f32], loudness: impl Fn(usize) -> i16) -> Vec<Cut> {
    let mut segmenter = Segmenter::new(SegmenterConfig::default(), 0).unwrap();
    let mut cuts = Vec::new();
    for (i, score) in scores.iter().enumerate() {
        cuts.extend(segmenter.push(&[loudness(i); FRAME_SAMPLES], *score));
    }
    cuts.extend(segmenter.finish());
    cuts
}

fn frames(ms: u64) -> usize {
    (ms_to_samples(ms) / FRAME) as usize
}

fn speech(ms: u64) -> Vec<f32> {
    vec![0.9; frames(ms)]
}

fn silence(ms: u64) -> Vec<f32> {
    vec![0.0; frames(ms)]
}

fn assert_ordered_and_short(cuts: &[Cut]) {
    for cut in cuts {
        assert!(cut.range.sample_count() <= ms_to_samples(15_000), "{cut:?}");
    }
    for pair in cuts.windows(2) {
        assert!(pair[0].range.end() <= pair[1].range.start(), "{pair:?}");
    }
}

#[test]
fn silence_only_produces_nothing() {
    assert!(run(&silence(60_000), |_| 0).is_empty());
}

#[test]
fn sixty_seconds_without_a_break_is_cut_without_gaps() {
    let cuts = run(&speech(60_000), |_| 1_000);
    assert_ordered_and_short(&cuts);
    assert!(cuts.len() >= 4);
    assert_eq!(cuts[0].range.start(), 0);
    assert_eq!(
        cuts.last().unwrap().range.end(),
        frames(60_000) as u64 * FRAME
    );
    for pair in cuts.windows(2) {
        assert_eq!(pair[0].range.end(), pair[1].range.start(), "隙間がない");
        assert_eq!(pair[0].reason, CutReason::Forced);
        assert!(pair[0].range.sample_count() >= ms_to_samples(10_000));
    }
    assert_eq!(cuts.last().unwrap().reason, CutReason::Stop);
}

#[test]
fn forced_cut_lands_on_the_quietest_place() {
    let quiet_frame = frames(12_000);
    let cuts = run(&speech(20_000), |i| {
        if (quiet_frame..quiet_frame + 3).contains(&i) {
            10
        } else {
            5_000
        }
    });
    let quiet_start = quiet_frame as u64 * FRAME;
    assert_eq!(cuts[0].reason, CutReason::Forced);
    let end = cuts[0].range.end();
    assert!(
        (quiet_start..quiet_start + 3 * FRAME).contains(&end),
        "{end}"
    );
}

#[test]
fn a_short_reply_is_shown_after_one_and_a_half_seconds() {
    let mut segmenter = Segmenter::new(SegmenterConfig::default(), 0).unwrap();
    let scores = [silence(1_000), speech(400), silence(3_000)].concat();
    let (index, cut) = scores
        .iter()
        .enumerate()
        .find_map(|(i, s)| segmenter.push(&[0; FRAME_SAMPLES], *s).map(|c| (i, c)))
        .expect("「はい」が出る");
    assert_eq!(cut.reason, CutReason::Pause);
    let speech_start = frames(1_000) as u64 * FRAME;
    let speech_end = speech_start + frames(400) as u64 * FRAME;
    assert_eq!(cut.range.start(), speech_start - ms_to_samples(300));
    assert_eq!(cut.range.end(), speech_end + ms_to_samples(300));
    let waited = (index as u64 + 1) * FRAME - speech_end;
    assert!((ms_to_samples(1_500)..ms_to_samples(1_500) + FRAME).contains(&waited));
}

#[test]
fn speech_just_before_stop_is_kept_to_the_last_sample() {
    let cuts = run(&[silence(2_000), speech(500)].concat(), |_| 100);
    assert_eq!(cuts.len(), 1);
    assert_eq!(cuts[0].reason, CutReason::Stop);
    let total = (frames(2_000) + frames(500)) as u64 * FRAME;
    assert_eq!(cuts[0].range.end(), total);

    // 端数（256サンプル未満）の1粒まで入る
    let mut segmenter = Segmenter::new(SegmenterConfig::default(), 0).unwrap();
    assert!(segmenter.push(&[100; FRAME_SAMPLES], 0.9).is_none());
    assert!(segmenter.push(&[100; 1], 0.9).is_none());
    assert_eq!(segmenter.finish().unwrap().range.end(), FRAME + 1);
}

#[test]
fn pause_boundary_values() {
    let cut_after = |speech_ms: u64, pause_ms: u64| {
        let mut segmenter = Segmenter::new(SegmenterConfig::default(), 0).unwrap();
        [speech(speech_ms), silence(pause_ms)]
            .concat()
            .iter()
            .any(|s| segmenter.push(&[0; FRAME_SAMPLES], *s).is_some())
    };
    // 5秒を超えたら0.5秒の間で切る。0.48秒では切らない
    assert!(cut_after(6_000, 512));
    assert!(!cut_after(6_000, 496));
    // 5秒より短ければ、0.5秒の間では切らない
    assert!(!cut_after(4_000, 1_400));
    assert!(cut_after(4_000, 1_520));
    // 10秒を超えたら、余白の0.3秒を待ったところで切る
    assert!(cut_after(11_000, 304));
    assert!(!cut_after(11_000, 288));
}

/// でたらめな話し声の並びを何度も流し、いつも成り立つはずのことを確かめる
#[test]
fn random_streams_keep_every_promise() {
    for seed in 0..400 {
        let mut random = Random::new(seed);
        let mut segmenter = Segmenter::new(SegmenterConfig::default(), 0).unwrap();
        let mut cuts: Vec<Cut> = Vec::new();
        let mut speech_spans: Vec<(u64, u64)> = Vec::new();
        let mut speaking = false;
        for _ in 0..random.between(1, 60) {
            let score_base = random.between(0, 100) as f32 / 100.0;
            for _ in 0..random.between(1, 500) {
                let score =
                    (score_base + random.between(0, 40) as f32 / 100.0 - 0.2).clamp(0.0, 1.0);
                let loudness = random.between(0, 3_000) as i16;
                speaking = score >= if speaking { 0.35 } else { 0.50 };
                if speaking {
                    speech_spans.push((segmenter.position(), segmenter.position() + FRAME));
                }
                cuts.extend(segmenter.push(&[loudness; FRAME_SAMPLES], score));
            }
            if random.between(0, 9) == 0 {
                // 一時停止と再開
                cuts.extend(segmenter.finish());
                speaking = false;
            }
        }
        cuts.extend(segmenter.finish());

        assert_ordered_and_short(&cuts);
        let mut cut_index = 0;
        for (start, end) in speech_spans {
            let mut at = start;
            while at < end {
                while cuts[cut_index].range.end() <= at {
                    cut_index += 1;
                }
                assert!(
                    cuts[cut_index].range.start() <= at,
                    "seed {seed}：{at} が漏れた"
                );
                at = cuts[cut_index].range.end().min(end);
            }
        }
        for cut in &cuts {
            if cut.reason == CutReason::Forced {
                assert!(cut.range.sample_count() >= ms_to_samples(10_000));
            }
        }
    }
}

#[test]
fn wrong_settings_are_refused() {
    let with = |edit: fn(&mut SegmenterConfig)| {
        let mut config = SegmenterConfig::default();
        edit(&mut config);
        Segmenter::new(config, 0).is_err()
    };
    assert!(!with(|_| {}));
    assert!(with(|c| c.speech_off = 0.6));
    assert!(with(|c| c.max_len = c.soft_len));
    assert!(with(|c| c.pad = c.pause + 1));
}
