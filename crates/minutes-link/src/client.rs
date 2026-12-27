//! 中継ぎの側。頼みごとを1つ送り、返事を受け取る。

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY};
use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;

use crate::win::{current_user, user_of_server, wait_until_free};
use crate::{LinkReply, LinkRequest, MAX_REQUEST_BYTES};

/// 4つともふさがっている時に、空くのを待つ長さ
const TURN_LIMIT: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub enum AskError {
    /// アプリが開いていないか、「AI とつなぐ」がオフ
    NotOpen,
    /// 頼みごとが大きすぎる。何も送っていない
    TooLarge,
    /// 途中で切れた、相手が別の利用者のプログラムだった、など
    Failed(io::Error),
}

/// 頼みごとを1つ送り、返事を待つ。
///
/// 約束：相手が同じ利用者のプログラムだと確かめるまで、合い札も中身も送らない
pub fn ask(name: &str, request: &LinkRequest) -> Result<LinkReply, AskError> {
    let mut line = serde_json::to_vec(request).map_err(|e| AskError::Failed(e.into()))?;
    line.push(b'\n');
    if line.len() > MAX_REQUEST_BYTES {
        return Err(AskError::TooLarge);
    }
    let mut pipe = connect(name)?;
    talk(&mut pipe, &line).map_err(AskError::Failed)
}

fn connect(name: &str) -> Result<File, AskError> {
    let limit = Instant::now() + TURN_LIMIT;
    loop {
        // アプリの側が、こちらの権限を借りて動くことを許さない
        let opened = OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(name);
        let error = match opened {
            Ok(pipe) => return Ok(pipe),
            Err(error) => error,
        };
        let left = limit.saturating_duration_since(Instant::now());
        match error.raw_os_error().map(|code| code as u32) {
            Some(ERROR_FILE_NOT_FOUND) => return Err(AskError::NotOpen),
            Some(ERROR_PIPE_BUSY) if !left.is_zero() => {
                wait_until_free(name, left.min(Duration::from_secs(1)));
            }
            _ => return Err(AskError::Failed(error)),
        }
    }
}

fn talk(pipe: &mut File, line: &[u8]) -> io::Result<LinkReply> {
    if user_of_server(pipe)? != current_user()? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    pipe.write_all(line)?;
    let mut reply = Vec::new();
    BufReader::new(pipe).read_until(b'\n', &mut reply)?;
    Ok(serde_json::from_slice(&reply)?)
}
