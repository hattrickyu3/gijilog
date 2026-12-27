//! T-62：録音している間、つないだ AI が議事録を読み続ける役。
//!
//! 録音の議事録とは別に、録り終えた90分の議事録を何件も持つアプリを用意し、本物の中継ぎ・本物のパイプで
//! 4つの道具を順に呼び続ける。アプリと同じく、頼みごとのたびに録音中の議事録の写しも取る。

#[path = "../../tests/common/mod.rs"]
mod common;

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use common::recording::{quick_timings, FakeMics, Studio, PASS};
use common::{doc_with_lines, finished, session_id};
use minutes_core::actor::SessionHandle;
use minutes_core::ports::IdSource;
use minutes_link::{LinkReply, LinkRequest, LinkServer};
use serde_json::{json, Value};

use crate::support::{spread, AnyResult, UlidSource};

const PIPE: &str = "t62";
/// 90分の授業の行の数と、読ませる議事録の数
const LINES: usize = 640;
const MINUTES: usize = 10;
/// 呼ぶ間隔。人が頼む AI は、1回読むごとに考えるので、これより遅い
const EVERY: Duration = Duration::from_millis(500);

pub struct Readers {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<Result<Value, String>>,
}

impl Readers {
    /// `relay` は、開発ビルドの `gijilog-mcp.exe`（試験用の名前のパイプにつなげるもの）
    pub fn start(relay: &Path, recording: SessionHandle) -> AnyResult<Self> {
        let studio = Studio::empty("t62", FakeMics::with(&["A"]), quick_timings());
        studio.link_ai();
        fill(&studio)?;
        let pass_folder = studio.temp.path().join("relay");
        std::fs::create_dir(&pass_folder)?;
        let exe = pass_folder.join("gijilog-mcp.exe");
        std::fs::copy(relay, &exe)?;
        std::fs::write(pass_folder.join("pass.txt"), PASS)?;

        let Studio { service, temp, .. } = studio;
        let service = Arc::new(service);
        let answer = move |request: LinkRequest| {
            // 録音中の議事録も、出してよいかを見るために、毎回写しを取る
            let _ = recording.copy();
            let answer = service.answer_ai(&request.pass, &request.tool, &request.args);
            LinkReply {
                is_error: answer.is_err(),
                text: answer.unwrap_or_else(|why| why),
            }
        };
        let name = format!(r"\\.\pipe\gijilog-test-{PIPE}");
        let server = LinkServer::open(&name, Arc::new(answer))
            .map_err(|error| format!("パイプを開けない：{error:?}"))?;
        let stop = Arc::<AtomicBool>::default();
        let is_over = stop.clone();
        let thread = thread::Builder::new()
            .name("t62-reader".into())
            .spawn(move || {
                let result = read_on(&exe, &is_over).map_err(|error| error.to_string());
                server.close();
                drop(temp);
                result
            })?;
        Ok(Self { stop, thread })
    }

    pub fn finish(self) -> AnyResult<Value> {
        self.stop.store(true, Ordering::Relaxed);
        let result = self.thread.join().map_err(|_| "読み続ける役が落ちました")?;
        Ok(result?)
    }
}

/// 作り物の、90分の議事録を並べる
fn fill(studio: &Studio) -> AnyResult<()> {
    let line = "これは録音のじゃまをしないかを測るための作り物の文で、本物の授業や会議の言葉ではありません。長さだけを実際の行にそろえています。";
    let doc = finished(doc_with_lines(&[line; LINES]));
    studio.put_doc(&doc);
    let first = session_id().to_string();
    let text = String::from_utf8(studio.session_bytes(&first))?;
    for _ in 1..MINUTES {
        let id = UlidSource.next_id();
        let folder = studio.sessions_folder().join(&id);
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join("session.json"), text.replace(&first, &id))?;
    }
    Ok(())
}

/// 探す → 全部の部分を読む → 要約を読む → 保存する、を止まるまで繰り返す
fn read_on(relay: &Path, is_over: &AtomicBool) -> AnyResult<Value> {
    let mut child = Command::new(relay)
        .env("MINUTES_TEST_PIPE", PIPE)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().ok_or("標準入力が無い")?;
    let mut output = BufReader::new(child.stdout.take().ok_or("標準出力が無い")?);
    let mut count = 0;
    let mut exchange = |method: &str, params: Value| -> AnyResult<Value> {
        count += 1;
        let message = json!({ "jsonrpc": "2.0", "id": count, "method": method, "params": params });
        writeln!(input, "{message}")?;
        let mut line = String::new();
        output.read_line(&mut line)?;
        Ok(serde_json::from_str::<Value>(&line)?["result"].take())
    };
    let hello = json!({ "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": { "name": "T-62", "version": "1" } });
    exchange("initialize", hello)?;

    let (mut seconds, mut characters, mut refused) = (Vec::new(), 0, 0);
    let mut call = |tool: &str, args: Value| -> AnyResult<String> {
        thread::sleep(EVERY);
        let started = Instant::now();
        let result = exchange("tools/call", json!({ "name": tool, "arguments": args }))?;
        seconds.push(started.elapsed().as_secs_f64());
        let text = result["content"][0]["text"].as_str().unwrap_or_default();
        characters += text.chars().count();
        refused += u32::from(result["isError"] != json!(false) && !result["isError"].is_null());
        Ok(text.to_owned())
    };
    'reading: loop {
        let found: Value = serde_json::from_str(&call("find_minutes", json!({}))?)?;
        for minutes in found["minutes"].as_array().ok_or("一覧が読めない")? {
            let id = &minutes["id"];
            let mut part = 1;
            let version = loop {
                if is_over.load(Ordering::Relaxed) {
                    break 'reading;
                }
                let text = call("read_minutes", json!({ "id": id, "part": part }))?;
                part += 1;
                if !text.contains(&format!("（続きは part={part}）")) {
                    let version = text.split("版：").nth(1).unwrap_or_default();
                    break version.chars().take(16).collect::<String>();
                }
            };
            call("read_summaries", json!({ "ids": [id] }))?;
            let points = json!([{ "text": "作り物の要約", "lines": [1] }]);
            let whole = json!([{ "place": "whole", "points": points }]);
            let args = json!({ "id": id, "version": version, "summaries": whole });
            call("save_summary", args)?;
        }
    }
    drop(input);
    child.wait()?;
    Ok(json!({
        "calls": seconds.len(),
        "characters": characters,
        "refused": refused,
        "secondsPerCall": spread(&seconds),
        "longestCallSeconds": seconds.iter().copied().fold(0.0, f64::max),
    }))
}
