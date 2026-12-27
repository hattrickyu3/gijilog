//! 音声ファイルの読み書き。作業用 PCM と書き出した WAV の違いは、ここで隠す。

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::atomic::rename_with_retry;
use super::{IoContext, StoreError};
use crate::domain::session::{AudioLocation, SessionDoc};
use crate::domain::time::{ms_to_samples, SampleRange, SAMPLE_RATE};

pub const WORKING_AUDIO_NAME: &str = "audio.pcm";
const BYTES_PER_SAMPLE: u64 = 2;
/// 100ミリ秒ごとにファイルへ書く
const WRITE_EVERY: usize = ms_to_samples(100) as usize;
/// 5秒ごとにディスクへ確定する
const SYNC_EVERY: u64 = ms_to_samples(5_000);
const COPY_SAMPLES: usize = 64 * 1024;

// ---- 作業用 PCM へ書く ----

/// 作業用 PCM への追記。
///
/// 約束：
///   - `append` した音は、100ミリ秒分たまるごとにファイルへ、5秒ごとにディスクへ届く
///   - `flush` が成功したら、それまでの音は全部ファイルから読める
pub struct WorkingAudioWriter {
    path: PathBuf,
    file: File,
    waiting: Vec<i16>,
    written: u64,
    synced: u64,
}

impl WorkingAudioWriter {
    /// 新しく作る。既にあれば失敗する（前の録音を消さないため）
    pub fn create(session_folder: &Path) -> Result<Self, StoreError> {
        let path = session_folder.join(WORKING_AUDIO_NAME);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .at("音声ファイルの作成", &path)?;
        Ok(Self {
            path,
            file,
            waiting: Vec::with_capacity(WRITE_EVERY),
            written: 0,
            synced: 0,
        })
    }

    pub fn append(&mut self, samples: &[i16]) -> Result<(), StoreError> {
        self.waiting.extend_from_slice(samples);
        if self.waiting.len() >= WRITE_EVERY {
            self.flush()?;
        }
        if self.written - self.synced >= SYNC_EVERY {
            self.sync()?;
        }
        Ok(())
    }

    /// 溜まっている分をファイルへ書く
    pub fn flush(&mut self) -> Result<(), StoreError> {
        if self.waiting.is_empty() {
            return Ok(());
        }
        // 途中まで書いて失敗した後でも位置がずれないよう、毎回あるべき場所から書く
        self.file
            .seek(SeekFrom::Start(self.written * BYTES_PER_SAMPLE))
            .and_then(|_| self.file.write_all(&to_bytes(&self.waiting)))
            .at("音声の書き込み", &self.path)?;
        self.written += self.waiting.len() as u64;
        self.waiting.clear();
        Ok(())
    }

    /// ディスクに確定する
    pub fn sync(&mut self) -> Result<(), StoreError> {
        self.flush()?;
        self.file.sync_data().at("音声の確定", &self.path)?;
        self.synced = self.written;
        Ok(())
    }

    /// ファイルに書けた音の長さ
    pub fn written_samples(&self) -> u64 {
        self.written
    }

    /// 書けずに残っている音をあきらめ、書けた所で終わりにする。書けた長さを返す
    pub fn discard_unwritten(&mut self) -> u64 {
        self.waiting.clear();
        // 途中まで書けた半端な分を切り落とす。できなくても、次の追記が正しい位置から上書きする
        let _ = self.file.set_len(self.written * BYTES_PER_SAMPLE);
        self.written
    }

    /// 受け取った音の長さ（まだファイルに書いていない分を含む）
    pub fn total_samples(&self) -> u64 {
        self.written + self.waiting.len() as u64
    }
}

// ---- 範囲を読む ----

/// 音声の範囲を読む。作業用 PCM でも書き出した WAV でも同じに使える
#[derive(Debug)]
pub struct AudioReader {
    path: PathBuf,
    file: File,
    data_offset: u64,
    total_samples: u64,
}

impl AudioReader {
    /// 記録された置き場所の音声を開く。`Missing` なら失敗する
    pub fn open(
        session_folder: &Path,
        export_folder: Option<&Path>,
        location: &AudioLocation,
    ) -> Result<Self, StoreError> {
        match (location, export_folder) {
            (AudioLocation::Working, _) => Self::open_pcm(&session_folder.join(WORKING_AUDIO_NAME)),
            (AudioLocation::Exported { file_name, .. }, Some(folder)) => {
                Self::open_wav(&folder.join(file_name))
            }
            _ => Err(StoreError::Invalid {
                path: session_folder.to_owned(),
                why: "音声が見つかりません".into(),
            }),
        }
    }

    pub fn open_pcm(path: &Path) -> Result<Self, StoreError> {
        let file = File::open(path).at("音声を開くこと", path)?;
        let bytes = file.metadata().at("音声を開くこと", path)?.len();
        Ok(Self {
            path: path.to_owned(),
            file,
            data_offset: 0,
            total_samples: bytes / BYTES_PER_SAMPLE,
        })
    }

