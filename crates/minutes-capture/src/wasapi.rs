//! `cpal`（Windows は WASAPI の共有モード）で、選んだマイクだけを開く。

use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{DeviceId, ErrorKind, InputCallbackInfo, SampleFormat, SizedSample, StreamInstant};
use minutes_core::recording::mic::{MicError, MicInfo, MicInput, MicPiece, Microphones};

use crate::awake;
use crate::handoff::{handoff, Receiver, Sender};

/// 音声係が遅れても失わずに待てる長さ（秒、設計書 6.1）
const BUFFER_SECONDS: usize = 10;
/// マイクが開くのを待つ上限
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
/// OS が「音が途切れた」と言った時に、無音で埋める上限。
/// これより長い途切れは PC が眠っていた間とみなし、埋めない（音の時間軸は録れた長さ）
const LONGEST_OS_GAP: Duration = Duration::from_secs(10);

/// この PC のマイク
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemMicrophones;

impl Microphones for SystemMicrophones {
    fn list(&self) -> Result<Vec<MicInfo>, MicError> {
        let host = cpal::default_host();
        let default_id = host.default_input_device().and_then(|d| d.id().ok());
        let devices = host.input_devices().map_err(|e| mic_error(&e))?;
        Ok(devices
            .filter_map(|device| {
                let id = device.id().ok()?;
                let name = device
                    .description()
                    .map_or_else(|_| "名前の分からないマイク".to_owned(), |d| d.name().into());
                Some(MicInfo {
                    is_default: Some(&id) == default_id.as_ref(),
                    id: id.to_string(),
                    name,
                })
            })
            .collect())
    }

    /// 番号で1台を選んで開く。「Windows の既定」という仮の機器は使わない
    /// （既定が替わった時に、録っている相手まで替わるのを防ぐ）
    fn open(&self, id: &str) -> Result<Box<dyn MicInput>, MicError> {
        let id = DeviceId::from_str(id).map_err(|_| MicError::NotFound)?;
        let device = cpal::default_host()
            .device_by_id(&id)
            .filter(DeviceTrait::supports_input)
            .ok_or(MicError::NotFound)?;
        Ok(Box::new(OpenMic::open(&device)?))
    }

    fn keep_awake(&self, on: bool) {
        awake::keep_awake(on);
    }
}

/// 開いているマイク1台
struct OpenMic {
    /// 止めたら無くなる
    stream: Option<cpal::Stream>,
    receiver: Receiver,
    sample_rate: u32,
    /// 最初に起きた、続けられない失敗
    failure: Arc<OnceLock<MicError>>,
}

impl OpenMic {
    fn open(device: &cpal::Device) -> Result<Self, MicError> {
        let supported = device.default_input_config().map_err(|e| mic_error(&e))?;
        let config = supported.config();
        let capacity = config.sample_rate as usize * BUFFER_SECONDS;
        let (sender, receiver) = handoff(capacity);
        let failure = Arc::new(OnceLock::new());
        let stream = match supported.sample_format() {
            SampleFormat::F32 => build(device, config, sender, &failure, |v: f32| v),
            SampleFormat::I16 => build(device, config, sender, &failure, |v: i16| {
                f32::from(v) / 32_768.0
            }),
            SampleFormat::I32 => build(device, config, sender, &failure, |v: i32| {
                (f64::from(v) / 2_147_483_648.0) as f32
            }),
            other => Err(MicError::Failed(format!("扱えない音の形式です：{other}"))),
        }?;
        stream.play().map_err(|e| mic_error(&e))?;
        Ok(Self {
            stream: Some(stream),
            receiver,
            sample_rate: config.sample_rate,
            failure,
        })
    }
}

impl MicInput for OpenMic {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn read(&mut self) -> Result<Option<MicPiece>, MicError> {
        // 失敗を先に見てから音を見る。逆だと、間に届いた最後の音を取り残す
        let failure = self.failure.get().cloned();
        if let Some(piece) = self.receiver.read() {
            return Ok(Some(piece));
        }
        if self.stream.is_none() {
            return Ok(self.receiver.trailing_loss());
        }
        failure.map_or(Ok(None), Err)
    }

