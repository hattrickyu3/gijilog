//! `haas-core` を `Recognizer` の約束に合わせる。

use std::cell::RefCell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use haas_core::boost::{is_usable, Vocabulary, VocabularyWord};
use haas_core::text_encoder::TextEncoder;
use haas_core::HaasModel;

use super::vocabulary::WordList;
use super::{
    check_input, Capabilities, EngineInfo, Recognition, RecognitionHints, RecognizeError,
    Recognizer, VocabularyUse,
};
use crate::domain::segment::VocabularyStamp;
use crate::domain::UnknownFields;
use crate::store::audio::sha256_file;

pub const ENGINE_NAME: &str = "haas-core";

/// 異常終了したら捨てて、次に使う時に作り直す入れ物。
///
/// 約束：`run` の中で panic しても外へは出さず `Crashed` を返す。壊れたかもしれない中身は
/// 二度と使わず、次の `run` は作り直したもので動く
struct Reloading<M> {
    load: Box<dyn Fn() -> Result<M, RecognizeError> + Send>,
    slot: Mutex<Option<M>>,
}

impl<M> Reloading<M> {
    fn new(
        load: impl Fn() -> Result<M, RecognizeError> + Send + 'static,
    ) -> Result<Self, RecognizeError> {
        let first = without_crashing(&load)??;
        Ok(Self {
            load: Box::new(load),
            slot: Mutex::new(Some(first)),
        })
    }

    fn run<T>(&self, work: impl FnOnce(&M) -> T) -> Result<T, RecognizeError> {
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        let model = match slot.take() {
            Some(model) => model,
            None => without_crashing(&self.load)??,
        };
        let result = without_crashing(|| work(&model))?;
        // 異常終了した時はここに来ないので、壊れたかもしれないモデルは戻らない
        *slot = Some(model);
        Ok(result)
    }
}

/// 下ごしらえの済んだ単語帳
enum Prepared {
    Ready(Box<Vocabulary>),
    /// 短すぎる・書けない言葉ばかりで、使えるものが無い
    NothingUsable,
    /// 理由
    Broken(String),
}

/// 最後に使った単語帳。下ごしらえは、言葉が変わった時だけ行う
struct VocabularyShelf {
    model_path: PathBuf,
    /// 文字の変換の表。最初に要る時に1度だけ読む
    encoder: Option<Result<TextEncoder, String>>,
    last: Option<(String, Prepared)>,
}

impl VocabularyShelf {
    fn prepare(&mut self, list: &WordList) -> &mut Prepared {
        let is_same = |last: &(String, Prepared)| last.0 == list.sha256();
        if !self.last.as_ref().is_some_and(is_same) {
            self.last = None;
        }
        let (path, encoder) = (&self.model_path, &mut self.encoder);
        let prepared = self.last.get_or_insert_with(|| {
            let encoder = encoder.get_or_insert_with(|| read_encoder(path));
            let prepared = match encoder {
                Ok(encoder) => prepare(list, encoder),
                Err(why) => Prepared::Broken(why.clone()),
            };
            (list.sha256().to_owned(), prepared)
        });
        &mut prepared.1
    }
}

