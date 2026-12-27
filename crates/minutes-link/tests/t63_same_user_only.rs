//! T-63（パイプの側）：つなげるのは、この PC の、同じ利用者のプログラムだけ。閉じたら、すぐ切れる。
#![cfg(windows)]

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::io::AsRawHandle;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use minutes_link::{
    ask, new_pass, pipe_name, AskError, LinkReply, LinkRequest, LinkServer, OpenError,
    LINK_VERSION, MAX_CONNECTIONS, MAX_REQUEST_BYTES,
};
use serde_json::json;
use windows_sys::Win32::Foundation::{LocalFree, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::DACL_SECURITY_INFORMATION;
use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
use windows_sys::Win32::System::Pipes::CreateNamedPipeW;

fn name(of: &str) -> String {
    format!(r"\\.\pipe\gijilog-test-{}-{of}", std::process::id())
}

fn request(tool: &str) -> LinkRequest {
    LinkRequest {
        link_version: LINK_VERSION,
        pass: "合い札".into(),
        tool: tool.into(),
        args: json!({ "id": "x" }),
    }
}

/// 受け取った道具の名前と引数を、そのまま返す。`slow` なら2秒かかる
fn echo(request: LinkRequest) -> LinkReply {
    if request.tool == "slow" {
        std::thread::sleep(Duration::from_secs(2));
    }
    LinkReply {
        is_error: request.tool == "bad",
        text: format!("{}\n{}", request.tool, request.args),
    }
}

fn open(name: &str) -> LinkServer {
    LinkServer::open(name, Arc::new(echo)).unwrap()
}

/// パイプに付いている権限の記述
fn rules(pipe: &File) -> String {
    let (mut descriptor, mut text) = (null_mut(), null_mut());
    // 安全：`pipe` は開いている。受け取った物は、写してから返す
    unsafe {
        let handle = pipe.as_raw_handle() as HANDLE;
        let (what, none) = (DACL_SECURITY_INFORMATION, null_mut());
        let got = GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            what,
            none,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        );
        assert_eq!(got, 0);
        let ok = ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            what,
            &mut text,
            null_mut(),
        );
        assert_ne!(ok, 0);
        let len = (0..).take_while(|at| *text.add(*at) != 0).count();
        let rules = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        LocalFree(descriptor);
        rules
    }
}

fn connect(name: &str) -> std::io::Result<File> {
    OpenOptions::new().read(true).write(true).open(name)
}

#[test]
fn only_this_user_is_on_the_list() {
    let name = name("rules");
    let _server = open(&name);
    let rules = rules(&connect(&name).unwrap());
    // 本物の名前の終わりは、今の利用者の番号
    let user = pipe_name().unwrap();
    let user = user.strip_prefix(r"\\.\pipe\gijilog-").unwrap().to_owned();
    assert!(user.starts_with("S-1-5-"), "{user}");
    // P は「上から受け継がない」、FA は「全部」。1行だけ
    assert_eq!(rules, format!("D:P(A;;FA;;;{user})"));
}

/// 自分の PC に、ほかの PC と同じ道（`\\127.0.0.1\pipe`）で入ろうとしても断られる
#[test]
fn a_connection_that_came_through_the_network_is_refused() {
    let from_outside = |name: &str| connect(&name.replace(r"\\.\", r"\\127.0.0.1\"));
    // 比べるために、断る旗の無いパイプを作る
    let plain = name("plain");
    let wide: Vec<u16> = plain.encode_utf16().chain([0]).collect();
    // 安全：名前は 0 で終わる。閉じるのは、試験のプログラムが終わる時
    let handle = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
            PIPE_ACCESS_DUPLEX,
            0,
            2,
            4096,
            4096,
            0,
            null(),
        )
    };
    assert_ne!(handle, INVALID_HANDLE_VALUE);
    let is_checkable = from_outside(&plain).is_ok();
    let ours = name("ours");
    let _server = open(&ours);
    assert!(from_outside(&ours).is_err());
    assert!(
        ask(&ours, &request("a")).is_ok(),
        "同じ PC の中からは入れる"
    );
    // 共有の仕組みが止まっている PC では、旗が無くても入れないので、比べられない
    println!("旗の無いパイプには入れたか：{is_checkable}");
    if std::env::var_os("MINUTES_NEEDS_REMOTE_CHECK").is_some() {
        assert!(is_checkable);
    }
}

