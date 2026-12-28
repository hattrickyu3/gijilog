//! 利用者が選んだ音声ファイル（wav・mp3・m4a）を、アプリの作業用の音声に変える。
//!
//! たとえると、いろいろな形の瓶から、いつもの同じ瓶へ移し替える所。移した後は、録音した物と見分けが
//! 付かない。読み解くのはこの PC の中だけで、元のファイルは読むだけ。

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use symphonia::core::codecs::audio::well_known::CODEC_ID_MP3;
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as MediaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, Track, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::TimeBase;
use thiserror::Error;

use super::audio::WorkingAudioWriter;
use super::StoreError;
use crate::domain::time::ms_to_samples;
use crate::speech::resample::{to_i16, ResampleError, ToMono16k};

/// 選ぶ窓に出す拡張子
pub const AUDIO_EXTENSIONS: [&str; 3] = ["wav", "mp3", "m4a"];
/// 取り込める長さの上限（24時間）。書き出す WAV の上限（約37時間）より短くしておく
const MAX_SAMPLES: u64 = ms_to_samples(24 * 60 * 60 * 1000);
/// 読めない所がこれより短ければ、傷んでいるとは言わない。切り取った mp3 の頭は、ふつうに少し読めない
const HARMLESS_LOSS_MS: u64 = 1_000;

