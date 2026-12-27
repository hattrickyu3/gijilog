//! 重みのファイル（safetensors）から、語ごとの数字の列を必要な分だけ読む。
//!
//! 表は全部で約99MBあるので、メモリには置かない。

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use serde::Deserialize;

const TABLE: &str = "embedding.weight";
/// 目次の大きさの上限。壊れたファイルで、大きなメモリを取らないため
const MAX_HEADER_BYTES: u64 = 1 << 20;
const VALUE_BYTES: usize = 4;

#[derive(Deserialize)]
struct Entry {
    dtype: String,
    shape: Vec<usize>,
    data_offsets: (u64, u64),
}

pub struct EmbeddingTable {
    file: File,
    start: u64,
    words: usize,
    width: usize,
}

impl EmbeddingTable {
    pub fn open(weights: &Path, width: usize) -> io::Result<Self> {
        let broken = || io::Error::new(io::ErrorKind::InvalidData, "重みのファイルの形が違う");
        let mut file = File::open(weights)?;
        let mut size = [0; 8];
        file.read_exact(&mut size)?;
        let size = u64::from_le_bytes(size);
        if size > MAX_HEADER_BYTES {
            return Err(broken());
        }
        let mut header = vec![0; size as usize];
        file.read_exact(&mut header)?;
        let mut header: HashMap<String, serde_json::Value> = serde_json::from_slice(&header)?;
        let entry: Entry = serde_json::from_value(header.remove(TABLE).ok_or_else(broken)?)?;
        let [words, actual_width] = entry.shape[..] else {
            return Err(broken());
        };
        let (from, to) = entry.data_offsets;
        let bytes = (words * actual_width * VALUE_BYTES) as u64;
        if entry.dtype != "F32" || actual_width != width || from.checked_add(bytes) != Some(to) {
            return Err(broken());
        }
        Ok(Self {
            file,
            start: 8 + size + from,
            words,
            width,
        })
    }

    /// 約束：`id` が表の外ならエラー。`out` の長さは列の長さ（`width`）と同じ
    pub fn read(&mut self, id: u32, out: &mut [f32]) -> io::Result<()> {
        if id as usize >= self.words || out.len() != self.width {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let mut bytes = vec![0; self.width * VALUE_BYTES];
        let at = self.start + u64::from(id) * bytes.len() as u64;
        self.file.seek(SeekFrom::Start(at))?;
        self.file.read_exact(&mut bytes)?;
        let (values, _) = bytes.as_chunks::<VALUE_BYTES>();
        for (out, value) in out.iter_mut().zip(values) {
            *out = f32::from_le_bytes(*value);
        }
        Ok(())
    }
}
