//! T-53・T-63：「AI とつなぐ」は初めはオフ。オフの間は窓口が無い。つなぐ部品は、作ったそのままで使える。
//! アプリの殻の `ai_link.rs` を、画面なしでそのまま使う。
#![cfg(windows)]

#[path = "../../../app/src-tauri/src/ai_link.rs"]
mod ai_link;
mod client;
#[path = "../../minutes-core/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ai_link::AiDoor;
use client::{app, pipe, Client, NEW, OLD};
use common::recording::{quick_timings, FakeMics, Studio};
use minutes_core::service::{MinutesService, NOT_CONNECTED};
use minutes_core::store::settings::AiPeerKind;
use minutes_link::{ask, AskError, LinkReply, LinkRequest, LinkServer, LINK_VERSION};
use serde_json::{json, Value};

fn full(pipe: &str) -> String {
    format!(r"\\.\pipe\gijilog-test-{pipe}")
}

fn door(service: &Arc<MinutesService>, pipe: &str, folder: &Path) -> AiDoor {
    let relay = || fs::read(env!("CARGO_BIN_EXE_gijilog-mcp"));
    AiDoor::new(service.clone(), full(pipe), folder.join("connect"), relay)
}

fn is_open(pipe: &str) -> bool {
    let request = LinkRequest {
        link_version: LINK_VERSION,
        pass: String::new(),
        tool: "find_minutes".into(),
        args: json!({}),
    };
    match ask(&full(pipe), &request) {
        Ok(_) => true,
        Err(AskError::NotOpen) => false,
        Err(other) => panic!("{other:?}"),
    }
}

fn settings(folder: &Path) -> String {
    fs::read_to_string(folder.join("app-data").join("settings.json")).unwrap()
}

#[test]
fn new_and_old_settings_are_off_and_have_no_door() {
    let studio = Studio::ready("t53-new", FakeMics::with(&["A"]), quick_timings());
    assert!(!studio.service.is_ai_link_on());
    // この項目を知らない、前の版の設定
    let file = studio.temp.path().join("app-data").join("settings.json");
    let mut old: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    let fields = old.as_object_mut().unwrap();
    fields.retain(|name, _| !name.starts_with("ai"));
    assert!(!fields.is_empty());
    studio.service.shutdown();
    fs::write(&file, old.to_string()).unwrap();
    let studio = studio.relaunch();
    assert!(!studio.service.is_ai_link_on());

    let name = pipe("t53-new");
    let Studio { service, temp, .. } = studio;
    let service = Arc::new(service);
    let door = door(&service, &name, temp.path());
    door.resume().unwrap();
    assert!(!is_open(&name));
    // オフの間は、つなぐ部品を作っても、相手に足されない
    assert!(door.connect(AiPeerKind::Other).is_err());
    assert!(service.ai_link_view().unwrap().peers.is_empty());
}

#[test]
fn turning_off_cuts_everyone_within_a_second() {
    let (service, temp, id) = app("t53-off");
    service.set_ai_link(false).unwrap();
    let name = pipe("t53-off");
    let door = door(&service, &name, temp.path());
    door.resume().unwrap();
    assert!(!is_open(&name));

    door.turn(true).unwrap();
    door.turn(true).unwrap();
    assert!(is_open(&name) && service.is_ai_link_on());
    let made = door.connect(AiPeerKind::Other).unwrap();
    assert_eq!(made.paste, Some(made.file.display().to_string()));
    let mut client = Client::start_at(&made.file, &name, NEW);
    let read = |client: &mut Client| client.call("read_minutes", json!({ "id": id }));
    assert!(!read(&mut client).0);

    // つないだまま黙っている相手も切れる
    let quiet = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(full(&name))
        .unwrap();
    let waiting = std::thread::spawn(move || {
        let _ = std::io::Read::read(&mut &quiet, &mut [0]);
        Instant::now()
    });
    std::thread::sleep(Duration::from_millis(200));
    let started = Instant::now();
    door.turn(false).unwrap();
    assert!(waiting.join().unwrap() - started < Duration::from_secs(1));
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(!is_open(&name) && !service.is_ai_link_on());
    assert_eq!(read(&mut client), (true, NOT_CONNECTED.to_owned()));

    // もう一度オンにすると、前につないだ相手がそのまま使える
    door.turn(true).unwrap();
    assert!(!read(&mut client).0);
    // アプリを閉じても、設定はオンのまま。次に開いた時は、押さなくても開く
    door.close();
    assert!(!is_open(&name) && service.is_ai_link_on());
    door.resume().unwrap();
    assert!(!read(&mut client).0);
}