    /// アプリが書き出した形（16kHz・16bit・1ch）の WAV を開く
    pub fn open_wav(path: &Path) -> Result<Self, StoreError> {
        let mut file = File::open(path).at("音声を開くこと", path)?;
        let header = read_wav_header(&mut file, path)?;
        if (u64::from(header.sample_rate), header.channels) != (SAMPLE_RATE, 1) {
            return Err(StoreError::Invalid {
                path: path.to_owned(),
                why: "16kHz・1チャンネルの WAV ではありません".into(),
            });
        }
        Ok(Self {
            path: path.to_owned(),
            file,
            data_offset: header.data_offset,
            total_samples: header.data_bytes / BYTES_PER_SAMPLE,
        })
    }

    pub fn total_samples(&self) -> u64 {
        self.total_samples
    }

    /// 約束：範囲が音声の長さの中にあること。ちょうどその長さの音を返す
    pub fn read_range(&mut self, range: SampleRange) -> Result<Vec<i16>, StoreError> {
        if range.end() > self.total_samples {
            return Err(StoreError::Invalid {
                path: self.path.clone(),
                why: format!(
                    "音声の長さ（{}）を超える範囲です（{}〜{}）",
                    self.total_samples,
                    range.start(),
                    range.end()
                ),
            });
        }
        let mut bytes = vec![0u8; (range.sample_count() * BYTES_PER_SAMPLE) as usize];
        self.file
            .seek(SeekFrom::Start(
                self.data_offset + range.start() * BYTES_PER_SAMPLE,
            ))
            .and_then(|_| self.file.read_exact(&mut bytes))
            .at("音声の読み込み", &self.path)?;
        Ok(from_bytes(&bytes))
    }
}

/// 今、再生できる音声.wav の場所。
///
/// 約束：実物を開いて確かめる。無い、または長さが記録と違えば `None`。
/// 記録は変えない（USB を挿し直せば、また再生できるように）
pub fn playable_audio(doc: &SessionDoc) -> Option<PathBuf> {
    let AudioLocation::Exported { file_name, .. } = doc.track().location() else {
        return None;
    };
    let path = doc.export().folder.as_ref()?.join(file_name);
    let reader = AudioReader::open_wav(&path).ok()?;
    (reader.total_samples() == doc.track().total_samples()).then_some(path)
}

// ---- WAV に書き出す ----

const WAV_HEADER_BYTES: u64 = 44;