    fn stop(&mut self) {
        // 捨てると、コールバックのスレッドが終わるまで待ってから戻る
        self.stream = None;
    }
}

fn build<T: SizedSample + Send + 'static>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut sender: Sender,
    failure: &Arc<OnceLock<MicError>>,
    to_f32: impl Fn(T) -> f32 + Copy + Send + 'static,
) -> Result<cpal::Stream, MicError> {
    let channels = usize::from(config.channels);
    let has_skipped = Arc::new(AtomicBool::new(false));
    let skipped = has_skipped.clone();
    let failure = failure.clone();
    let mut clock = CaptureClock::new(config.sample_rate);
    device
        .build_input_stream(
            config,
            move |samples: &[T], info: &InputCallbackInfo| {
                let frames = (samples.len() / channels) as u64;
                let captured_at = info.timestamp().capture;
                let missing = clock.advance(captured_at, frames);
                if has_skipped.swap(false, Ordering::Relaxed) {
                    sender.lose(missing);
                }
                sender.send(samples, channels, to_f32);
            },
            move |error: cpal::Error| match error.kind() {
                ErrorKind::Xrun => skipped.store(true, Ordering::Relaxed),
                // 録音は続いている。知らせだけ
                ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged => {}
                _ => {
                    let _ = failure.set(mic_error(&error));
                }
            },
            Some(OPEN_TIMEOUT),
        )
        .map_err(|e| mic_error(&e))
}

/// 音の届いた時刻から、間が何サンプル抜けたかを数える
struct CaptureClock {
    rate: u32,
    /// 次の音が始まるはずの時刻
    expected: Option<StreamInstant>,
}

impl CaptureClock {
    fn new(rate: u32) -> Self {
        Self {
            rate,
            expected: None,
        }
    }

    /// `at` に始まる `frames` サンプルが届いた。その前に抜けていた長さを返す
    fn advance(&mut self, at: StreamInstant, frames: u64) -> u64 {
        let gap = self
            .expected
            .and_then(|expected| at.checked_duration_since(expected))
            .filter(|gap| *gap <= LONGEST_OS_GAP)
            .unwrap_or_default();
        let length = Duration::from_secs_f64(frames as f64 / f64::from(self.rate));
        self.expected = at.checked_add(length);
        (gap.as_secs_f64() * f64::from(self.rate)).round() as u64
    }
}

fn mic_error(error: &cpal::Error) -> MicError {
    match error.kind() {
        ErrorKind::DeviceNotAvailable => MicError::NotFound,
        ErrorKind::PermissionDenied => MicError::Denied,
        _ => MicError::Failed(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_sound_is_counted_from_the_capture_time() {
        let mut clock = CaptureClock::new(48_000);
        let at = |ms: u64| StreamInstant::new(ms / 1_000, (ms % 1_000) as u32 * 1_000_000);
        assert_eq!(clock.advance(at(5_000), 480), 0, "最初は比べる相手がいない");
        assert_eq!(clock.advance(at(5_010), 480), 0);
        assert_eq!(clock.advance(at(5_120), 480), 4_800, "100ミリ秒抜けた");
        assert_eq!(clock.advance(at(5_100), 480), 0, "時刻が戻っても数えない");
        assert_eq!(
            clock.advance(at(3_600_000), 480),
            0,
            "眠っていた間は埋めない"
        );
    }

    #[test]
    fn an_unknown_microphone_is_not_replaced_by_another() {
        let mics = SystemMicrophones;
        let missing = "wasapi:{0.0.1.00000000}.{00000000-0000-0000-0000-000000000000}";
        assert!(matches!(mics.open(missing), Err(MicError::NotFound)));
        assert!(matches!(mics.open(""), Err(MicError::NotFound)));
    }
}
