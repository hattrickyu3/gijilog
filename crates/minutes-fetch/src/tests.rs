//! T-02：宛先が埋め込みの一覧だけで、送る本文が無い。
//!
//! 手元（127.0.0.1）の小さなサーバーに実際に取りに行かせ、届いた要求を1バイトずつ確かめる。
//! 外のネットワークには出ない。

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::thread::JoinHandle;

use minutes_core::engine::catalog::{KNOWN_MODELS, SPEAKER_MODEL, TEXT_MODEL};

use super::*;

/// 「aaaa」の SHA-256
const AAAA: &str = "61be55a8e2f6b4e172338bddf184d6dbee29c98853e0a0485ecee7f27b9af0b4";
const LOCAL: Reach = Reach {
    https_only: false,
    is_allowed_host: |host| host == "127.0.0.1",
};

/// 用意した返事を順に返し、届いた要求（見出しと本文）を集めるサーバー
fn serve(replies: Vec<String>) -> (String, JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let place = base.clone();
    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for reply in replies {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                assert!(reader.read_line(&mut request).unwrap() > 0);
            }
            stream
                .write_all(reply.replace("{base}", &place).as_bytes())
                .unwrap();
            stream.shutdown(std::net::Shutdown::Write).unwrap();
            // 見出しの後に何か送ってきたら、それも集める
            reader.read_to_string(&mut request).ok();
            requests.push(request);
        }
        requests
    });
    (base, server)
}

fn ok(body: &str) -> String {
    let length = body.len();
    format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}")
}

