//! 録音の部品だけを確かめる道具。音は保存せず、大きさだけを表示する。
//!
//! ```text
//! cargo run -p minutes-capture --example sound_check -- list
//! cargo run -p minutes-capture --example sound_check -- level <マイクの番号> <秒>
//! cargo run -p minutes-capture --example sound_check -- play <WAV> <再生する機器の名前の一部>
//! ```

use std::error::Error;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use minutes_capture::SystemMicrophones;
use minutes_core::recording::mic::{MicPiece, Microphones};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["list"] => list(),
        ["level", id, seconds] => level(id, seconds.parse()?),
        ["play", wav, device] => play(wav, device),
        _ => Err("使い方：list ／ level <番号> <秒> ／ play <WAV> <機器の名前の一部>".into()),
    }
}

fn list() -> Result<(), Box<dyn Error>> {
    for mic in SystemMicrophones.list()? {
        let mark = if mic.is_default { "（既定）" } else { "" };
        println!("録音 {}{mark}\n     {}", mic.name, mic.id);
    }
    for device in cpal::default_host().output_devices()? {
        println!("再生 {}", device.description()?.name());
    }
    Ok(())
}

fn level(id: &str, seconds: u64) -> Result<(), Box<dyn Error>> {
    let mut mic = SystemMicrophones.open(id)?;
    println!("{} Hz で開きました", mic.sample_rate());
    let started = Instant::now();
    let (mut total, mut dropped) = (0usize, 0u64);
    for second in 1..=seconds {
        let (mut peak, mut heard) = (0.0f32, 0usize);
        while started.elapsed() < Duration::from_secs(second) {
            while let Some(piece) = mic.read()? {
                match piece {
                    MicPiece::Audio(samples) => {
                        heard += samples.len();
                        peak = samples.iter().fold(peak, |p, v| p.max(v.abs()));
                    }
                    MicPiece::Dropped(len) => dropped += len,
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        total += heard;
        println!("{second}秒目 {heard}サンプル 最大の大きさ {peak:.4}");
    }
    mic.stop();
    println!("合計 {total}サンプル、取りこぼし {dropped}サンプル");
    Ok(())
}

fn play(wav: &str, device_name: &str) -> Result<(), Box<dyn Error>> {
    let mut reader = hound::WavReader::open(wav)?;
    let spec = reader.spec();
    let source_rate = f64::from(spec.sample_rate);
    let samples = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<Vec<_>, _>>()?,
        hound::SampleFormat::Int => {
            let full = (1u32 << (spec.bits_per_sample - 1)) as f32;
            let samples = reader.samples::<i32>();
            samples
                .map(|s| s.map(|v| v as f32 / full))
                .collect::<Result<Vec<_>, _>>()?
        }
    };
    let device = cpal::default_host()
        .output_devices()?
        .find(|d| {
            d.description()
                .is_ok_and(|x| x.name().contains(device_name))
        })
        .ok_or("その名前の再生機器がありません")?;
    let config = device.default_output_config()?.config();
    let channels = usize::from(config.channels);
    let step = source_rate / f64::from(config.sample_rate);
    let frames = (samples.len() as f64 / step) as usize;
    let position = Arc::new(AtomicUsize::new(0));
    let shared = position.clone();
    let stream = device.build_output_stream(
        config,
        move |out: &mut [f32], _| {
            for frame in out.chunks_exact_mut(channels) {
                let at = shared.fetch_add(1, Ordering::Relaxed) as f64 * step;
                let left = samples.get(at as usize).copied().unwrap_or(0.0);
                let right = samples.get(at as usize + 1).copied().unwrap_or(0.0);
                frame.fill(left + (right - left) * at.fract() as f32);
            }
        },
        |error| eprintln!("再生の失敗：{error}"),
        None,
    )?;
    stream.play()?;
    while position.load(Ordering::Relaxed) < frames {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(200));
    println!("再生し終わりました");
    Ok(())
}
