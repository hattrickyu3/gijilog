//! T-52・T-58・T-59・T-63・T-64：本物の中継ぎの exe を起動し、パイプの先のアプリの受け口までつないで確かめる。
#![cfg(windows)]

mod client;
#[path = "../../minutes-core/tests/common/mod.rs"]
mod common;

use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use client::{app, open, pipe, Client, NEW, OLD};
use common::recording::PASS;
use minutes_core::service::NOT_CONNECTED;
use minutes_core::store::settings::AiPeerKind;
use minutes_link::{LinkReply, LinkRequest, LinkServer};
use serde_json::{json, Value};

const NAMES: [&str; 4] = [
    "find_minutes",
    "read_minutes",
    "read_summaries",
    "save_summary",
];

// ---- T-52 ----

#[test]
fn the_definitions_are_small_and_exactly_as_designed() {
    let mut client = Client::start(&pipe("t52"), None, NEW);
    let listed = client.ask("tools/list", json!({}));
    assert_eq!(
        (&listed["ttlMs"], &listed["cacheScope"]),
        (&json!(3_600_000), &json!("private"))
    );
    let tools = listed["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, NAMES);
    let copy: Value = serde_json::from_str(include_str!("t52_tools.json")).unwrap();
    assert_eq!(listed["tools"], copy, "定義が、設計書の写しと違う");
    let chars = |tool: &Value| tool.to_string().chars().count();
    let total: usize = tools.iter().map(chars).sum();
    println!("定義の合計：{total}文字");
    assert!(total <= 2_600, "{total}");
    for tool in tools {
        let about = tool["description"].as_str().unwrap().chars().count();
        println!("{}：説明{about}文字、全体{}文字", tool["name"], chars(tool));
        assert!((1..=200).contains(&about));
        let marks = &tool["annotations"];
        let writes = tool["name"] == "save_summary";
        assert_eq!(
            (&marks["readOnlyHint"], &marks["openWorldHint"]),
            (&json!(!writes), &json!(false))
        );
        assert!(tool["outputSchema"].is_null());
    }
    assert_eq!(tools[3]["annotations"]["destructiveHint"], true);
    assert_eq!(tools[3]["annotations"]["idempotentHint"], true);
    let about = client.ask("server/discover", json!({}));
    let about = about["instructions"].as_str().unwrap();
    assert_eq!(about, include_str!("t52_instructions.txt").trim());
    assert!(about.chars().count() <= 300);
}

// ---- T-58 ----

/// オンの間、アプリの側にも中継ぎにも、待ち受けの口が無い
#[test]
fn nobody_listens_on_a_port() {
    let (service, _temp, _) = app("t58");
    let name = pipe("t58");
    let _server = open(&name, &service);
    let mut client = Client::start(&name, Some(PASS), NEW);
    assert!(!client.call("find_minutes", json!({})).0);
    // 比べるために、この PC で待ち受けている口がほかに1つはあることも確かめる
    let script = "Get-NetTCPConnection -State Listen | ForEach-Object OwningProcess";
    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let owners: Vec<u32> = text
        .split_whitespace()
        .filter_map(|p| p.parse().ok())
        .collect();
    assert!(!owners.is_empty(), "一覧を読めていない");
    for id in [std::process::id(), client.relay.id()] {
        assert!(!owners.contains(&id), "{id} が待ち受けている");
    }
}

// ---- T-59 ----

#[test]
fn both_generations_can_use_all_four_tools() {
    for version in [OLD, NEW] {
        let (service, _temp, id) = app("t59");
        let name = pipe(&format!("t59-{version}"));
        let _server = open(&name, &service);
        let mut client = Client::start(&name, Some(PASS), version);
        if version == NEW {
            let about = client.ask("server/discover", json!({}));
            let versions = about["supportedVersions"].as_array().unwrap();
            assert!(
                versions.contains(&json!(NEW)) && versions.contains(&json!(OLD)),
                "{versions:?}"
            );
        } else {
            client.ask("ping", json!({}));
        }
        let listed = client.ask("tools/list", json!({}));
        assert_eq!(listed["tools"].as_array().unwrap().len(), 4);
        let (is_error, found) = client.call("find_minutes", json!({ "query": "宿題" }));
        assert!(!is_error && found.contains(&id), "{found}");
        let (is_error, text) = client.call("read_minutes", json!({ "id": id }));
        assert!(
            !is_error && text.contains("[1] 宿題は三十二ページです。\n[2] "),
            "{text}"
        );
        let version = text.split("版：").nth(1).unwrap()[..16].to_owned();
        let points = json!([{ "text": "宿題がある", "lines": [1] }]);
        let summaries = json!([{ "place": "whole", "points": points }]);
        let args = json!({ "id": id, "version": version, "summaries": summaries });
        let (is_error, saved) = client.call("save_summary", args);
        assert_eq!(
            (is_error, saved.as_str()),
            (false, r#"{"saved":["whole"]}"#)
        );
        let (is_error, read) = client.call("read_summaries", json!({ "ids": [id] }));
        assert!(!is_error && read.contains("宿題がある"));
        // 知らない道具と、知らない命令
        let unknown = client.exchange(
            "tools/call",
            json!({ "name": "delete_minutes", "arguments": {} }),
        );
        assert_eq!(unknown["error"]["code"], -32602);
        assert_eq!(
            client.exchange("sampling/x", json!({}))["error"]["code"],
            -32601
        );
        let (took, rest) = client.leave();
        assert!(took < Duration::from_secs(2), "{took:?}");
        assert_eq!(rest, "");
    }
}

/// 題名付きの要約を中継ぎから保存すると、名前の無い議事録にだけ、その題名が付く（T-68）
#[test]
fn a_title_sent_through_the_relay_reaches_the_record() {
    let (service, _temp, id) = app("t68");
    let name = pipe("t68");
    let _server = open(&name, &service);
    let mut client = Client::start(&name, Some(PASS), NEW);
    let (_, text) = client.call("read_minutes", json!({ "id": id }));
    let version = text.split("版：").nth(1).unwrap()[..16].to_owned();
    let mut save = |title: &str| {
        let points = json!([{ "text": "宿題がある", "lines": [1] }]);
        let summaries = json!([{ "place": "whole", "title": title, "points": points }]);
        let args = json!({ "id": id, "version": version, "summaries": summaries });
        let (is_error, reply) = client.call("save_summary", args);
        assert!(!is_error, "{reply}");
        serde_json::from_str::<Value>(&reply).unwrap()["title_used"] == json!(true)
    };
    let title = || service.session_view(&id).unwrap().summary.title;
    let named = title();
    assert!(!save("宿題の確認"), "人が付けた題名は変えない");
    assert_eq!(title(), named);
    service.rename_session(&id, "", None).unwrap();
    assert!(save("宿題の確認"));
    assert_eq!(title(), "宿題の確認");
}

/// 返事を待っている途中で標準入力が閉じても、2秒以内に終わる
#[test]
fn it_leaves_soon_even_while_waiting_for_an_answer() {
    let name = pipe("t59-slow");
    let slow = |_: LinkRequest| {
        std::thread::sleep(Duration::from_secs(4));
        LinkReply {
            is_error: false,
            text: String::new(),
        }
    };
    let _server =
        LinkServer::open(&format!(r"\\.\pipe\gijilog-test-{name}"), Arc::new(slow)).unwrap();
    let mut client = Client::start(&name, Some(PASS), OLD);
    let call = json!({ "name": "find_minutes", "arguments": {} });
    client.send(json!({ "jsonrpc": "2.0", "id": 99, "method": "tools/call", "params": call }));
    std::thread::sleep(Duration::from_millis(300));
    let (took, rest) = client.leave();
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert!(
        rest.lines()
            .all(|l| serde_json::from_str::<Value>(l).is_ok()),
        "{rest}"
    );
}

// ---- T-63（合い札） ----

#[test]
fn without_the_right_pass_nothing_comes_back() {
    let (service, _temp, id) = app("t63");
    let name = pipe("t63");
    let _server = open(&name, &service);
    let args = |tool: &str| match tool {
        "find_minutes" => json!({}),
        "read_minutes" => json!({ "id": id }),
        "read_summaries" => json!({ "ids": [id] }),
        _ => json!({ "id": id, "version": "0", "summaries": [] }),
    };
    let refused = |client: &mut Client| {
        for tool in NAMES {
            let (is_error, text) = client.call(tool, args(tool));
            assert!(
                is_error && text.contains("もう一度つなぐ"),
                "{tool}：{text}"
            );
            assert!(!text.contains("宿題") && !text.contains("試験"));
        }
    };
    refused(&mut Client::start(&name, None, NEW));
    refused(&mut Client::start(&name, Some("違う合い札"), NEW));
    let mut client = Client::start(&name, Some(&format!("{PASS}\r\n")), NEW);
    assert!(!client.call("read_minutes", args("read_minutes")).0);
    service.disconnect_ai(AiPeerKind::Desktop).unwrap();
    refused(&mut client);
    // つなぎ直すと、中継ぎを起動し直さなくても、また使える
    service
        .connect_ai(AiPeerKind::Desktop, "新しい合い札")
        .unwrap();
    refused(&mut client);
    std::fs::write(
        client.folder.as_ref().unwrap().path().join("pass.txt"),
        "新しい合い札",
    )
    .unwrap();
    assert!(!client.call("read_minutes", args("read_minutes")).0);
}

// ---- T-64 ----

#[test]
fn a_closed_app_is_explained_and_an_opened_one_works_at_once() {
    let (service, _temp, id) = app("t64");
    let name = pipe("t64");
    let mut client = Client::start(&name, Some(PASS), NEW);
    assert_eq!(
        client.ask("tools/list", json!({}))["tools"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    let read = |client: &mut Client| client.call("read_minutes", json!({ "id": id }));
    assert_eq!(read(&mut client), (true, NOT_CONNECTED.to_owned()));
    for _ in 0..2 {
        let server = open(&name, &service);
        let (is_error, text) = read(&mut client);
        assert!(!is_error && text.contains("宿題"));
        server.close();
        assert_eq!(read(&mut client), (true, NOT_CONNECTED.to_owned()));
    }
    let large = json!({ "id": id, "version": "0", "summaries": "約".repeat(100_000) });
    let _server = open(&name, &service);
    let (is_error, text) = client.call("save_summary", large);
    assert!(is_error && text.contains("量が多すぎる"), "{text}");
}