#[test]
fn a_name_that_is_already_taken_is_not_shared() {
    let name = name("taken");
    let first = open(&name);
    let second = LinkServer::open(&name, Arc::new(echo));
    assert!(matches!(second, Err(OpenError::Taken)));
    assert_eq!(ask(&name, &request("a")).unwrap().text, "a\n{\"id\":\"x\"}");
    first.close();
    open(&name).close();
}

#[test]
fn closing_cuts_everyone_and_leaves_no_pipe() {
    let name = name("close");
    assert!(matches!(ask(&name, &request("a")), Err(AskError::NotOpen)));
    let server = open(&name);
    let mut quiet = connect(&name).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let started = Instant::now();
    server.close();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(quiet.read(&mut [0; 8]).unwrap_or(0), 0, "切れている");
    assert!(matches!(ask(&name, &request("a")), Err(AskError::NotOpen)));
}

/// 返事を作っている途中でも、相手は待たされずに切れる
#[test]
fn closing_does_not_wait_to_cut_someone_being_answered() {
    let name = name("busy");
    let server = open(&name);
    std::thread::scope(|scope| {
        let asking = scope.spawn(|| {
            let result = ask(&name, &request("slow"));
            (result, Instant::now())
        });
        std::thread::sleep(Duration::from_millis(300));
        let closed_at = Instant::now();
        server.close();
        let (result, ended_at) = asking.join().unwrap();
        assert!(matches!(result, Err(AskError::Failed(_))));
        assert!(ended_at.saturating_duration_since(closed_at) < Duration::from_secs(1));
    });
}

#[test]
fn requests_are_carried_as_they_are() {
    let name = name("carry");
    let _server = open(&name);
    let reply = ask(&name, &request("bad")).unwrap();
    assert!(reply.is_error && reply.text.starts_with("bad\n"));
    // 256KB ちょうどまでは運び、超えたら送らない
    let mut large = request("large");
    large.args = json!("");
    let room = MAX_REQUEST_BYTES - serde_json::to_vec(&large).unwrap().len() - 1;
    large.args = json!("a".repeat(room));
    assert!(ask(&name, &large).unwrap().text.len() > room);
    large.args = json!("a".repeat(room + 1));
    assert!(matches!(ask(&name, &large), Err(AskError::TooLarge)));
    // 決まりを守らない相手が送り続けても、途中で切る
    let mut rude = connect(&name).unwrap();
    let piece = vec![b'a'; 64 * 1024];
    let sent = (0..64)
        .take_while(|_| rude.write_all(&piece).is_ok())
        .count();
    assert!(sent < 10, "{sent}");
    // 古い中継ぎと、形の違う頼みごと
    for (line, wanted) in [
        (
            "{\"linkVersion\":0,\"pass\":\"\",\"tool\":\"a\",\"args\":{}}\n",
            "部品が古い",
        ),
        ("GET / HTTP/1.1\n", "形が違います"),
    ] {
        let mut old = connect(&name).unwrap();
        old.write_all(line.as_bytes()).unwrap();
        let mut reply = vec![0; 4096];
        let count = old.read(&mut reply).unwrap();
        let reply: LinkReply = serde_json::from_slice(&reply[..count]).unwrap();
        assert!(
            reply.is_error && reply.text.contains(wanted),
            "{}",
            reply.text
        );
    }
}

/// 同時に4つまで。5つ目は断らずに待たせる
#[test]
fn the_fifth_waits_for_a_place() {
    let name = name("four");
    let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (inside, highest) = (now.clone(), most.clone());
    let answer = move |request| {
        highest.fetch_max(inside.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(150));
        inside.fetch_sub(1, Ordering::SeqCst);
        echo(request)
    };
    let _server = LinkServer::open(&name, Arc::new(answer)).unwrap();
    std::thread::scope(|scope| {
        for _ in 0..9 {
            scope.spawn(|| ask(&name, &request("a")).unwrap());
        }
    });
    assert_eq!(most.load(Ordering::SeqCst), MAX_CONNECTIONS);
}

#[test]
fn a_pass_is_long_and_never_the_same() {
    let (a, b) = (new_pass().unwrap(), new_pass().unwrap());
    assert!(a.len() == 64 && a.chars().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(a, b);
}
