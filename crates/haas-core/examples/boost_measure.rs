//! Added for Gijilog (not part of the upstream Haas Voice sources).
//!
//! 語彙ブーストの計測（T-19・T-21）。WAV ごとに「ふつう」と「単語帳つき」で聞き取り、JSON に書く。
//!   cargo run --release -p haas-core --example boost_measure -- <モデル> <WAVのフォルダ> <語.json> <出力.json>
//! 語.json は `[["表記", ["読み", …]], …]`。空の配列なら、ふつうの聞き取りだけをする。
//! 聞き取った文字は出力のファイルにだけ書き、画面には出さない。

use std::time::Instant;

use haas_core::audio::read_wav_mono_16k;
use haas_core::boost::{Vocabulary, VocabularyWord};
use haas_core::text_encoder::TextEncoder;
use haas_core::HaasModel;
use serde_json::{json, Map, Value};

type AnyError = Box<dyn std::error::Error>;

fn main() -> Result<(), AnyError> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [model_path, wavs, words, output] = args.as_slice() else {
        return Err("モデル・WAVのフォルダ・語.json・出力.json を渡してください".into());
    };
    let words: Vec<(String, Vec<String>)> = serde_json::from_slice(&std::fs::read(words)?)?;
    let words: Vec<VocabularyWord> = words
        .into_iter()
        .map(|(surface, readings)| VocabularyWord { surface, readings })
        .collect();
    let model = HaasModel::load(model_path)?;
    let started = Instant::now();
    let encoder = TextEncoder::from_model_file(model_path)?;
    let encoder_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = Instant::now();
    let vocabulary = Vocabulary::new(&words, &encoder);
    let build_ms = started.elapsed().as_secs_f64() * 1000.0;

    let mut files: Vec<_> = std::fs::read_dir(wavs)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<_, _>>()?;
    files.retain(|path| path.extension().is_some_and(|e| e == "wav"));
    files.sort();
    let mut lines = Map::new();
    let (mut audio, mut elapsed_ms) = (0.0, 0.0);
    for file in files {
        let wave = read_wav_mono_16k(&file)?;
        let line = match &vocabulary {
            None => {
                let result = model.transcribe_pcm16k(&wave)?;
                audio += result.audio_seconds;
                elapsed_ms += result.elapsed_ms;
                json!({ "plain": result.text })
            }
            Some(vocabulary) => {
                let result = model.transcribe_pcm16k_with_vocabulary(&wave, vocabulary)?;
                audio += result.audio_seconds;
                elapsed_ms += result.elapsed_ms;
                json!({ "plain": result.plain, "boosted": result.boosted, "chosen": result.chosen, "strains": result.strains })
            }
        };
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        lines.insert(name.into_owned(), line);
    }
    let summary = json!({
        "words": words.len(),
        "words_used": vocabulary.as_ref().map_or(0, Vocabulary::word_count),
        "audio_seconds": audio,
        "elapsed_ms": elapsed_ms,
        "read_vocabulary_ms": encoder_ms,
        "build_word_tree_ms": build_ms,
    });
    println!("{summary}");
    let result: Value = json!({ "summary": summary, "lines": lines });
    std::fs::write(output, serde_json::to_vec_pretty(&result)?)?;
    Ok(())
}
