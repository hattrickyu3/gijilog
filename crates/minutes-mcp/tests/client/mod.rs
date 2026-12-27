//! 本物の中継ぎの exe を起動する、AI の側の代わり。議事録が1件あるアプリの代わりも、ここで作る。
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use minutes_core::service::MinutesService;
use minutes_link::{LinkReply, LinkRequest, LinkServer};
use serde_json::{json, Value};

use crate::common::recording::{quick_timings, FakeMics, Studio};
use crate::common::{doc_with_lines, finished, session_id, TempFolder};

pub const NEW: &str = "2026-07-28";
pub const OLD: &str = "2025-11-25";

/// AI の側の代わり。中継ぎを起動し、標準入出力で話す
pub struct Client {
    pub relay: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    version: &'static str,
    count: u64,
    /// 自分で中継ぎを写した時の、そのフォルダ
    pub folder: Option<TempFolder>,
}

impl Client {
    /// `pipe` は、つなぐ先の試験用の名前。中継ぎは、隣に合い札を置いたフォルダに写して起動する
    pub fn start(pipe: &str, pass: Option<&str>, version: &'static str) -> Self {
        let folder = TempFolder::new("relay");
        let exe = folder.path().join("gijilog-mcp.exe");
        std::fs::copy(env!("CARGO_BIN_EXE_gijilog-mcp"), &exe).unwrap();
        if let Some(pass) = pass {
            std::fs::write(folder.path().join("pass.txt"), pass).unwrap();
        }
        let mut client = Self::start_at(&exe, pipe, version);
        client.folder = Some(folder);
        client
    }

    /// 置いてある中継ぎを、そのまま起動する
    pub fn start_at(exe: &Path, pipe: &str, version: &'static str) -> Self {
        let mut relay = Command::new(exe)
            .env("MINUTES_TEST_PIPE", pipe)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut client = Self {
            input: relay.stdin.take(),
            output: BufReader::new(relay.stdout.take().unwrap()),
            relay,
            version,
            count: 0,
            folder: None,
        };
        if version == OLD {
            let hello = json!({ "protocolVersion": OLD, "capabilities": {}, "clientInfo": { "name": "試験", "version": "1" } });
            let answer = client.ask("initialize", hello);
            assert_eq!(answer["protocolVersion"], OLD);
            assert_eq!(answer["serverInfo"]["name"], "gijilog");
            client.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        }
        client
    }

    pub fn send(&mut self, message: Value) {
        writeln!(self.input.as_mut().unwrap(), "{message}").unwrap();
    }

    /// 返事の全体。標準出力は、どの行も正しい JSON でなければならない
    pub fn exchange(&mut self, method: &str, mut params: Value) -> Value {
        self.count += 1;
        if self.version == NEW {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion": NEW,
                "io.modelcontextprotocol/clientInfo": { "name": "試験", "version": "1" },
                "io.modelcontextprotocol/clientCapabilities": {},
            });
        }
        let id = self.count;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let answer: Value = serde_json::from_str(&line).expect("正しい JSON の1行");
        assert_eq!(
            (&answer["jsonrpc"], &answer["id"]),
            (&json!("2.0"), &json!(id))
        );
        answer
    }

    pub fn ask(&mut self, method: &str, params: Value) -> Value {
        let answer = self.exchange(method, params);
        assert!(answer["error"].is_null(), "{answer}");
        answer["result"].clone()
    }

    /// 道具を使う。返すのは、失敗かどうかと、返事の文
    pub fn call(&mut self, tool: &str, args: Value) -> (bool, String) {
        let result = self.ask("tools/call", json!({ "name": tool, "arguments": args }));
        assert_eq!(result["content"].as_array().unwrap().len(), 1);
        assert!(
            result["structuredContent"].is_null(),
            "同じ中身を2回渡さない"
        );
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        (result["isError"] == json!(true), text)
    }

    /// 標準入力を閉じ、終わるまでの時間と、残りの標準出力を返す
    pub fn leave(&mut self) -> (Duration, String) {
        let started = Instant::now();
        drop(self.input.take());
        let mut rest = String::new();
        while self.output.read_line(&mut rest).unwrap() > 0 {}
        assert!(self.relay.wait().unwrap().success());
        (started.elapsed(), rest)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.relay.kill();
        let _ = self.relay.wait();
    }
}

/// アプリの側。パイプの先に、本物の受け口を置く
pub fn open(pipe: &str, service: &Arc<MinutesService>) -> LinkServer {
    let service = service.clone();
    let answer = move |request: LinkRequest| match service.answer_ai(
        &request.pass,
        &request.tool,
        &request.args,
    ) {
        Ok(text) => LinkReply {
            is_error: false,
            text,
        },
        Err(text) => LinkReply {
            is_error: true,
            text,
        },
    };
    LinkServer::open(&format!(r"\\.\pipe\gijilog-test-{pipe}"), Arc::new(answer)).unwrap()
}

/// 議事録が1件あるアプリ
pub fn app(name: &str) -> (Arc<MinutesService>, TempFolder, String) {
    let studio = Studio::ready(name, FakeMics::with(&["A"]), quick_timings());
    studio.link_ai();
    let doc = finished(doc_with_lines(&[
        "宿題は三十二ページです。",
        "締め切りは火曜日です。",
    ]));
    studio.put_doc(&doc);
    let Studio { service, temp, .. } = studio;
    (Arc::new(service), temp, session_id().to_string())
}

pub fn pipe(name: &str) -> String {
    format!("{}-{name}", std::process::id())
}
