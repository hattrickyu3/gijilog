//! NexteraBERT v2 を動かし、文1つを、数字の列1つにする。

use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use minutes_contract::{TextEncoder, TextUnusable};
use thiserror::Error;
use tract_onnx::data_resolver::{MmapDataResolver, ModelDataResolver};
use tract_onnx::prelude::*;

use crate::embedding::EmbeddingTable;
use crate::vocabulary::Vocabulary;

/// 数字の列の長さ
pub const VECTOR_SIZE: usize = 256;
/// 1回の計算に入る語の数（始まりと終わりの印を含む）。書き出した手順の形と同じ
const SLOTS: usize = 128;
/// 計算の手順。重みは入っておらず、公式の配布物の中の場所だけを指す
const BODY: &[u8] = include_bytes!("../model/nexterabert-v2-body.onnx");

/// 約束：文の中身と数字の列を、文に含めない
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum TextEncoderError {
    #[error("文を調べる部品のモデルを読み込めません")]
    ModelUnavailable,
    #[error("文を調べる計算ができませんでした")]
    Failed,
}

/// 読み込んだモデル。
///
/// 約束：
///   - 1つの計算は1スレッドで終わる。渡された文は、計算が終わると残らない
///   - 中で異常終了しても、エラーとして返す
pub struct NexteraBert {
    plan: Arc<TypedRunnableModel>,
    table: EmbeddingTable,
    vocabulary: Vocabulary,
}

impl fmt::Debug for NexteraBert {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NexteraBert")
    }
}

/// 手順の中の「重みはここ」という印を、手元の重みのファイルに読み替える
struct WeightsAt(PathBuf);

impl ModelDataResolver for WeightsAt {
    fn read_bytes_from_path(
        &self,
        buf: &mut Vec<u8>,
        _: &Path,
        offset: usize,
        length: Option<usize>,
    ) -> TractResult<()> {
        MmapDataResolver.read_bytes_from_path(buf, &self.0, offset, length)
    }

    fn read_external(
        &self,
        buf: &mut Vec<u8>,
        _: &str,
        _: &str,
        offset: usize,
        length: Option<usize>,
    ) -> TractResult<()> {
        self.read_bytes_from_path(buf, &self.0, offset, length)
    }
}

impl NexteraBert {
    /// 重みと語の表を読む。中身の照合（SHA-256）は、呼ぶ側が先に済ませておくこと
    pub fn load(weights: &Path, vocabulary: &Path) -> Result<Self, TextEncoderError> {
        let build = || -> TractResult<Arc<TypedRunnableModel>> {
            let mut onnx = tract_onnx::onnx();
            onnx.provider = Arc::new(WeightsAt(weights.to_owned()));
            let proto = onnx.proto_model_for_read(&mut &*BODY)?;
            onnx.parse(&proto, Some(""))?
                .model
                .with_input_fact(0, f32::fact([1, SLOTS, VECTOR_SIZE]).into())?
                .with_input_fact(1, f32::fact([1, SLOTS]).into())?
                .into_optimized()?
                .into_runnable()
        };
        let vocabulary = Vocabulary::load(vocabulary)?;
        let table = EmbeddingTable::open(weights, VECTOR_SIZE)
            .map_err(|_| TextEncoderError::ModelUnavailable)?;
        let plan = catch_unwind(AssertUnwindSafe(build))
            .ok()
            .and_then(Result::ok)
            .ok_or(TextEncoderError::ModelUnavailable)?;
        Ok(Self {
            plan,
            table,
            vocabulary,
        })
    }

    /// 文1つを、数字の列にする。語ごとの列の平均。1回に入らない長い文は、分けて計算して平均する。
    ///
    /// 約束：返す列の長さは `VECTOR_SIZE` で、全部が有限の数。語が1つも無い文は 0 の列
    pub fn describe(&mut self, text: &str) -> Result<Vec<f32>, TextEncoderError> {
        let ids = self.vocabulary.split(text);
        let mut total = vec![0.0; VECTOR_SIZE];
        for part in ids.chunks(SLOTS - 2) {
            catch_unwind(AssertUnwindSafe(|| self.add_words(part, &mut total)))
                .ok()
                .and_then(Result::ok)
                .ok_or(TextEncoderError::Failed)?;
        }
        let count = ids.len().max(1) as f32;
        total.iter_mut().for_each(|v| *v /= count);
        if total.iter().all(|v| v.is_finite()) {
            Ok(total)
        } else {
            Err(TextEncoderError::Failed)
        }
    }

    /// 印を付けて計算し、語ごとの列を `total` に足す
    fn add_words(&mut self, words: &[u32], total: &mut [f32]) -> TractResult<()> {
        let mut input = vec![0.0_f32; SLOTS * VECTOR_SIZE];
        let mut is_word = vec![0.0_f32; SLOTS];
        let (start, end) = (self.vocabulary.start, self.vocabulary.end);
        let marked = [start]
            .into_iter()
            .chain(words.iter().copied())
            .chain([end]);
        let slots = input
            .as_chunks_mut::<VECTOR_SIZE>()
            .0
            .iter_mut()
            .zip(&mut is_word);
        // 余った所は 0 のまま。「語ではない」と伝えるので、結果に影響しない
        for (id, (slot, is_word)) in marked.zip(slots) {
            self.table.read(id, slot)?;
            *is_word = 1.0;
        }
        let input = Tensor::from_shape(&[1, SLOTS, VECTOR_SIZE], &input)?;
        let is_word = Tensor::from_shape(&[1, SLOTS], &is_word)?;
        let output = self.plan.run(tvec!(input.into(), is_word.into()))?;
        let values = output[0].to_plain_array_view::<f32>()?;
        let values = values.as_slice().unwrap_or_default();
        if values.len() != SLOTS * VECTOR_SIZE {
            return Err(TractError::msg("形が違う"));
        }
        for row in values
            .as_chunks::<VECTOR_SIZE>()
            .0
            .iter()
            .skip(1)
            .take(words.len())
        {
            total.iter_mut().zip(row).for_each(|(sum, v)| *sum += v);
        }
        Ok(())
    }
}

impl TextEncoder for NexteraBert {
    fn encode(&mut self, sentence: &str) -> Result<Vec<f32>, TextUnusable> {
        self.describe(sentence).map_err(|_| TextUnusable)
    }
}