/// 音声全体を WAV として `folder\file_name` に書き出し、中身の SHA-256 を返す（設計書 9.3）。
///
/// 約束：
///   - 一時名で書き、読み直して SHA-256 が合ってから本物の名前にする
///   - 失敗したら一時ファイルを消す。元の音声には触らない
pub fn export_wav(
    reader: &mut AudioReader,
    folder: &Path,
    file_name: &str,
) -> Result<String, StoreError> {
    let dest = folder.join(file_name);
    let temp = folder.join(format!("{file_name}.tmp"));
    let result = write_verified_wav(reader, &temp).and_then(|sha256| {
        rename_with_retry(&temp, &dest).at("音声の書き出し", &dest)?;
        Ok(sha256)
    });
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn write_verified_wav(reader: &mut AudioReader, temp: &Path) -> Result<String, StoreError> {
    const ACTION: &str = "音声の書き出し";
    let total = reader.total_samples();
    let header = wav_header(total).ok_or_else(|| StoreError::Invalid {
        path: temp.to_owned(),
        why: "音声が長すぎて WAV にできません（約37時間まで）".into(),
    })?;
    let mut file = File::create(temp).at(ACTION, temp)?;
    let mut hasher = Sha256::new();
    hasher.update(header);
    file.write_all(&header).at(ACTION, temp)?;
    let mut position = 0;
    while position < total {
        let end = (position + COPY_SAMPLES as u64).min(total);
        let Ok(range) = SampleRange::new(position, end) else {
            break;
        };
        let bytes = to_bytes(&reader.read_range(range)?);
        hasher.update(&bytes);
        file.write_all(&bytes).at(ACTION, temp)?;
        position = end;
    }
    file.sync_all().at(ACTION, temp)?;
    drop(file);
    let written = to_hex(&hasher.finalize());
    if sha256_file(temp)? != written {
        return Err(StoreError::VerifyFailed(temp.to_owned()));
    }
    Ok(written)
}

fn wav_header(total_samples: u64) -> Option<[u8; WAV_HEADER_BYTES as usize]> {
    let data_bytes = u32::try_from(total_samples.checked_mul(BYTES_PER_SAMPLE)?).ok()?;
    let riff_bytes = data_bytes.checked_add(WAV_HEADER_BYTES as u32 - 8)?;
    let rate = SAMPLE_RATE as u32;
    let mut header = [0u8; WAV_HEADER_BYTES as usize];
    header[0..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&riff_bytes.to_le_bytes());
    header[8..16].copy_from_slice(b"WAVEfmt ");
    header[16..20].copy_from_slice(&16u32.to_le_bytes());
    header[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    header[22..24].copy_from_slice(&1u16.to_le_bytes()); // 1チャンネル
    header[24..28].copy_from_slice(&rate.to_le_bytes());
    header[28..32].copy_from_slice(&(rate * BYTES_PER_SAMPLE as u32).to_le_bytes());
    header[32..34].copy_from_slice(&(BYTES_PER_SAMPLE as u16).to_le_bytes());
    header[34..36].copy_from_slice(&16u16.to_le_bytes());
    header[36..40].copy_from_slice(b"data");
    header[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    Some(header)
}

// ---- 外の WAV を頭から読む ----

/// 16bit PCM の WAV を頭から少しずつ読む。周波数とチャンネル数は問わない。読み取り専用
pub struct WavSource {
    path: PathBuf,
    file: BufReader<File>,
    header: WavHeader,
    bytes_left: u64,
}

impl WavSource {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let mut file = File::open(path).at("音声を開くこと", path)?;
        let header = read_wav_header(&mut file, path)?;
        file.seek(SeekFrom::Start(header.data_offset))
            .at("音声の読み込み", path)?;
        Ok(Self {
            path: path.to_owned(),
            file: BufReader::new(file),
            bytes_left: header.data_bytes,
            header,
        })
    }
    pub fn sample_rate(&self) -> u32 {
        self.header.sample_rate
    }
    pub fn channels(&self) -> u16 {
        self.header.channels
    }
    /// 次の音を最大 `max_frames` 個（1個＝全チャンネル1組）読む。終わりなら空
    pub fn read_frames(&mut self, max_frames: usize) -> Result<Vec<i16>, StoreError> {
        let frame_bytes = BYTES_PER_SAMPLE * u64::from(self.header.channels);
        let want =
            (max_frames as u64 * frame_bytes).min(self.bytes_left / frame_bytes * frame_bytes);
        let mut bytes = vec![0u8; want as usize];
        self.file
            .read_exact(&mut bytes)
            .at("音声の読み込み", &self.path)?;
        self.bytes_left -= want;
        Ok(from_bytes(&bytes))
    }
}

#[derive(Debug, Clone, Copy)]
struct WavHeader {
    sample_rate: u32,
    channels: u16,
    data_offset: u64,
    data_bytes: u64,
}

fn read_wav_header(file: &mut File, path: &Path) -> Result<WavHeader, StoreError> {
    let invalid = |why: &str| StoreError::Invalid {
        path: path.to_owned(),
        why: why.to_owned(),
    };
    let file_bytes = file.metadata().at("音声を開くこと", path)?.len();
    let mut riff = [0u8; 12];
    file.read_exact(&mut riff)
        .map_err(|_| invalid("WAV ファイルではありません"))?;
    if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
        return Err(invalid("WAV ファイルではありません"));
    }
    let mut format: Option<(u32, u16)> = None;
    let mut position = 12u64;
    loop {
        let mut chunk = [0u8; 8];
        file.seek(SeekFrom::Start(position))
            .and_then(|_| file.read_exact(&mut chunk))
            .map_err(|_| invalid("WAV の音の部分が見つかりません"))?;
        let size = u64::from(u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]));
        position += 8;
        match &chunk[0..4] {
            b"fmt " => {
                let mut fmt = [0u8; 16];
                if size < 16 {
                    return Err(invalid("WAV の形式の欄が短すぎます"));
                }
                file.read_exact(&mut fmt)
                    .map_err(|_| invalid("WAV の形式を読めません"))?;
                let kind = u16::from_le_bytes([fmt[0], fmt[1]]);
                let channels = u16::from_le_bytes([fmt[2], fmt[3]]);
                let rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
                let bits = u16::from_le_bytes([fmt[14], fmt[15]]);
                if kind != 1 || bits != 16 || channels == 0 || rate == 0 {
                    return Err(invalid("16bit PCM の WAV だけ読めます"));
                }
                format = Some((rate, channels));
            }
            b"data" => {
                let (sample_rate, channels) =
                    format.ok_or_else(|| invalid("WAV の形式の欄がありません"))?;
                return Ok(WavHeader {
                    sample_rate,
                    channels,
                    data_offset: position,
                    data_bytes: size.min(file_bytes - position),
                });
            }
            _ => {}
        }
        position += size + (size & 1);
    }
}

// ---- 小さな道具 ----

/// ファイルの中身の SHA-256（小文字の16進）
pub fn sha256_file(path: &Path) -> Result<String, StoreError> {
    let mut file = File::open(path).at("ファイルの照合", path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buffer[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e).at("ファイルの照合", path),
        }
    }
    Ok(to_hex(&hasher.finalize()))
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    to_hex(&Sha256::digest(bytes))
}

pub(super) fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn to_bytes(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn from_bytes(bytes: &[u8]) -> Vec<i16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b))
        .collect()
}