fn read_encoder(model_path: &Path) -> Result<TextEncoder, String> {
    match without_crashing(|| TextEncoder::from_model_file(model_path)) {
        Ok(Ok(encoder)) => Ok(encoder),
        Ok(Err(error)) => Err(error.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

fn prepare(list: &WordList, encoder: &TextEncoder) -> Prepared {
    let words: Vec<VocabularyWord> = list
        .words()
        .iter()
        .map(|word| VocabularyWord {
            surface: word.surface.clone(),
            readings: word.readings.clone(),
        })
        .collect();
    match without_crashing(|| Vocabulary::new(&words, encoder)) {
        Ok(Some(vocabulary)) => Prepared::Ready(Box::new(vocabulary)),
        Ok(None) => Prepared::NothingUsable,
        Err(error) => Prepared::Broken(error.to_string()),
    }
}

/// 言葉をモデルが書けるかを調べる道具。辞書の画面で使う
pub struct SpellingCheck(TextEncoder);

impl SpellingCheck {
    pub fn load(model_path: &Path) -> Result<Self, RecognizeError> {
        read_encoder(model_path)
            .map(Self)
            .map_err(RecognizeError::ModelUnavailable)
    }
    /// 3文字以上で、モデルの文字だけで書けるか
    pub fn can_listen_for(&self, spelling: &str) -> bool {
        is_usable(spelling, &self.0)
    }
}

/// Haas-ja による認識。
///
/// 約束：
///   - 単語帳が無い、または使える言葉が無い時は、Phase 1 と同じ聞き取りをする
///   - 単語帳を使えない時・単語帳つきの計算だけが失敗した時は、ふつうに聞き取り、
///     使えなかった理由を結果に添える（`VocabularyUse::Unavailable`）。同じ単語帳では二度と試さない
///   - 内部で異常終了（Rust の panic）してもアプリを落とさず `Crashed` を返し、次の呼び出しで
///     モデルを読み直す。スタックあふれやメモリ不足での強制終了は受け止められない
///   - 使うスレッドの数は、呼び出し側の rayon プールに従う
pub struct HaasRecognizer {
    info: EngineInfo,
    model: Reloading<HaasModel>,
    vocabulary: RefCell<VocabularyShelf>,
}

impl HaasRecognizer {
    /// モデルを読み、SHA-256 を計算する。`variant` は "ternary" か "q4"
    pub fn load(model_path: &Path, variant: &str) -> Result<Self, RecognizeError> {
        let model_sha256 =
            sha256_file(model_path).map_err(|e| RecognizeError::ModelUnavailable(e.to_string()))?;
        Self::load_verified(model_path, variant, &model_sha256)
    }

    /// 照合が済んでいるモデルを読む。`model_sha256` は、このファイルから計算した値であること
    pub fn load_verified(
        model_path: &Path,
        variant: &str,
        model_sha256: &str,
    ) -> Result<Self, RecognizeError> {
        let path = model_path.to_owned();
        Ok(Self {
            info: EngineInfo {
                name: ENGINE_NAME.into(),
                variant: variant.into(),
                model_sha256: model_sha256.into(),
            },
            model: Reloading::new(move || {
                HaasModel::load(&path).map_err(|e| RecognizeError::ModelUnavailable(e.to_string()))
            })?,
            vocabulary: RefCell::new(VocabularyShelf {
                model_path: model_path.to_owned(),
                encoder: None,
                last: None,
            }),
        })
    }

    fn listen(&self, pcm: &[f32]) -> Result<Recognition, RecognizeError> {
        let result = self
            .model
            .run(|model| model.transcribe_pcm16k(pcm))?
            .map_err(|e| RecognizeError::Engine(e.to_string()))?;
        Ok(Recognition::new(&result.text, result.elapsed_ms))
    }

    fn listen_with(
        &self,
        pcm: &[f32],
        vocabulary: &Vocabulary,
        sha256: &str,
    ) -> Result<Recognition, RecognizeError> {
        let result = self
            .model
            .run(|model| model.transcribe_pcm16k_with_vocabulary(pcm, vocabulary))?
            .map_err(|e| RecognizeError::Engine(e.to_string()))?;
        let stamp = VocabularyStamp {
            sha256: sha256.to_owned(),
            word_count: vocabulary.word_count(),
            unknown: UnknownFields::new(),
        };
        Ok(Recognition::with_vocabulary(
            &result.chosen,
            &result.plain,
            stamp,
            result.elapsed_ms,
        ))
    }
}

/// 単語帳つきの聞き取りを試し、だめなら `plain` で聞き取る。だめだった理由は単語帳の側に書き残す
fn listen_or_fall_back(
    prepared: &mut Prepared,
    with_words: impl FnOnce(&Vocabulary) -> Result<Recognition, RecognizeError>,
    plain: impl FnOnce() -> Result<Recognition, RecognizeError>,
) -> Result<Recognition, RecognizeError> {
    if let Prepared::Ready(vocabulary) = prepared {
        match with_words(vocabulary) {
            Ok(recognition) => return Ok(recognition),
            Err(error) => *prepared = Prepared::Broken(error.to_string()),
        }
    }
    let mut recognition = plain()?;
    if let Prepared::Broken(why) = prepared {
        recognition.vocabulary = VocabularyUse::Unavailable(why.clone());
    }
    Ok(recognition)
}

impl Recognizer for HaasRecognizer {
    fn info(&self) -> EngineInfo {
        self.info.clone()
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            vocabulary: true,
            ..Capabilities::default()
        }
    }

    fn recognize(
        &self,
        pcm: &[f32],
        hints: &RecognitionHints,
    ) -> Result<Recognition, RecognizeError> {
        check_input(pcm)?;
        let Some(list) = &hints.vocabulary else {
            return self.listen(pcm);
        };
        let mut shelf = self.vocabulary.borrow_mut();
        listen_or_fall_back(
            shelf.prepare(list),
            |vocabulary| self.listen_with(pcm, vocabulary, list.sha256()),
            || self.listen(pcm),
        )
    }
}

fn without_crashing<T>(work: impl FnOnce() -> T) -> Result<T, RecognizeError> {
    catch_unwind(AssertUnwindSafe(work)).map_err(|_| RecognizeError::Crashed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crash_inside_becomes_an_error() {
        assert_eq!(without_crashing(|| 1), Ok(1));
        let crashed = without_crashing(|| -> u32 { panic!("試験用の異常終了") });
        assert_eq!(crashed, Err(RecognizeError::Crashed));
    }

    #[test]
    fn the_next_line_works_after_a_crash_with_a_reloaded_model() {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::Arc;
        let loads = Arc::new(AtomicU32::new(0));
        let counter = loads.clone();
        let model =
            Reloading::new(move || Ok(counter.fetch_add(1, Ordering::Relaxed) + 1)).unwrap();
        assert_eq!(model.run(|m| *m), Ok(1));
        assert_eq!(model.run(|m| *m), Ok(1), "普段は読み直さない");
        let crashed = model.run(|_| -> u32 { panic!("試験用の異常終了") });
        assert_eq!(crashed, Err(RecognizeError::Crashed));
        assert_eq!(model.run(|m| *m), Ok(2), "読み直したモデルで続く");
        assert_eq!(loads.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_missing_or_broken_model_is_reported() {
        let missing = HaasRecognizer::load(Path::new("no-such-model.safetensors"), "ternary");
        assert!(matches!(missing, Err(RecognizeError::ModelUnavailable(_))));
        let not_a_model = HaasRecognizer::load(Path::new("Cargo.toml"), "ternary");
        assert!(not_a_model.is_err());
    }

    #[test]
    fn without_usable_words_it_listens_as_before_and_a_broken_list_is_reported() {
        let plain = || Ok(Recognition::new("ふつう", 1.0));
        let never = |_: &Vocabulary| panic!("呼ばれないはず");
        let heard = listen_or_fall_back(&mut Prepared::NothingUsable, never, plain).unwrap();
        assert_eq!(heard, Recognition::new("ふつう", 1.0));
        let mut broken = Prepared::Broken("理由".into());
        let heard = listen_or_fall_back(&mut broken, never, plain).unwrap();
        assert_eq!(heard.text, "ふつう");
        assert_eq!(heard.vocabulary, VocabularyUse::Unavailable("理由".into()));
    }

    /// 本物の文字の表が要る。モデルが無い所では確かめない（`haas-core` のテストと同じ扱い）
    #[test]
    fn a_failure_with_words_falls_back_to_plain_and_is_not_tried_again() {
        let model =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models/haas-ja-ternary.safetensors");
        if !model.exists() {
            println!("モデルが無いので確かめていません");
            return;
        }
        let words = [VocabularyWord {
            surface: "品質管理バランス".into(),
            readings: Vec::new(),
        }];
        let encoder = read_encoder(&model).unwrap();
        let vocabulary = Vocabulary::new(&words, &encoder).unwrap();
        let mut prepared = Prepared::Ready(Box::new(vocabulary));
        let plain = || Ok(Recognition::new("ふつう", 1.0));
        let mut tried = 0;
        for _ in 0..3 {
            let heard = listen_or_fall_back(
                &mut prepared,
                |_| {
                    tried += 1;
                    Err(RecognizeError::Crashed)
                },
                plain,
            );
            let heard = heard.unwrap();
            assert_eq!(heard.text, "ふつう");
            assert!(matches!(heard.vocabulary, VocabularyUse::Unavailable(_)));
        }
        assert_eq!(tried, 1);
        let check = SpellingCheck::load(&model).unwrap();
        assert!(check.can_listen_for("品質管理"));
        assert!(!check.can_listen_for("閾値") && !check.can_listen_for("𠮷野家の話"));
    }

    #[test]
    fn a_missing_letter_table_becomes_a_reason() {
        assert!(read_encoder(Path::new("no-such-model.safetensors")).is_err());
        assert!(read_encoder(Path::new("Cargo.toml")).is_err());
    }
}