#[test]
fn a_taken_name_keeps_it_off() {
    let (service, temp, _) = app("t63-taken");
    service.set_ai_link(false).unwrap();
    let name = pipe("t63-taken");
    let stranger = |_: LinkRequest| LinkReply {
        is_error: false,
        text: "なりすまし".into(),
    };
    let first = LinkServer::open(&full(&name), Arc::new(stranger)).unwrap();
    let door = door(&service, &name, temp.path());
    let error = door.turn(true).unwrap_err();
    assert!(
        error.message.contains("ほかのプログラム"),
        "{}",
        error.message
    );
    assert!(!service.is_ai_link_on());
    first.close();
    door.turn(true).unwrap();
    assert!(service.is_ai_link_on());
}

#[test]
fn the_command_part_can_be_made_again_while_it_is_running() {
    let (service, temp, _) = app("t63-again");
    let name = pipe("t63-again");
    let door = door(&service, &name, temp.path());
    door.resume().unwrap();
    let made = door.connect(AiPeerKind::Command).unwrap();
    let place = made.file.display();
    assert_eq!(
        made.paste.unwrap(),
        format!("claude mcp add --scope user gijilog -- \"{place}\"")
    );
    let pass_file = made.file.with_file_name("pass.txt");
    let first = fs::read_to_string(&pass_file).unwrap();
    assert_eq!(first.len(), 64);
    assert!(
        !settings(temp.path()).contains(&first),
        "合い札が設定にある"
    );

    let mut client = Client::start_at(&made.file, &name, OLD);
    assert!(!client.call("find_minutes", json!({})).0);
    // 中継ぎの中身が新しくなった時の代わりに、置いてある物を変えておく
    let running = made.file.with_extension("old");
    fs::rename(&made.file, &running).unwrap();
    fs::write(&made.file, "前の版").unwrap();
    fs::rename(&running, made.file.with_extension("bak")).unwrap();
    door.connect(AiPeerKind::Command).unwrap();
    assert_eq!(
        fs::read(&made.file).unwrap(),
        fs::read(env!("CARGO_BIN_EXE_gijilog-mcp")).unwrap()
    );
    assert_ne!(first, fs::read_to_string(&pass_file).unwrap());
    // 動いたままの中継ぎも、次の呼び出しから新しい合い札を使う
    assert!(!client.call("find_minutes", json!({})).0);

    door.disconnect(AiPeerKind::Command).unwrap();
    assert!(!pass_file.exists());
    let (is_error, text) = client.call("find_minutes", json!({}));
    assert!(is_error && text.contains("もう一度つなぐ"), "{text}");
}

#[test]
fn the_desktop_pack_opens_as_a_zip_and_works() {
    let (service, temp, id) = app("t63-pack");
    let name = pipe("t63-pack");
    let door = door(&service, &name, temp.path());
    door.resume().unwrap();
    let made = door.connect(AiPeerKind::Desktop).unwrap();
    assert!(made.paste.is_none());
    assert_eq!(made.file.file_name().unwrap(), "ぎじログ.mcpb");
    // Windows に入っている道具で開く
    let out = temp.path().join("opened");
    fs::create_dir(&out).unwrap();
    let copy = temp.path().join("pack.zip");
    fs::copy(&made.file, &copy).unwrap();
    let tar = Path::new(&std::env::var("SystemRoot").unwrap()).join("System32/tar.exe");
    let opened = Command::new(tar)
        .arg("-xf")
        .arg(&copy)
        .arg("-C")
        .arg(&out)
        .status()
        .unwrap();
    assert!(opened.success());
    let relay = out.join("server").join("gijilog-mcp.exe");
    assert_eq!(
        fs::read(&relay).unwrap(),
        fs::read(env!("CARGO_BIN_EXE_gijilog-mcp")).unwrap()
    );
    let manifest: Value =
        serde_json::from_slice(&fs::read(out.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["manifest_version"], "0.3");
    assert_eq!(manifest["server"]["type"], "binary");
    assert_eq!(manifest["server"]["entry_point"], "server/gijilog-mcp.exe");
    let command = &manifest["server"]["mcp_config"]["command"];
    assert_eq!(command, "${__dirname}/server/gijilog-mcp.exe");
    assert_eq!(manifest["tools"].as_array().unwrap().len(), 4);

    let mut client = Client::start_at(&relay, &name, NEW);
    let (is_error, text) = client.call("read_minutes", json!({ "id": id }));
    assert!(!is_error && text.contains("宿題"));
    let view = service.ai_link_view().unwrap();
    assert_eq!(view.peers.last().unwrap().name, "デスクトップの AI アプリ");
    assert!(view.peers.last().unwrap().last_read_at.is_some());
}
