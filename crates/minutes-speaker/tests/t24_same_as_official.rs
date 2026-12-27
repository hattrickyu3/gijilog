//! T-24：声の特徴が、公式の実行部品（ONNX Runtime 1.x）の値と同じであること。
//!
//! 比べる音は計算で作ったもの（人の声ではない）。だから、手本の数字をリポジトリに置ける。
//! モデル（約51MB）は Git に入れていないので、`models/speaker.onnx` に置いてから、
//! `cargo test --release -p minutes-speaker -- --ignored` で確かめる。

use std::path::{Path, PathBuf};

use minutes_speaker::{SpeakerError, SpeakerModel, VoiceFeature, FEATURE_SIZE, WINDOW_SAMPLES};

const SAME_ENOUGH: f32 = 0.9999;

fn model() -> SpeakerModel {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models/speaker.onnx");
    SpeakerModel::load(&path).expect("models/speaker.onnx を置いてください")
}

/// のこぎり波と雑音。手本を作った式と同じで、整数だけで計算する
fn sound(kind: usize) -> Box<[f32; WINDOW_SAMPLES]> {
    let (mut random, period, step) = [(1_i64, 100, 4000), (7, 73, 2500), (42, 160, 6000)][kind];
    let mut samples = Box::new([0.0; WINDOW_SAMPLES]);
    for (n, sample) in samples.iter_mut().enumerate() {
        random = (random * 1_103_515_245 + 12_345) & 0x7fff_ffff;
        let value = if (n / step) % 3 == 0 {
            (random >> 16) % 401 - 200
        } else {
            let saw = ((n % period) * 2 * 6000 / period) as i64 - 6000;
            saw + (random >> 16) % 2001 - 1000
        };
        *sample = value as f32 / 32768.0;
    }
    samples
}

fn read_f32(path: &Path) -> Vec<f32> {
    let bytes = std::fs::read(path).unwrap();
    let (values, _) = bytes.as_chunks::<4>();
    values.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

fn official(values: &[f32]) -> VoiceFeature {
    VoiceFeature::from_values(values.try_into().unwrap()).unwrap()
}

#[test]
#[ignore = "モデル（約51MB）が要る"]
fn t24_synthetic_sounds_match_the_official_runtime() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/official_synthetic.f32");
    let expected = read_f32(&path);
    assert_eq!(expected.len(), 3 * FEATURE_SIZE);
    let model = model();
    for (kind, values) in expected.chunks(FEATURE_SIZE).enumerate() {
        let ours = model.describe(&sound(kind)).unwrap();
        let similarity = ours.similarity(&official(values));
        println!("計算で作った音{kind}：{similarity:.6}");
        assert!(similarity >= SAME_ENOUGH, "{similarity}");
    }
}

/// 本物の声での確認。声の特徴はリポジトリに置けないので、手本の置き場を環境変数で渡す
#[test]
#[ignore = "モデルと、リポジトリの外の手本が要る"]
fn t24_real_voices_match_the_official_runtime() {
    let Some(folder) = std::env::var_os("MINUTES_VOICE_CHECK").map(PathBuf::from) else {
        println!("MINUTES_VOICE_CHECK が無いので、確かめていません");
        return;
    };
    let expected = read_f32(&folder.join("official_voice.f32"));
    let sounds = read_f32(&folder.join("official_voice_pcm.f32"));
    let model = model();
    let similarities: Vec<f32> = sounds
        .chunks(WINDOW_SAMPLES)
        .zip(expected.chunks(FEATURE_SIZE))
        .map(|(sound, values)| {
            let ours = model.describe(sound.try_into().unwrap()).unwrap();
            ours.similarity(&official(values))
        })
        .collect();
    let lowest = similarities.iter().copied().fold(1.0, f32::min);
    println!("本物の声 {}個：最低 {lowest:.6}", similarities.len());
    assert!(!similarities.is_empty() && lowest >= SAME_ENOUGH);
}

#[test]
#[ignore = "モデル（約51MB）が要る"]
fn silence_and_broken_sound_do_not_crash() {
    let model = model();
    let mut window = Box::new([0.0; WINDOW_SAMPLES]);
    // 無音から何が出るかは決めない。落ちないことだけを約束する
    let _ = model.describe(&window);
    window[100] = f32::NAN;
    assert_eq!(
        model.describe(&window).err(),
        Some(SpeakerError::InvalidAudio)
    );
}

#[test]
fn a_missing_or_broken_model_is_an_error() {
    let missing = Path::new("no-such-folder/speaker.onnx");
    assert_eq!(
        SpeakerModel::load(missing).err(),
        Some(SpeakerError::ModelUnavailable)
    );
    let broken = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    assert_eq!(
        SpeakerModel::load(&broken).err(),
        Some(SpeakerError::ModelUnavailable)
    );
}
