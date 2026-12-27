//! AI とつなぐ：パイプの開け閉めと、つなぐ部品の書き出し（設計書 MCP の 4.2節）。
//!
//! 約束：
//!   - 議事録を読む・書く判断はしない。`MinutesService::answer_ai` に渡し、返事をそのまま返す
//!   - 設定がオフの間、パイプは存在しない
//!   - 合い札の元の文字は、つなぐ部品の中にだけ書く。画面にも設定にも渡さない
//!   - Tauri を知らない。画面なしの試験（T-53）が、このファイルをそのまま使う

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::{fs, io};

use minutes_core::domain::view::{AppError, ErrorCode};
use minutes_core::service::MinutesService;
use minutes_core::store::settings::AiPeerKind;
use minutes_link::{new_pass, LinkReply, LinkRequest, LinkServer, OpenError};
use serde_json::{json, Value};

const RELAY: &str = "gijilog-mcp.exe";
const PASS: &str = "pass.txt";
const PACK: &str = "ぎじログ.mcpb";

/// 中継ぎの exe の中身を出す人
pub type RelayBytes = fn() -> io::Result<Vec<u8>>;

/// つなぐ部品の置き場所
pub struct Connection {
    /// 利用者が AI の側へ渡すもの。デスクトップの AI アプリなら `.mcpb`、ほかは中継ぎの exe
    pub file: PathBuf,
    /// AI の側に貼る文字。ファイルを渡す時は無い
    pub paste: Option<String>,
}

/// 「AI とつなぐ」の窓口
pub struct AiDoor {
    service: Arc<MinutesService>,
    pipe: String,
    /// つなぐ部品を作るフォルダ
    parts: PathBuf,
    relay: RelayBytes,
    open: Mutex<Option<LinkServer>>,
}

impl AiDoor {
    /// まだ開かない
    pub fn new(
        service: Arc<MinutesService>,
        pipe: String,
        parts: PathBuf,
        relay: RelayBytes,
    ) -> Self {
        Self {
            service,
            pipe,
            parts,
            relay,
            open: Mutex::new(None),
        }
    }

    /// アプリを開いた時。前にオンにしてあれば開く
    pub fn resume(&self) -> Result<(), AppError> {
        if !self.service.is_ai_link_on() {
            return Ok(());
        }
        let mut open = self.lock();
        if open.is_none() {
            *open = Some(self.open_pipe()?);
        }
        Ok(())
    }

    /// オンとオフを切り替える。
    ///
    /// 約束：オンは、パイプを開けてから設定に書く。開けなければオフのまま。
    /// オフは、戻った時にはパイプが無く、つながっていた相手も切れている。設定に書けなくても閉じる
    pub fn turn(&self, is_on: bool) -> Result<(), AppError> {
        let mut open = self.lock();
        if is_on {
            let opened = match open.take() {
                Some(server) => server,
                None => self.open_pipe()?,
            };
            self.service.set_ai_link(true)?;
            *open = Some(opened);
            return Ok(());
        }
        let saved = self.service.set_ai_link(false);
        *open = None;
        saved
    }

    /// アプリを閉じる時。設定は変えない
    pub fn close(&self) {
        *self.lock() = None;
    }

    /// 相手を足す：新しい合い札で、つなぐ部品を作る。同じ種類の前の合い札は使えなくなる
    pub fn connect(&self, kind: AiPeerKind) -> Result<Connection, AppError> {
        let made = self.write_parts(kind).map_err(|error| {
            trouble(format!(
                "つなぐ部品を作れませんでした。つないでいる AI アプリを閉じてから、もう一度試してください（{error}）"
            ))
        });
        let (connection, pass) = made?;
        self.service.connect_ai(kind, &pass)?;
        Ok(connection)
    }

    /// 相手を消す。合い札の入った部品も消す
    pub fn disconnect(&self, kind: AiPeerKind) -> Result<(), AppError> {
        self.service.disconnect_ai(kind)?;
        // 残っても、もう使えない合い札なので、消せなくても失敗にしない
        let _ = fs::remove_file(self.folder(kind).join(pass_holder(kind)));
        Ok(())
    }

