//! モデルの取得と照合。受け取るだけで、利用者の物は何も送らない（設計書 3.1、P1）。
//!
//! 約束：
//!   - 宛先は、下の埋め込みの一覧だけ。URL も送る中身も、外から受け取らない
//!   - 本文の無い GET だけを送る。利用者やアプリを見分けられる情報は付けない
//!   - 転送されても、モデルの配布元（`huggingface.co` と `*.hf.co`）の https 以外へは行かない
//!   - 成功を返すのは、大きさと SHA-256 が一覧と一致した時だけ。それ以外は受け取った分を消す

use std::fmt;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};
use ureq::http::Uri;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::Agent;

/// 取得できるもの。ここに無いものは取得できない
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnownAsset {
    /// 標準のモデル（約168MB）
    TernaryModel,
    /// 高精度のモデル（約323MB）
    Q4Model,
    /// 声を聞き分けるモデル（約51MB）
    SpeakerModel,
    /// 文を読むモデルの重み（約126MB）
    TextModel,
    /// 文を読むモデルの語の表（約6MB）
    TextWords,
}

/// 取得するものの宛先と、受け取るはずの中身
struct Source {
    url: &'static str,
    bytes: u64,
    sha256: &'static str,
}

impl KnownAsset {
    pub const ALL: [Self; 5] = [
        Self::TernaryModel,
        Self::Q4Model,
        Self::SpeakerModel,
        Self::TextModel,
        Self::TextWords,
    ];

    /// 宛先には版の番号（コミット）が入っていて、配布元が更新されても中身は変わらない
    const fn source(self) -> Source {
        match self {
            Self::TernaryModel => Source {
                url: "https://huggingface.co/StudioYebisu-ship-it/Haas-ja-v1.5-Ternary-4bit/resolve/fcf26b08e09086a101995644c6d29cfc28cf9563/output/haas-ja-ternary.safetensors",
                bytes: 176_211_094,
                sha256: "7336e3c5430803d504587f0365b16488f444116f6c6b8f087c57ceb62f0ab1c7",
            },
            Self::Q4Model => Source {
                url: "https://huggingface.co/StudioYebisu-ship-it/Haas-ja-v1.5-Ternary-4bit/resolve/fcf26b08e09086a101995644c6d29cfc28cf9563/output/haas-ja-q4.safetensors",
                bytes: 338_528_822,
                sha256: "559901173f1b651fea2d6c776d3eef2b1b69a857b7a31cb7043a38c05c62443f",
            },
            Self::SpeakerModel => Source {
                url: "https://huggingface.co/third-intelligence/Haas-ja-v1.5-ONNX/resolve/c456bae7792f550169e40c6141ce311f112795c7/Haas-ja-v1.5-int8/speaker.onnx",
                bytes: 51_206_672,
                sha256: "f7d34d354a5e6d00b55be8d5eba4fc1cc923a518ab068669d45264cdec10e74a",
            },
            Self::TextModel => Source {
                url: "https://huggingface.co/RikkaBotan/NexteraBERTv2-JaEn-extratiny/resolve/ba38c2b00938c19e3ea84729ac0b1a262bc06a47/model.safetensors",
                bytes: 125_892_904,
                sha256: "d69da37ca812f8abd60cb889adaa8d4a87d6b0805524ddb08f323e057b990aac",
            },
            Self::TextWords => Source {
                url: "https://huggingface.co/RikkaBotan/NexteraBERTv2-JaEn-extratiny/resolve/ba38c2b00938c19e3ea84729ac0b1a262bc06a47/tokenizer.json",
                bytes: 6_276_955,
                sha256: "bf110a740c20a40bf766e1caca1f755880834c3a980ea71760a8ceb109b3f9b7",
            },
        }
    }

    pub const fn bytes(self) -> u64 {
        self.source().bytes
    }

    pub const fn sha256(self) -> &'static str {
        self.source().sha256
    }
}

#[derive(Debug)]
pub enum FetchError {
    /// 人が取りやめた
    Cancelled,
    /// つながらない、途中で切れた、配布元が断った
    Network(String),
    /// 受け取ったものが、一覧の中身と違う
    WrongContents,
    /// 受け取ったものを書けない
    Write(std::io::Error),
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => write!(f, "取りやめました"),
            Self::Network(why) => write!(f, "{why}"),
            Self::WrongContents => write!(f, "受け取ったファイルの中身が、正しいものと違いました"),
            Self::Write(e) => write!(f, "ファイルに書けませんでした：{e}"),
        }
    }
}

impl std::error::Error for FetchError {}

/// 転送をたどる回数の上限
const MAX_REDIRECTS: usize = 5;
const CONNECT_LIMIT: Duration = Duration::from_secs(15);
/// 何も届かないまま、この時間が過ぎたら切れたとみなす。取りやめが効くまでの最長でもある
const SILENCE_LIMIT: Duration = Duration::from_secs(15);
/// アプリも利用者も見分けられない、一般的な名乗り
const USER_AGENT: &str = "model-downloader";
const CHUNK: usize = 256 * 1024;

