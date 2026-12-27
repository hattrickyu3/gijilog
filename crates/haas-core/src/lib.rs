// Modified for Gijilog: added vocabulary boosting (`boost`, `boost_guard`, `text_encoder`,
// `transcribe_pcm16k_with_vocabulary`). `transcribe_pcm16k` is unchanged.

pub mod audio;
pub mod boost;
pub mod boost_guard;
pub mod decoder;
pub mod encoder;
pub mod frontend;
pub mod safetensors;
pub mod ternary;
pub mod text_encoder;
pub mod tokenizer;

use std::path::Path;
use std::time::Instant;

use thiserror::Error;

use crate::audio::{read_wav_mono_16k, segments};
use crate::boost::Vocabulary;
use crate::boost_guard::{has_speech, Strains};
use crate::decoder::Decoder;
use crate::encoder::Encoder;
use crate::frontend::Frontend;
use crate::safetensors::SafetensorsArchive;
use crate::tokenizer::SentencePieceDecoder;

#[derive(Debug, Error)]
pub enum HaasError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Invalid model archive: {0}")]
    InvalidFormat(String),
    #[error("Missing tensor: {0}")]
    MissingTensor(String),
    #[error("Invalid audio: {0}")]
    InvalidAudio(String),
}

#[derive(Debug, Clone)]
pub struct TranscribeResult {
    pub text: String,
    pub audio_seconds: f64,
    pub elapsed_ms: f64,
    pub rtf_x: f64,
}

/// Added for Gijilog. 単語帳つきの聞き取りの結果
#[derive(Debug, Clone)]
pub struct VocabularyResult {
    /// ふつうに聞き取った文字。`transcribe_pcm16k` の結果と同じ
    pub plain: String,
    /// 加点した聞き取りそのもの。見張りを通していないので、記録や計測にだけ使う
    pub boosted: String,
    /// 採る文字。見張りを通った違いだけが `plain` と違う
    pub chosen: String,
    /// `boosted` の文字のかたまりごとの、（終わりの位置, 無理の度合い）。計測に使う
    pub strains: Vec<(usize, f32)>,
    pub audio_seconds: f64,
    pub elapsed_ms: f64,
}

pub struct HaasModel {
    frontend: Frontend,
    encoder: Encoder,
    decoder: Decoder,
    tokenizer: SentencePieceDecoder,
}

impl HaasModel {
    pub fn load(path: impl AsRef<Path>) -> Result<Self, HaasError> {
        let ar = SafetensorsArchive::open(path)?;
        let frontend = Frontend::load(&ar)?;
        let encoder = Encoder::load(&ar)?;
        let decoder = Decoder::load(&ar)?;
        let tokenizer = SentencePieceDecoder::from_model_proto(ar.vocab_bytes()?)?;
        Ok(Self {
            frontend,
            encoder,
            decoder,
            tokenizer,
        })
    }

    pub fn transcribe_pcm16k(&self, wave: &[f32]) -> Result<TranscribeResult, HaasError> {
        if wave.is_empty() || wave.iter().any(|v| !v.is_finite()) {
            return Err(HaasError::InvalidAudio(
                "Input audio is empty or non-finite".into(),
            ));
        }
        let start = Instant::now();
        let mut text = String::new();
        for seg in segments(wave) {
            let (features, t_sub, valid_sub) = self.frontend.forward(seg);
            let enc_out = self.encoder.forward(&features, t_sub, valid_sub);
            let ids = self.decoder.decode(&enc_out, valid_sub);
            text.push_str(&self.tokenizer.decode(&ids));
        }
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        let audio_seconds = (wave.len() as f64) / 16_000.0;
        let rtf_x = if elapsed_ms > 0.0 {
            audio_seconds / (elapsed_ms / 1000.0)
        } else {
            0.0
        };
        Ok(TranscribeResult {
            text,
            audio_seconds,
            elapsed_ms,
            rtf_x,
        })
    }

    /// Added for Gijilog. 音の解析は1回、文字にするのは「ふつう」と「加点あり」の2回。
    ///
    /// 約束：`plain` は、単語帳に何が入っていても `transcribe_pcm16k` と同じ
    pub fn transcribe_pcm16k_with_vocabulary(
        &self,
        wave: &[f32],
        vocabulary: &Vocabulary,
    ) -> Result<VocabularyResult, HaasError> {
        if wave.is_empty() || wave.iter().any(|v| !v.is_finite()) {
            return Err(HaasError::InvalidAudio(
                "Input audio is empty or non-finite".into(),
            ));
        }
        let start = Instant::now();
        let mut result = VocabularyResult {
            plain: String::new(),
            boosted: String::new(),
            chosen: String::new(),
            strains: Vec::new(),
            audio_seconds: (wave.len() as f64) / 16_000.0,
            elapsed_ms: 0.0,
        };
        for seg in segments(wave) {
            let (features, t_sub, valid_sub) = self.frontend.forward(seg);
            let enc_out = self.encoder.forward(&features, t_sub, valid_sub);
            let plain = self
                .tokenizer
                .decode(&self.decoder.decode(&enc_out, valid_sub));
            if plain.is_empty() || !has_speech(seg) {
                result.boosted.push_str(&plain);
                result.chosen.push_str(&plain);
            } else {
                let picked = self
                    .decoder
                    .decode_with_bias(&enc_out, valid_sub, vocabulary.tree());
                let ids: Vec<u32> = picked.iter().map(|(id, _)| *id).collect();
                let boosted = self.tokenizer.decode(&ids);
                let ends = (1..=ids.len()).map(|n| self.tokenizer.decode(&ids[..n]).chars().count());
                let strains = Strains(ends.zip(picked.iter().map(|(_, strain)| *strain)).collect());
                let before = result.boosted.chars().count();
                let shifted = strains.0.iter().map(|(end, strain)| (before + end, *strain));
                result.strains.extend(shifted);
                result
                    .chosen
                    .push_str(&vocabulary.finder().choose(&plain, &boosted, &strains));
                result.boosted.push_str(&boosted);
            }
            result.plain.push_str(&plain);
        }
        result.elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        Ok(result)
    }

    pub fn transcribe_wav(&self, path: impl AsRef<Path>) -> Result<TranscribeResult, HaasError> {
        let wave = read_wav_mono_16k(path)?;
        self.transcribe_pcm16k(&wave)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs the Haas-ja v1.5 archives and work/demo.wav in the sibling haas-redux-15 checkout"]
    fn v15_ternary_and_q4_archives_transcribe_demo() {
        let redux = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../haas-redux-15");
        // The haas-redux-15 PyTorch FP32 reference prints this for both archives.
        let expected = "多くの場合、海外のギャップイヤーコースに入学することで、企画後に実際に大学に進学しやすくなります。";
        for name in ["haas-ja-ternary.safetensors", "haas-ja-q4.safetensors"] {
            let model = HaasModel::load(redux.join("output").join(name)).unwrap();
            let got = model.transcribe_wav(redux.join("work/demo.wav")).unwrap();
            assert_eq!(got.text, expected, "{name}");
        }
    }
}
