//! ぎじログの中継ぎ（`gijilog-mcp.exe`）。Claude などの AI が起動し、標準入出力で MCP を話す。
//!
//! 約束：
//!   - 判断しない。道具の定義を見せ、呼ばれたら、開いているぎじログへ取り次ぐだけ
//!   - 通信しない。使うのは標準入出力と、この PC の中のパイプだけ（T-58）
//!   - 標準出力には、MCP のやり取りのほかは何も書かない
//!   - ぎじログを起動しない。閉じていても道具の一覧は返し、呼ばれた時に「開いてほしい」と返す
//!   - 標準入力が閉じたら、2秒以内に終わる

use std::io;
use std::pin::Pin;
use std::sync::LazyLock;
use std::task::{Context, Poll};
use std::time::Duration;

use minutes_link::{ask, pipe_name, AskError, LinkRequest, LINK_VERSION};
use rmcp::model::{
    CacheScope, CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
    Implementation, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
    Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt};
use serde_json::Value;
use tokio::io::{AsyncRead, ReadBuf, Stdin};

/// 道具の定義と、全体の説明。設計書 MCP の 3.2節の文をそのまま使う（T-52）
static TOOLS: LazyLock<Vec<Tool>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("tools.json")).expect("道具の定義は正しい JSON")
});
const INSTRUCTIONS: &str = include_str!("instructions.txt");

/// 道具の一覧を、AI の側が控えておいてよい長さ（1時間）
const LIST_TTL_MS: u64 = 3_600_000;
/// 標準入力が閉じてから、今の返事を待つ長さ
const LEAVE_AFTER: Duration = Duration::from_secs(1);

/// アプリの側の `NOT_CONNECTED` と同じ文（試験で確かめる）
const NOT_CONNECTED: &str = "ぎじログにつながりません。ぎじログを開き、設定の「AI とつなぐ」がオンかを確かめるよう、利用者に伝えてください";
const TOO_LARGE: &str =
    "一度に送る量が多すぎるので、送っていません。要約を短くするか、何回かに分けてください";
const CUT_OFF: &str = "ぎじログとのつなぎが途中で切れました。少し待って、もう一度試してください";

struct Relay;

impl ServerHandler for Relay {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("gijilog", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS.trim())
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let mut listed = ListToolsResult::with_all_items(TOOLS.clone());
        listed.ttl_ms = Some(LIST_TTL_MS);
        listed.cache_scope = Some(CacheScope::Private);
        Ok(listed)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if TOOLS.iter().all(|tool| tool.name != request.name) {
            let why = "この名前の道具はありません";
            return Err(ErrorData::invalid_params(why, None));
        }
        let args = Value::Object(request.arguments.unwrap_or_default());
        let tool = request.name.into_owned();
        // パイプは待つことがあるので、MCP のやり取りとは別の所で動かす
        let result = tokio::task::spawn_blocking(move || relay(tool, args)).await;
        result
            .map(Into::into)
            .map_err(|_| ErrorData::internal_error("中継ぎの中で失敗しました", None))
    }
}

/// 頼みごと1つを、開いているぎじログへ渡し、返事をそのまま返す
fn relay(tool: String, args: Value) -> CallToolResult {
    let request = LinkRequest {
        link_version: LINK_VERSION,
        pass: pass(),
        tool,
        args,
    };
    let reply = pipe_name()
        .map_err(AskError::Failed)
        .and_then(|name| ask(&name, &request));
    let (is_error, text) = match reply {
        Ok(reply) => (reply.is_error, reply.text),
        Err(AskError::NotOpen) => (true, NOT_CONNECTED.to_owned()),
        Err(AskError::TooLarge) => (true, TOO_LARGE.to_owned()),
        Err(AskError::Failed(_)) => (true, CUT_OFF.to_owned()),
    };
    let content = vec![ContentBlock::text(text)];
    if is_error {
        CallToolResult::error(content)
    } else {
        CallToolResult::success(content)
    }
}

/// 隣の `pass.txt` の合い札。無ければ空にし、断るのはアプリに任せる。
/// つなぎ直した後も動くように、呼ばれるたびに読む
fn pass() -> String {
    let path = std::env::current_exe().map(|exe| exe.with_file_name("pass.txt"));
    let pass = path.and_then(std::fs::read_to_string).unwrap_or_default();
    pass.trim().to_owned()
}

/// 標準入力。閉じたら、少しだけ待って、このプログラムを終える。
/// 部品に任せると、終わらない返事を5秒待つことがある
struct UntilClosed(Stdin);

impl AsyncRead for UntilClosed {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        into: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = into.remaining();
        let read = Pin::new(&mut self.0).poll_read(context, into);
        let is_closed = match &read {
            Poll::Ready(Ok(())) => before > 0 && into.remaining() == before,
            Poll::Ready(Err(_)) => true,
            Poll::Pending => false,
        };
        if is_closed {
            std::thread::spawn(|| {
                std::thread::sleep(LEAVE_AFTER);
                std::process::exit(0);
            });
        }
        read
    }
}

fn main() -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    runtime.block_on(async {
        let ends = (UntilClosed(tokio::io::stdin()), tokio::io::stdout());
        if let Ok(serving) = Relay.serve(ends).await {
            let _ = serving.waiting().await;
        }
    });
    // 標準入力を読んでいる裏の仕事が残っていても、待たずに終える
    std::process::exit(0)
}
