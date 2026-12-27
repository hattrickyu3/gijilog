//! U-4（話し声の検出器）・U-5（区切りの値）を判断するための材料を集める。音声はメモリで扱い、書き出さない。

use minutes_core::domain::segment::CutReason;
use minutes_core::domain::time::ms_to_samples;
use minutes_core::engine::{RecognitionHints, Recognizer};
use minutes_core::speech::detector::{EarshotDetector, SpeechDetector, FRAME_SAMPLES};
use minutes_core::speech::resample::to_f32;
use minutes_core::speech::segmenter::{Cut, Segmenter, SegmenterConfig};
use serde_json::{json, Value};

use crate::support::{load_model, save_json, spread, AnyResult, Mono16kSource, Options};

/// 比較用の、音量だけによる検出器。静かな所の音量を追いかけ、そこから12dB大きければ話し声とみなす
#[derive(Default)]
struct LoudnessDetector {
    floor_db: Option<f32>,
}
impl SpeechDetector for LoudnessDetector {
    fn score(&mut self, frame: &[i16]) -> f32 {
        let power = to_f32(frame).iter().map(|v| v * v).sum::<f32>() / frame.len() as f32;
        let db = 10.0 * (power + 1e-10).log10();
        let floor = self.floor_db.get_or_insert(db);
        // 下がる時はすぐ、上がる時はゆっくり追う（毎秒 約1dB）
        *floor = if db < *floor { db } else { *floor + 0.016 };
        ((db - *floor) / 24.0).clamp(0.0, 1.0)
    }
    fn reset(&mut self) {
        self.floor_db = None;
    }
}

pub fn run(options: &Options) -> AnyResult<()> {
    let out = options.output_path("out")?;
    let samples = Mono16kSource::open(&options.path("wav")?, options.number_or("seconds", 600)?)?
        .read_all()?;
    let mut recognizer = load_model(&options.path("model")?)?;
    let pool = rayon::ThreadPoolBuilder::new().num_threads(8).build()?;

    let lengths = |min: u64, soft: u64, max: u64| SegmenterConfig {
        min_len: ms_to_samples(min * 1000),
        soft_len: ms_to_samples(soft * 1000),
        max_len: ms_to_samples(max * 1000),
        ..SegmenterConfig::default()
    };
    let mut results = Vec::new();
    for (name, config) in [
        ("earshot 5〜15秒（設計書の値）", lengths(5, 10, 15)),
        ("earshot 3〜10秒", lengths(3, 6, 10)),
        ("earshot 8〜24秒", lengths(8, 16, 24)),
    ] {
        let cuts = segment(&samples, &mut EarshotDetector::default(), config)?;
        results.push(describe(name, &cuts, &samples));
    }
    let earshot = segment(
        &samples,
        &mut EarshotDetector::default(),
        SegmenterConfig::default(),
    )?;
    let loudness = segment(
        &samples,
        &mut LoudnessDetector::default(),
        SegmenterConfig::default(),
    )?;
    results.push(describe("音量だけ 5〜15秒", &loudness, &samples));

    // 聞き逃しの目安：検出器が「話し声なし」とした所を認識にかけ、文字が出るか見る
    let mut missed = Vec::new();
    for (name, cuts) in [("earshot", &earshot), ("音量だけ", &loudness)] {
        let gaps = uncovered(cuts, samples.len() as u64);
        let (mut with_text, mut characters, mut checked) = (0, 0, 0.0);
        for (start, end) in &gaps {
            let pcm = to_f32(&samples[*start as usize..*end as usize]);
            let recognizer = &mut recognizer;
            let text = pool
                .install(move || recognizer.recognize(&pcm, &RecognitionHints::default()))?
                .text;
            checked += (end - start) as f64 / 16_000.0;
            with_text += usize::from(!text.is_empty());
            characters += text.chars().count();
        }
        missed.push(json!({
            "detector": name, "skippedParts": gaps.len(), "skippedSeconds": checked,
            "partsWithText": with_text, "characters": characters,
        }));
    }
    save_json(
        &out,
        &json!({
            "audioSeconds": samples.len() as f64 / 16_000.0,
            "segmentation": results,
            "textFoundOutsideSegments": missed,
        }),
    )
}

fn segment(
    samples: &[i16],
    detector: &mut dyn SpeechDetector,
    config: SegmenterConfig,
) -> AnyResult<Vec<Cut>> {
    let mut segmenter = Segmenter::new(config, 0)?;
    let mut cuts = Vec::new();
    for frame in samples.chunks(FRAME_SAMPLES) {
        let mut padded = frame.to_vec();
        padded.resize(FRAME_SAMPLES, 0);
        let score = detector.score(&padded);
        cuts.extend(segmenter.push(frame, score));
    }
    cuts.extend(segmenter.finish());
    Ok(cuts)
}

fn describe(name: &str, cuts: &[Cut], samples: &[i16]) -> Value {
    let seconds: Vec<f64> = cuts
        .iter()
        .map(|c| c.range.sample_count() as f64 / 16_000.0)
        .collect();
    let covered: f64 = seconds.iter().sum();
    json!({
        "name": name,
        "lines": cuts.len(),
        "forced": cuts.iter().filter(|c| c.reason == CutReason::Forced).count(),
        "shorterThan2s": seconds.iter().filter(|s| **s < 2.0).count(),
        "lengthSeconds": spread(&seconds),
        "coveredShare": covered / (samples.len() as f64 / 16_000.0),
    })
}

/// どの行にも入らなかった、0.5秒以上の所。30秒ごとに分ける
fn uncovered(cuts: &[Cut], total: u64) -> Vec<(u64, u64)> {
    let mut gaps = Vec::new();
    let mut position = 0;
    let ends = cuts
        .iter()
        .map(|c| (c.range.start(), c.range.end()))
        .chain([(total, total)]);
    for (start, end) in ends {
        while start.saturating_sub(position) >= ms_to_samples(500) {
            let stop = start.min(position + ms_to_samples(30_000));
            gaps.push((position, stop));
            position = stop;
        }
        position = end;
    }
    gaps
}
