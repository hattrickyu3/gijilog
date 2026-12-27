//! 試験用の入口で共通に使う道具。

use std::collections::HashMap;
use std::error::Error;
use std::path::{Path, PathBuf};

use minutes_core::engine::catalog::KNOWN_MODELS;
use minutes_core::engine::haas::HaasRecognizer;
use minutes_core::ports::{Clock, IdSource};
use minutes_core::speech::resample::{to_f32, to_i16, ToMono16k};
use minutes_core::store::audio::WavSource;
use minutes_core::store::save_root::find_sync_service;
use serde_json::{json, Value};

pub type AnyResult<T> = Result<T, Box<dyn Error>>;

pub struct Options(HashMap<String, String>);

impl Options {
    pub fn parse(args: impl Iterator<Item = String>) -> AnyResult<Self> {
        let mut found = HashMap::new();
        let mut args = args.peekable();
        while let Some(arg) = args.next() {
            let name = arg
                .strip_prefix("--")
                .ok_or_else(|| format!("{arg} の前に --名前 を付けてください"))?
                .to_owned();
            let value = args
                .next_if(|next| !next.starts_with("--"))
                .unwrap_or_default();
            found.insert(name, value);
        }
        Ok(Self(found))
    }
    pub fn text(&self, name: &str) -> AnyResult<&str> {
        self.0
            .get(name)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("--{name} を指定してください").into())
    }
    pub fn text_or<'a>(&'a self, name: &str, default: &'a str) -> &'a str {
        self.text(name).unwrap_or(default)
    }
    pub fn number_or(&self, name: &str, default: u64) -> AnyResult<u64> {
        match self.0.get(name) {
            Some(raw) => Ok(raw
                .parse()
                .map_err(|_| format!("--{name} は整数にしてください"))?),
            None => Ok(default),
        }
    }
    pub fn has(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }
    pub fn path(&self, name: &str) -> AnyResult<PathBuf> {
        Ok(PathBuf::from(self.text(name)?))
    }
    /// 書き込む場所。音声がクラウドへ上がらないよう、同期フォルダの中は断る（P1、設計書 9.2）
    pub fn output_path(&self, name: &str) -> AnyResult<PathBuf> {
        let path = std::path::absolute(self.path(name)?)?;
        if let Some(service) = find_sync_service(&path) {
            return Err(format!(
                "書き出し先が{service}と同期しています。同期されない場所を選んでください"
            )
            .into());
        }
        Ok(path)
    }
}

pub struct SystemClock;
impl Clock for SystemClock {
    fn now_rfc3339(&self) -> String {
        chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
    }
}

pub struct UlidSource;
impl IdSource for UlidSource {
    fn next_id(&self) -> String {
        ulid::Ulid::generate().to_string()
    }
}

/// モデルを読む。公開されている2種類のどちらかでなければ断る
pub fn load_model(path: &Path) -> AnyResult<HaasRecognizer> {
    let sha256 = minutes_core::store::audio::sha256_file(path)?;
    let model = KNOWN_MODELS
        .iter()
        .find(|known| known.sha256 == sha256)
        .ok_or("知らないモデルです。scripts/download_model.py で取得したものを使ってください")?;
    Ok(HaasRecognizer::load_verified(
        path,
        model.variant.as_str(),
        &sha256,
    )?)
}

/// WAV を頭から 16kHz・1ch で少しずつ読む。`max_seconds` で止まる
pub struct Mono16kSource {
    wav: WavSource,
    converter: Option<ToMono16k>,
    frames_left: u64,
    step: usize,
}

impl Mono16kSource {
    pub fn open(path: &Path, max_seconds: u64) -> AnyResult<Self> {
        let wav = WavSource::open(path)?;
        Ok(Self {
            converter: Some(ToMono16k::new(wav.sample_rate(), wav.channels())?),
            frames_left: max_seconds * u64::from(wav.sample_rate()),
            step: wav.sample_rate() as usize / 10,
            wav,
        })
    }

    /// 次の約0.1秒分。終わりなら `None`
    pub fn next_chunk(&mut self) -> AnyResult<Option<Vec<i16>>> {
        let want = self.step.min(self.frames_left as usize);
        let raw = self.wav.read_frames(want)?;
        if raw.is_empty() {
            return Ok(match self.converter.take() {
                Some(converter) => Some(to_i16(&converter.finish()?)),
                None => None,
            });
        }
        self.frames_left -= (raw.len() / usize::from(self.wav.channels())) as u64;
        let converter = self.converter.as_mut().ok_or("読み終えた音声です")?;
        Ok(Some(to_i16(&converter.push(&to_f32(&raw))?)))
    }

    pub fn read_all(mut self) -> AnyResult<Vec<i16>> {
        let mut all = Vec::new();
        while let Some(chunk) = self.next_chunk()? {
            all.extend(chunk);
        }
        Ok(all)
    }
}

/// 最小・中央・最大・平均。値が無ければ null
pub fn spread(values: &[f64]) -> Value {
    if values.is_empty() {
        return Value::Null;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let round = |v: f64| (v * 100.0).round() / 100.0;
    json!({
        "count": sorted.len(),
        "min": round(sorted[0]),
        "median": round(sorted[sorted.len() / 2]),
        "max": round(sorted[sorted.len() - 1]),
        "mean": round(sorted.iter().sum::<f64>() / sorted.len() as f64),
    })
}

pub fn save_json(path: &Path, value: &Value) -> AnyResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(value)?;
    std::fs::write(path, &text)?;
    println!("{text}");
    Ok(())
}

/// これまでに使ったメモリの最大値（MiB）
pub fn peak_memory_mib() -> f64 {
    memory_mib().0
}

/// 今使っているメモリ（MiB）
pub fn current_memory_mib() -> f64 {
    memory_mib().1
}

/// （最大, 今）
#[cfg(windows)]
fn memory_mib() -> (f64, f64) {
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        page_faults: u32,
        peak_working_set: usize,
        working_set: usize,
        others: [usize; 6],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn K32GetProcessMemoryInfo(p: *mut std::ffi::c_void, c: *mut Counters, cb: u32) -> i32;
    }
    let mut counters = Counters::default();
    let size = std::mem::size_of::<Counters>() as u32;
    // 安全：Counters は PROCESS_MEMORY_COUNTERS と同じ並びで、大きさも正しく渡している
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    if ok == 0 {
        return (0.0, 0.0);
    }
    let mib = |bytes: usize| bytes as f64 / (1024.0 * 1024.0);
    (mib(counters.peak_working_set), mib(counters.working_set))
}

#[cfg(not(windows))]
fn memory_mib() -> (f64, f64) {
    (0.0, 0.0)
}