    fn lock(&self) -> MutexGuard<'_, Option<LinkServer>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open_pipe(&self) -> Result<LinkServer, AppError> {
        let service = self.service.clone();
        let answer = move |request: LinkRequest| {
            let answer = service.answer_ai(&request.pass, &request.tool, &request.args);
            LinkReply {
                is_error: answer.is_err(),
                text: answer.unwrap_or_else(|why| why),
            }
        };
        LinkServer::open(&self.pipe, Arc::new(answer)).map_err(|error| match error {
            OpenError::Taken => trouble(
                "ほかのプログラムが同じ窓口を使っているので、「AI とつなぐ」を始められませんでした。PC を再起動してから、もう一度試してください".into(),
            ),
            OpenError::Failed(error) => {
                trouble(format!("「AI とつなぐ」を始められませんでした（{error}）"))
            }
        })
    }

    fn folder(&self, kind: AiPeerKind) -> PathBuf {
        self.parts.join(match kind {
            AiPeerKind::Desktop => "desktop",
            AiPeerKind::Command => "command",
            AiPeerKind::Other => "other",
        })
    }

    fn write_parts(&self, kind: AiPeerKind) -> io::Result<(Connection, String)> {
        let relay = (self.relay)()?;
        let pass = new_pass()?;
        let folder = self.folder(kind);
        fs::create_dir_all(&folder)?;
        let holder = folder.join(pass_holder(kind));
        if kind == AiPeerKind::Desktop {
            fs::write(&holder, pack(&relay, &pass)?)?;
            let connection = Connection {
                file: holder,
                paste: None,
            };
            return Ok((connection, pass));
        }
        let file = folder.join(RELAY);
        put_relay(&file, &relay)?;
        fs::write(&holder, &pass)?;
        let place = file.display().to_string();
        let paste = match kind {
            AiPeerKind::Command => {
                format!("claude mcp add --scope user gijilog -- \"{place}\"")
            }
            _ => place,
        };
        let connection = Connection {
            file,
            paste: Some(paste),
        };
        Ok((connection, pass))
    }
}

fn trouble(message: String) -> AppError {
    AppError {
        code: ErrorCode::Internal,
        message,
        retryable: true,
    }
}

/// 合い札の入っているファイル
fn pass_holder(kind: AiPeerKind) -> &'static str {
    match kind {
        AiPeerKind::Desktop => PACK,
        _ => PASS,
    }
}

/// 中継ぎを置く。AI の側が前の物を動かしている間は上書きできないので、名前を変えてよける
fn put_relay(file: &Path, relay: &[u8]) -> io::Result<()> {
    if fs::read(file).is_ok_and(|old| old == relay) {
        return Ok(());
    }
    if file.exists() {
        let old = file.with_extension("old");
        let _ = fs::remove_file(&old);
        fs::rename(file, &old)?;
    }
    fs::write(file, relay)
}

/// デスクトップの AI アプリに入れる `.mcpb`（中身は zip）
fn pack(relay: &[u8], pass: &str) -> io::Result<Vec<u8>> {
    let tools: Vec<Value> =
        serde_json::from_str(include_str!("../../../crates/minutes-mcp/src/tools.json"))?;
    let tools: Vec<Value> = tools
        .iter()
        .map(|tool| json!({ "name": tool["name"], "description": tool["description"] }))
        .collect();
    let manifest = json!({
        "manifest_version": "0.3",
        "name": "gijilog",
        "display_name": "ぎじログ",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "この PC のぎじログの議事録を探し、読み、要約を保存する。ぎじログを開いている間だけ使える",
        "author": { "name": "TANO" },
        "server": {
            "type": "binary",
            "entry_point": format!("server/{RELAY}"),
            "mcp_config": {
                "command": format!("${{__dirname}}/server/{RELAY}"),
                "args": [],
                "env": {},
            },
        },
        "compatibility": { "platforms": ["win32"] },
        "tools": tools,
    });
    Ok(stored_zip(&[
        ("manifest.json", manifest.to_string().as_bytes()),
        (&format!("server/{RELAY}"), relay),
        (&format!("server/{PASS}"), pass.as_bytes()),
    ]))
}

/// 縮めない zip を作る。約束：名前は英数字だけ、合わせて 4GB 未満
fn stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut out, mut list) = (Vec::new(), Vec::new());
    for (name, bytes) in files {
        let at = out.len() as u32;
        // 版 2.0、印なし、縮めない、日付は 1980-01-01
        let mut about = Vec::new();
        for part in [20u16, 0, 0, 0, 0x21] {
            about.extend(part.to_le_bytes());
        }
        for part in [crc32(bytes), bytes.len() as u32, bytes.len() as u32] {
            about.extend(part.to_le_bytes());
        }
        about.extend((name.len() as u16).to_le_bytes());
        about.extend([0; 2]);

        out.extend(b"PK\x03\x04");
        out.extend(&about);
        out.extend(name.as_bytes());
        out.extend(*bytes);

        list.extend(b"PK\x01\x02");
        list.extend(20u16.to_le_bytes());
        list.extend(&about);
        list.extend([0; 10]);
        list.extend(at.to_le_bytes());
        list.extend(name.as_bytes());
    }
    let (at, count) = (out.len() as u32, files.len() as u16);
    out.extend(&list);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend((list.len() as u32).to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0; 2]);
    out
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg())
        })
    })
}
