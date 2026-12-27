//! T-01：録音・認識・保存を受け持つ部品が、通信できない作りであること。
//!
//! 3つの面から確かめる。
//!   1. 依存の一覧に、通信用の部品が無い
//!   2. ソースに、Rust に最初から入っている通信の機能（`std::net`）が無い
//!   3. できた実行ファイルが、Windows の通信用の部品を読み込まない

use std::path::{Path, PathBuf};
use std::process::Command;

/// 見張る部品。画面つきのアプリ本体は土台の Tauri が通信用の部品を持つので、T-04（M4）で見る
const WATCHED: [&str; 8] = [
    "minutes-core",
    "minutes-capture",
    "haas-core",
    "minutes-speaker",
    "minutes-text-encoder",
    "minutes-contract",
    "minutes-link",
    "minutes-mcp",
];

/// HTTP・ソケット・TLS を扱う代表的な部品
const NETWORK_CRATES: [&str; 22] = [
    "reqwest",
    "ureq",
    "hyper",
    "hyper-util",
    "h2",
    "curl",
    "curl-sys",
    "isahc",
    "attohttpc",
    "minreq",
    "tokio",
    "mio",
    "socket2",
    "async-std",
    "smol",
    "quinn",
    "rustls",
    "native-tls",
    "openssl",
    "tungstenite",
    "websocket",
    "libp2p",
];

/// 通信に使う Windows の部品
#[cfg(windows)]
const NETWORK_DLLS: [&str; 9] = [
    "ws2_32.dll",
    "wsock32.dll",
    "mswsock.dll",
    "winhttp.dll",
    "wininet.dll",
    "urlmon.dll",
    "webio.dll",
    "httpapi.dll",
    "websocket.dll",
];

fn crates_folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_owned()
}

fn run_cargo(args: &[&str]) -> String {
    let output = Command::new(env!("CARGO"))
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn t01_no_network_dependency() {
    for watched in WATCHED {
        let tree = run_cargo(&[
            "tree",
            "--offline",
            "-p",
            watched,
            "-e",
            "normal,build",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ]);
        let names: Vec<&str> = tree.lines().filter_map(|l| l.split(' ').next()).collect();
        assert!(names.contains(&watched), "一覧を読めていない：{watched}");
        for banned in NETWORK_CRATES {
            if (watched, banned) == ("minutes-mcp", "tokio") {
                continue; // 下の試験で、通信の機能が付いていないことを確かめる
            }
            assert!(
                !names.contains(&banned),
                "{watched} に通信用の部品 {banned} が入っている"
            );
        }
    }
}

/// 中継ぎだけは `tokio` を使う（公式の MCP の部品の土台）。通信の機能（`net`）は付けない
#[test]
fn t58_the_relay_uses_tokio_without_its_network_part() {
    let tree = run_cargo(&[
        "tree",
        "--offline",
        "-p",
        "minutes-mcp",
        "-e",
        "normal,build",
        "--prefix",
        "none",
        "--format",
        "{p}|{f}",
    ]);
    let tokio = tree.lines().find(|line| line.starts_with("tokio "));
    let features = tokio.and_then(|line| line.split('|').nth(1));
    let features: Vec<&str> = features.expect("tokio を使っている").split(',').collect();
    assert!(features.contains(&"io-std"), "{features:?}");
    for banned in ["net", "full", "process"] {
        assert!(!features.contains(&banned), "{features:?}");
    }
}

#[test]
fn t01_no_standard_library_sockets_in_the_source() {
    fn rust_files(folder: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rust_files(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") {
                found.push(path);
            }
        }
    }
    for watched in WATCHED {
        let mut files = Vec::new();
        rust_files(&crates_folder().join(watched).join("src"), &mut files);
        assert!(!files.is_empty(), "ソースを読めていない：{watched}");
        for file in files {
            let source = std::fs::read_to_string(&file).unwrap();
            for word in ["std::net", "TcpStream", "TcpListener", "UdpSocket"] {
                assert!(
                    !source.contains(word),
                    "{} に {word} がある",
                    file.display()
                );
            }
        }
    }
}

/// 通信できる部品は、モデルを取得する1つだけ。音声・声の特徴・議事録の中身を扱う部品に触れない作りにする
/// （設計書 Phase 2 の 3.1節の3）
#[test]
fn the_only_part_that_can_send_does_not_know_voices_or_records() {
    let tree = run_cargo(&[
        "tree",
        "--offline",
        "-p",
        "minutes-fetch",
        "-e",
        "normal,build",
        "--prefix",
        "none",
        "--format",
        "{p}",
    ]);
    assert!(tree.contains("ureq "), "一覧を読めていない");
    for private in WATCHED {
        let has = tree.lines().any(|l| l.split(' ').next() == Some(private));
        assert!(!has, "minutes-fetch が {private} を使っている");
    }
}

/// 配布と同じ作り方（最適化あり）の実行ファイルで見る。
/// 最適化なしだと、使っていない標準の通信機能まで入り、見分けられない
#[cfg(windows)]
#[test]
fn t01_built_programs_do_not_load_network_libraries() {
    for (package, kind, program) in [
        ("minutes-core", "--example", "wav_session"),
        ("minutes-capture", "--example", "sound_check"),
        ("minutes-mcp", "--bin", "gijilog-mcp"),
    ] {
        let log = run_cargo(&[
            "build",
            "--offline",
            "--release",
            "--quiet",
            "-p",
            package,
            kind,
            program,
            "--message-format=json",
        ]);
        let path = log
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|message| message["target"]["name"] == program)
            .find_map(|message| message["executable"].as_str().map(PathBuf::from))
            .expect("できた実行ファイルが分からない");
        let loaded = loaded_libraries(&std::fs::read(&path).unwrap());
        assert!(
            loaded.contains(&"kernel32.dll".to_owned()),
            "読み込む部品の一覧を読めていない：{loaded:?}"
        );
        for banned in NETWORK_DLLS {
            assert!(
                !loaded.contains(&banned.to_owned()),
                "{program} が通信用の {banned} を読み込む：{loaded:?}"
            );
        }
    }
}

/// 実行ファイル（64ビットの PE 形式）が起動時に読み込む DLL の名前。小文字にそろえて返す
#[cfg(windows)]
fn loaded_libraries(program: &[u8]) -> Vec<String> {
    let u16_at = |at: usize| u16::from_le_bytes(program[at..at + 2].try_into().unwrap());
    let u32_at = |at: usize| u32::from_le_bytes(program[at..at + 4].try_into().unwrap()) as usize;
    let header = u32_at(0x3c);
    let options = header + 24;
    assert_eq!(u16_at(options), 0x20b, "64ビットの実行ファイルではない");
    let sections = options + usize::from(u16_at(header + 20));
    // メモリ上の番地 → ファイルの中の位置
    let position = |address: usize| {
        (0..usize::from(u16_at(header + 6)))
            .map(|n| sections + 40 * n)
            .find_map(|s| {
                let (start, len, at) = (u32_at(s + 12), u32_at(s + 16), u32_at(s + 20));
                (start..start + len)
                    .contains(&address)
                    .then(|| address - start + at)
            })
            .expect("番地が範囲の外")
    };
    let mut names = Vec::new();
    let mut entry = position(u32_at(options + 120));
    while u32_at(entry + 12) != 0 {
        let name = &program[position(u32_at(entry + 12))..];
        let end = name.iter().position(|b| *b == 0).unwrap();
        names.push(String::from_utf8_lossy(&name[..end]).to_lowercase());
        entry += 20;
    }
    names
}