#[derive(Debug, Error)]
pub enum AudioFileError {
    #[error("ファイルを読めませんでした。つながっているか、ほかのアプリが使っていないか確かめて、もう一度選んでください（{0}）")]
    Unreadable(io::Error),
    #[error("この音声の形式は読めません。wav・mp3・m4a のファイルを選ぶか、別のアプリで wav に変えてから選んでください")]
    Unsupported,
    #[error("このファイルには、読み取れる音が入っていません。別のファイルを選んでください")]
    NoSound,
    #[error("音声が長すぎます。24時間より短く分けてから選んでください")]
    TooLong,
    #[error("音の変換に失敗しました。別のアプリで wav に変えてから選んでください（{0}）")]
    Convert(#[from] ResampleError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("取り込みを取りやめました")]
    Cancelled,
}

/// 変え終えた音声
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Converted {
    /// 16kHz での長さ（サンプル数）
    pub samples: u64,
    /// 途中に読めない所があったか、最後まで読めなかったか
    pub is_damaged: bool,
}

/// 音声ファイルを 16kHz・1ch に変え、`folder` に作業用の音声として書く。
///
/// 約束：
///   - 元のファイルは読むだけで、変えない。通信もしない
///   - 変え方はマイクの音と同じ（全チャンネルの平均 → 16kHz）。16kHz・1ch・16bit の WAV なら、
///     1サンプルも変わらない
///   - 途中の読めない所は、長さが分かれば、その長さの無音にして、後ろの時刻をずらさない。長さも
///     分からないほど壊れた所は、詰まる（ふつうの再生アプリと同じ）
///   - `on_progress` には、読み終えた割合（0〜100）を、増えた時だけ渡す。最後は必ず100
///   - `is_cancelled` が真になったら `Cancelled` を返す。書きかけのファイルを消すのは、呼んだ側
///   - `Ok` なら長さは1以上で、音は全部ディスクに届いている
pub fn convert_to_working(
    source: &Path,
    folder: &Path,
    on_progress: &mut dyn FnMut(u8),
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Converted, AudioFileError> {
    let mut file = OutsideAudio::open(source)?;
    let mut writer = WorkingAudioWriter::create(folder)?;
    let mut converter: Option<(Shape, ToMono16k)> = None;
    let mut shown = 0;
    while let Some(sound) = file.next_sound()? {
        if is_cancelled() {
            return Err(AudioFileError::Cancelled);
        }
        // 途中で周波数かチャンネル数が替わったら、そこまでを出し切って、新しい形で続ける
        if converter.as_ref().is_some_and(|(s, _)| *s != sound.shape) {
            finish(converter.take(), &mut writer)?;
        }
        let (_, current) = match &mut converter {
            Some(current) => current,
            None => {
                let Shape { rate, channels } = sound.shape;
                converter.insert((sound.shape, ToMono16k::new(rate, channels)?))
            }
        };
        writer.append(&to_i16(&current.push(&sound.samples)?))?;
        if writer.total_samples() > MAX_SAMPLES {
            return Err(AudioFileError::TooLong);
        }
        let percent = file.percent();
        if percent > shown {
            shown = percent;
            on_progress(percent);
        }
    }
    finish(converter, &mut writer)?;
    writer.sync()?;
    if writer.written_samples() == 0 {
        return Err(AudioFileError::NoSound);
    }
    // 音の後ろに目次などが付いたファイルでは、最後まで読まずに終わる
    if shown < 100 {
        on_progress(100);
    }
    Ok(Converted {
        samples: writer.written_samples(),
        is_damaged: file.ended_early || file.missing_ms() > HARMLESS_LOSS_MS,
    })
}

fn finish(
    converter: Option<(Shape, ToMono16k)>,
    writer: &mut WorkingAudioWriter,
) -> Result<(), AudioFileError> {
    if let Some((_, converter)) = converter {
        writer.append(&to_i16(&converter.finish()?))?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    rate: u32,
    channels: u16,
}

/// ひと続きの音。チャンネルが交互に並ぶ
struct Sound {
    shape: Shape,
    samples: Vec<f32>,
}

/// 外の音声ファイル1つ。頭から順に読む
struct OutsideAudio {
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    time_base: Option<TimeBase>,
    /// 最後に読めた音の形。読めない所を無音で埋めるのに使う
    shape: Option<Shape>,
    /// ファイルに書いてある長さ。当てにならない物なら `None`
    promised_ms: Option<u64>,
    heard_ms: f64,
    lost_ms: f64,
    ended_early: bool,
    read_bytes: Arc<AtomicU64>,
    total_bytes: u64,
}

impl OutsideAudio {
    fn open(path: &Path) -> Result<Self, AudioFileError> {
        let file = File::open(path).map_err(AudioFileError::Unreadable)?;
        let total_bytes = file.metadata().map_err(AudioFileError::Unreadable)?.len();
        let read_bytes = Arc::<AtomicU64>::default();
        let counted = CountedFile {
            file,
            total_bytes,
            position: read_bytes.clone(),
        };
        let mut hint = Hint::new();
        if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(extension);
        }
        let reader = symphonia::default::get_probe()
            .probe(
                &hint,
                MediaSourceStream::new(Box::new(counted), Default::default()),
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(cannot_open)?;
        let track = reader
            .default_track(TrackType::Audio)
            .ok_or(AudioFileError::NoSound)?;
        let params = track.codec_params.as_ref().and_then(|p| p.audio());
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(
                params.ok_or(AudioFileError::Unsupported)?,
                &AudioDecoderOptions::default(),
            )
            .map_err(cannot_open)?;
        Ok(Self {
            track_id: track.id,
            time_base: track.time_base,
            promised_ms: promised_ms(track),
            heard_ms: 0.0,
            reader,
            decoder,
            shape: None,
            lost_ms: 0.0,
            ended_early: false,
            read_bytes,
            total_bytes,
        })
    }

    /// 次の音。終わりなら `None`。
    ///
    /// 約束：ファイルの中身が壊れているだけなら `Err` にせず、読める所を続ける。
    /// ディスクから読めなくなった時だけ `Err`
    fn next_sound(&mut self) -> Result<Option<Sound>, AudioFileError> {
        loop {
            let packet = match self.reader.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => return Ok(None),
                Err(MediaError::IoError(e)) if e.kind() != io::ErrorKind::UnexpectedEof => {
                    return Err(AudioFileError::Unreadable(e));
                }
                Err(_) => {
                    self.ended_early = true;
                    return Ok(None);
                }
            };
            if packet.track_id != self.track_id {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(heard) if heard.is_empty() => {}
                Ok(heard) => {
                    let shape = Shape {
                        rate: heard.spec().rate(),
                        channels: heard.spec().channels().count() as u16,
                    };
                    self.shape = Some(shape);
                    let mut samples = Vec::new();
                    heard.copy_to_vec_interleaved(&mut samples);
                    self.heard_ms += heard.frames() as f64 * 1000.0 / f64::from(shape.rate);
                    return Ok(Some(Sound { shape, samples }));
                }
                Err(_) => {
                    let ms = self
                        .time_base
                        .map_or(0.0, |base| to_ms(packet.dur.get(), base));
                    self.lost_ms += ms;
                    // 頭の読めない所は、まだ形が分からないので、詰める
                    if let Some(shape) = self.shape {
                        let frames = (ms / 1000.0 * f64::from(shape.rate)).round() as usize;
                        if frames > 0 {
                            return Ok(Some(Sound {
                                shape,
                                samples: vec![0.0; frames * usize::from(shape.channels)],
                            }));
                        }
                    }
                }
            }
        }
    }

    /// 読めなかった長さ。`next_sound` が `None` を返した後に聞く
    fn missing_ms(&self) -> u64 {
        let promised = self.promised_ms.unwrap_or(0) as f64;
        self.lost_ms.max(promised - self.heard_ms) as u64
    }

    /// 読み終えた割合（0〜100）
    fn percent(&self) -> u8 {
        let read = self.read_bytes.load(Ordering::Relaxed);
        (read.min(self.total_bytes) * 100 / self.total_bytes.max(1)) as u8
    }
}

fn to_ms(duration: u64, base: TimeBase) -> f64 {
    duration as f64 * 1000.0 * f64::from(base.numer.get()) / f64::from(base.denom.get())
}

/// ファイルに書いてある長さ。長さの札の無い mp3 では、部品が大きさから見積もった値で、
/// 外れることがあるので使わない
fn promised_ms(track: &Track) -> Option<u64> {
    let audio = track.codec_params.as_ref()?.audio()?;
    if audio.codec == CODEC_ID_MP3 && track.delay.is_none() {
        return None;
    }
    Some(to_ms(track.duration?.get(), track.time_base?) as u64)
}

fn cannot_open(error: MediaError) -> AudioFileError {
    match error {
        MediaError::IoError(e) if e.kind() != io::ErrorKind::UnexpectedEof => {
            AudioFileError::Unreadable(e)
        }
        _ => AudioFileError::Unsupported,
    }
}

/// どこまで読んだかが、外から見えるファイル
struct CountedFile {
    file: File,
    total_bytes: u64,
    position: Arc<AtomicU64>,
}

impl Read for CountedFile {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.file.read(buffer)?;
        self.position.fetch_add(count as u64, Ordering::Relaxed);
        Ok(count)
    }
}

impl Seek for CountedFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let position = self.file.seek(to)?;
        self.position.store(position, Ordering::Relaxed);
        Ok(position)
    }
}

impl MediaSource for CountedFile {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.total_bytes)
    }
}