/// `asset` を `dest` へ取得し、照合する。`on_progress` には、受け取った合計の大きさを渡す。
///
/// 約束：成功を返した時、`dest` の中身は一覧と一致し、ディスクに書き終わっている。
/// 失敗か取りやめの時、`dest` は残らない
pub fn fetch_verified(
    asset: KnownAsset,
    dest: &Path,
    on_progress: &mut dyn FnMut(u64),
    cancel: &AtomicBool,
) -> Result<(), FetchError> {
    fetch(&asset.source(), &DISTRIBUTOR, dest, on_progress, cancel)
}

/// 行ってよい宛先の決まり
struct Reach {
    https_only: bool,
    is_allowed_host: fn(&str) -> bool,
}

/// モデルの配布元だけ。`huggingface.co` から `*.hf.co` の倉庫へ転送される
const DISTRIBUTOR: Reach = Reach {
    https_only: true,
    is_allowed_host: |host| host == "huggingface.co" || host.ends_with(".hf.co"),
};

impl Reach {
    fn allows(&self, uri: &Uri) -> bool {
        let is_https = uri.scheme_str() == Some("https");
        (is_https || !self.https_only) && uri.host().is_some_and(self.is_allowed_host)
    }
}

fn fetch(
    source: &Source,
    reach: &Reach,
    dest: &Path,
    on_progress: &mut dyn FnMut(u64),
    cancel: &AtomicBool,
) -> Result<(), FetchError> {
    let result = open_body(source.url, reach, cancel)
        .and_then(|mut body| save_checked(&mut body, source, dest, on_progress, cancel));
    if result.is_err() {
        let _ = fs::remove_file(dest);
    }
    result
}

/// 暗号化の通信。Windows では、最初から入っている仕組みと証明書を使う
#[cfg(windows)]
fn tls() -> TlsConfig {
    TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build()
}

/// Android には、Rust からそのまま使える仕組みが無い。部品の中の証明書の一覧で、相手を確かめる
#[cfg(not(windows))]
fn tls() -> TlsConfig {
    TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::WebPki)
        .build()
}

fn agent(reach: &Reach) -> Agent {
    Agent::config_builder()
        .https_only(reach.https_only)
        .max_redirects(0) // 行き先を1つずつ確かめるため、自分でたどる
        .http_status_as_error(false)
        .user_agent(USER_AGENT)
        .tls_config(tls())
        .timeout_connect(Some(CONNECT_LIMIT))
        .timeout_per_read(Some(SILENCE_LIMIT))
        .build()
        .new_agent()
}

/// 転送をたどり、本文を読めるところまで進める
fn open_body(url: &str, reach: &Reach, cancel: &AtomicBool) -> Result<impl Read, FetchError> {
    let network = |why: String| FetchError::Network(why);
    let agent = agent(reach);
    let mut uri: Uri = url
        .parse()
        .map_err(|_| network("宛先が正しくない".into()))?;
    for _ in 0..=MAX_REDIRECTS {
        if cancel.load(Ordering::Relaxed) {
            return Err(FetchError::Cancelled);
        }
        if !reach.allows(&uri) {
            return Err(network("配布元ではない場所へ転送された".into()));
        }
        let response = agent
            .get(&uri)
            .call()
            .map_err(|e| network(format!("つながりません：{e}")))?;
        let status = response.status();
        if status.is_success() {
            return Ok(response.into_body().into_reader());
        }
        if !status.is_redirection() {
            return Err(network(format!(
                "配布元の返事が {} でした",
                status.as_u16()
            )));
        }
        uri = response
            .headers()
            .get("location")
            .and_then(|place| place.to_str().ok())
            .and_then(|place| next_place(&uri, place))
            .ok_or_else(|| network("転送先が分からない".into()))?;
    }
    Err(network("転送が多すぎる".into()))
}

/// 転送先。`/` で始まる書き方なら、同じ場所の中として読む
fn next_place(from: &Uri, place: &str) -> Option<Uri> {
    if place.starts_with('/') && !place.starts_with("//") {
        format!("{}://{}{place}", from.scheme_str()?, from.authority()?)
            .parse()
            .ok()
    } else {
        place.parse().ok()
    }
}

fn save_checked(
    body: &mut impl Read,
    source: &Source,
    dest: &Path,
    on_progress: &mut dyn FnMut(u64),
    cancel: &AtomicBool,
) -> Result<(), FetchError> {
    let mut file = File::create(dest).map_err(FetchError::Write)?;
    let mut hasher = Sha256::new();
    let mut chunk = vec![0; CHUNK];
    let mut received = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(FetchError::Cancelled);
        }
        let size = match body.read(&mut chunk) {
            Ok(0) => break,
            Ok(size) => size,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(FetchError::Network(format!("途中で切れました：{e}"))),
        };
        received += size as u64;
        if received > source.bytes {
            return Err(FetchError::WrongContents);
        }
        file.write_all(&chunk[..size]).map_err(FetchError::Write)?;
        hasher.update(&chunk[..size]);
        on_progress(received);
    }
    let sha256: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if received != source.bytes || sha256 != source.sha256 {
        return Err(FetchError::WrongContents);
    }
    file.sync_all().map_err(FetchError::Write)
}

#[cfg(test)]
mod tests;