fn redirect(to: &str) -> String {
    format!(
        "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
}

struct Outcome {
    result: Result<(), FetchError>,
    dest: PathBuf,
    progress: Vec<u64>,
    requests: Vec<String>,
}

fn fetch_from(name: &str, replies: Vec<String>, cancel: bool) -> Outcome {
    let (base, server) = serve(replies);
    let source = Source {
        url: Box::leak(format!("{base}/model").into_boxed_str()),
        bytes: 4,
        sha256: AAAA,
    };
    let dest = std::env::temp_dir().join(format!("minutes-fetch-{}-{name}", std::process::id()));
    let mut progress = Vec::new();
    let cancel = AtomicBool::new(cancel);
    let result = fetch(&source, &LOCAL, &dest, &mut |n| progress.push(n), &cancel);
    let requests = if cancel.into_inner() {
        Vec::new() // 要求が届かないので、サーバーは待ったままになる
    } else {
        server.join().unwrap()
    };
    Outcome {
        result,
        dest,
        progress,
        requests,
    }
}

#[test]
fn t02_every_destination_is_in_the_embedded_list() {
    let known: Vec<_> = KNOWN_MODELS
        .iter()
        .map(|model| model.file())
        .chain([SPEAKER_MODEL])
        .chain(TEXT_MODEL)
        .collect();
    assert_eq!(KnownAsset::ALL.len(), known.len());
    for (asset, model) in KnownAsset::ALL.into_iter().zip(known) {
        let source = asset.source();
        assert_eq!((source.bytes, source.sha256), (model.bytes, model.sha256));
        let uri: Uri = source.url.parse().unwrap();
        assert!(DISTRIBUTOR.allows(&uri));
        assert_eq!(uri.query(), None);
        // 文を読むモデルは、配布元では短い名前（`model.safetensors`）なので、終わりだけを比べる
        let name = uri.path().rsplit('/').next().unwrap();
        let is_same = name == model.file_name || TEXT_MODEL.contains(&model);
        let extension = name.rsplit('.').next().unwrap();
        assert!(is_same && model.file_name.ends_with(extension));
        // 版の番号（40桁）が入っている。`main` のように動く名前ではない
        let version = uri.path().split('/').nth(4).unwrap();
        assert!(version.len() == 40 && version.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}

#[test]
fn t02_only_the_distributor_over_https_is_reachable() {
    let allowed = |url: &str| DISTRIBUTOR.allows(&url.parse().unwrap());
    assert!(allowed("https://huggingface.co/a"));
    assert!(allowed("https://cas-bridge.xethub.hf.co/a?b=c"));
    for refused in [
        "http://huggingface.co/a",
        "https://huggingface.co.example.com/a",
        "https://example.com/huggingface.co",
        "https://hf.co.example.com/a",
        "https://evilhf.co/a",
        "https://huggingface.co@example.com/a",
        "https://127.0.0.1/a",
    ] {
        assert!(!allowed(refused), "{refused}");
    }
}

#[test]
fn t02_requests_carry_no_body_and_nothing_personal() {
    let replies = vec![redirect("/moved"), redirect("{base}/far?key=1"), ok("aaaa")];
    let outcome = fetch_from("request", replies, false);
    outcome.result.unwrap();
    assert_eq!(fs::read(&outcome.dest).unwrap(), b"aaaa");
    assert_eq!(outcome.progress.last(), Some(&4));
    fs::remove_file(&outcome.dest).unwrap();

    let paths = ["/model", "/moved", "/far?key=1"];
    assert_eq!(outcome.requests.len(), paths.len());
    for (request, path) in outcome.requests.iter().zip(paths) {
        let (head, body) = request.split_once("\r\n\r\n").unwrap();
        assert_eq!(body, "", "本文を送っている");
        let mut lines = head.lines();
        assert_eq!(lines.next(), Some(format!("GET {path} HTTP/1.1").as_str()));
        let mut names = Vec::new();
        for line in lines {
            let (name, value) = line.split_once(':').unwrap();
            names.push(name.to_lowercase());
            match name.to_lowercase().as_str() {
                "host" => assert!(value.trim().starts_with("127.0.0.1:")),
                "user-agent" => assert_eq!(value.trim(), USER_AGENT),
                "accept" => assert_eq!(value.trim(), "*/*"),
                other => panic!("余計な見出しを送っている：{other}"),
            }
        }
        names.sort();
        assert_eq!(names, ["accept", "host", "user-agent"]);
    }
}

#[test]
fn anything_but_the_exact_contents_is_thrown_away() {
    /// 失敗の見分け：中身が違うか、つながらないか
    #[derive(Debug, PartialEq)]
    enum Why {
        Wrong,
        Network,
    }
    use Why::{Network, Wrong};
    let cut = "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\naa".to_owned();
    let missing = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let cases = [
        ("same-size", vec![ok("aaab")], Wrong),
        ("short", vec![ok("aa")], Wrong),
        ("long", vec![ok("aaaaa")], Wrong),
        ("cut", vec![cut], Network),
        ("404", vec![missing.into()], Network),
        ("outside", vec![redirect("https://example.com/x")], Network),
        ("loop", vec![redirect("/model"); MAX_REDIRECTS + 1], Network),
    ];
    for (name, replies, expected) in cases {
        let outcome = fetch_from(name, replies, false);
        let error = outcome.result.expect_err(name);
        let why = match error {
            FetchError::WrongContents => Wrong,
            FetchError::Network(_) => Network,
            other => panic!("{name}：{other:?}"),
        };
        assert_eq!(why, expected, "{name}");
        assert!(!outcome.dest.exists(), "{name}：受け取った分が残っている");
    }
}

#[test]
fn a_cancelled_fetch_sends_nothing_more() {
    let outcome = fetch_from("cancel", vec![ok("aaaa")], true);
    assert!(matches!(outcome.result, Err(FetchError::Cancelled)));
    assert!(!outcome.dest.exists() && outcome.progress.is_empty());

    // 受け取っている途中でも止まる
    let source = Source {
        url: "",
        bytes: 4,
        sha256: AAAA,
    };
    let cancel = AtomicBool::new(false);
    let mut body: &[u8] = b"aaaa";
    let dest = outcome.dest;
    let mut stop = |_: u64| cancel.store(true, Ordering::Relaxed);
    let result = save_checked(&mut body, &source, &dest, &mut stop, &cancel);
    assert!(matches!(result, Err(FetchError::Cancelled)));
    fs::remove_file(&dest).unwrap();
}
