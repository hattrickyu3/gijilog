//! ぎじログ（Rust側）の入力検証・契約（約束）をまとめる純粋クレート。
//! ファイル I/O やスレッド起動などの副作用は呼び出し側（Tauri コマンド層）に隔離する。

mod text;
mod voice;

pub use text::{TextEncoder, TextUnusable};
pub use voice::{HeardVoice, SpeakerEngine, VoiceUnusable, VOICE_WINDOW_SAMPLES};

use std::path::{Path, PathBuf};

use serde::Serialize;

pub const MIN_THREADS: usize = 1;
pub const MAX_THREADS: usize = 64;
pub const DEFAULT_RECOMMENDED_THREADS: usize = 8;

/// 検証済みの推論スレッド数。
///
/// 約束：
///   - 事前条件：1〜64 の整数
///   - いつでも：value() は 1〜64 の範囲内
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValidatedThreads(usize);

impl ValidatedThreads {
    pub fn new(value: usize) -> Result<Self, String> {
        if !(MIN_THREADS..=MAX_THREADS).contains(&value) {
            return Err(format!(
                "スレッド数は {MIN_THREADS}〜{MAX_THREADS} の範囲で指定してください（受け取った値：{value}）"
            ));
        }
        Ok(Self(value))
    }

    pub fn value(self) -> usize {
        self.0
    }
}

/// 検証済みの WAV 音声ファイルパス。
///
/// 約束：
///   - 事前条件：前後の空白を除いて空でなく、ファイル名本体があり、拡張子が .wav（大文字小文字問わず）であること
///   - いつでも：as_path() は非空の .wav パス
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedWavPath(PathBuf);

impl ValidatedWavPath {
    pub fn new(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("音声ファイルのパスを入力してください".into());
        }
        let path = PathBuf::from(trimmed);
        let is_wav = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("wav"))
            .unwrap_or(false);
        let has_stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| !s.is_empty() && s != ".wav")
            .unwrap_or(false);
        if !is_wav || !has_stem {
            return Err("音声ファイルはファイル名付きの .wav 形式を指定してください".into());
        }
        Ok(Self(path))
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

/// 検証済みのモデルファイルパス（.safetensors）。
///
/// 約束：
///   - 事前条件：前後の空白を除いて空でなく、拡張子が .safetensors（大文字小文字問わず）であること
///   - いつでも：as_path() は非空の .safetensors パス
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedModelPath(PathBuf);

impl ValidatedModelPath {
    pub fn new(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("モデルファイルのパスを入力してください".into());
        }
        let path = PathBuf::from(trimmed);
        let is_st = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("safetensors"))
            .unwrap_or(false);
        let has_stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| !s.is_empty())
            .unwrap_or(false);
        if !is_st || !has_stem {
            return Err("モデルファイルは .safetensors 形式を指定してください".into());
        }
        Ok(Self(path))
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

/// 画面側へ返すエンジンの疎通状態。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EngineStatus {
    pub engine_name: String,
    pub app_version: String,
    pub model_path: String,
    pub model_exists: bool,
    pub recommended_threads: usize,
}

/// 画面側へ返す単発文字起こし結果。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptionOutput {
    pub text: String,
    pub audio_seconds: f64,
    pub elapsed_ms: f64,
    pub rtf_x: f64,
    pub model_path: String,
}

/// 論理CPU数から推奨スレッド数を決定する（物理コア相当の上限8、最低1）。
///
/// 約束：
///   - 事前条件：available_parallelism は 0 以上の整数
///   - 事後条件：1..=DEFAULT_RECOMMENDED_THREADS の範囲内の値を返す（副作用なし）
pub fn recommend_threads(available_parallelism: usize) -> usize {
    if available_parallelism == 0 {
        return 1;
    }
    available_parallelism.min(DEFAULT_RECOMMENDED_THREADS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validated_threads_checks_bounds() {
        assert_eq!(ValidatedThreads::new(1).unwrap().value(), 1);
        assert_eq!(ValidatedThreads::new(8).unwrap().value(), 8);
        assert_eq!(ValidatedThreads::new(64).unwrap().value(), 64);
        assert!(ValidatedThreads::new(0).is_err());
        assert!(ValidatedThreads::new(65).is_err());
    }

    #[test]
    fn validated_wav_path_checks_extension_and_non_empty() {
        assert_eq!(
            ValidatedWavPath::new("  samples/a.wav  ")
                .unwrap()
                .as_path(),
            Path::new("samples/a.wav")
        );
        assert!(ValidatedWavPath::new("voice.WAV").is_ok());
        assert!(ValidatedWavPath::new("").is_err());
        assert!(ValidatedWavPath::new("   ").is_err());
        assert!(ValidatedWavPath::new("samples/a.mp3").is_err());
        assert!(ValidatedWavPath::new(".wav").is_err());
    }

    #[test]
    fn validated_model_path_checks_extension() {
        assert!(ValidatedModelPath::new("models/haas-ja-ternary.safetensors").is_ok());
        assert!(ValidatedModelPath::new("").is_err());
        assert!(ValidatedModelPath::new("models/model.bin").is_err());
        assert!(ValidatedModelPath::new(".safetensors").is_err());
    }

    #[test]
    fn recommend_threads_caps_at_default_max() {
        assert_eq!(recommend_threads(0), 1);
        assert_eq!(recommend_threads(1), 1);
        assert_eq!(recommend_threads(4), 4);
        assert_eq!(recommend_threads(8), 8);
        assert_eq!(recommend_threads(16), 8);
    }
}
