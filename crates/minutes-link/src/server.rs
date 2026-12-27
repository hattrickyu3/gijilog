//! アプリの側。頼みごとを受け取り、返事を返す。

use std::io;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY};

use crate::win::{Pipe, Signal};
use crate::{LinkReply, LinkRequest, LINK_VERSION, MAX_CONNECTIONS, MAX_REQUEST_BYTES};

/// つないだまま黙っている相手を待つ長さ
const QUIET_LIMIT: Duration = Duration::from_secs(10);

const OLD_PART: &str =
    "つなぐ部品が古いです。ぎじログの設定から入れ直すよう、利用者に伝えてください";
const NOT_A_REQUEST: &str = "頼みごとの形が違います";

#[derive(Debug)]
pub enum OpenError {
    /// 同じ名前のパイプを、ほかのプログラムが先に開いている
    Taken,
    Failed(io::Error),
}

/// 頼みごと1つに返事をする人
type Answer = dyn Fn(LinkRequest) -> LinkReply + Send + Sync;

/// 開いている窓口。
///
/// 約束：
///   - `close` から戻ったら、パイプは存在しない。つながっていた相手は、戻る前に切れている
///   - 同時につながれるのは `MAX_CONNECTIONS` まで。大きすぎる頼みごとは、読むのをやめて切る
pub struct LinkServer {
    pipes: Vec<Arc<Pipe>>,
    stop: Arc<Signal>,
    threads: Vec<JoinHandle<()>>,
}

impl LinkServer {
    pub fn open(name: &str, answer: Arc<Answer>) -> Result<Self, OpenError> {
        let mut server = Self {
            pipes: Vec::new(),
            stop: Arc::new(Signal::new().map_err(OpenError::Failed)?),
            threads: Vec::new(),
        };
        for at in 0..MAX_CONNECTIONS {
            let pipe = Pipe::create(name, MAX_CONNECTIONS, at == 0).map_err(|error| match error
                .raw_os_error()
                .map(|code| code as u32)
            {
                Some(ERROR_ACCESS_DENIED | ERROR_PIPE_BUSY) => OpenError::Taken,
                _ => OpenError::Failed(error),
            })?;
            server.pipes.push(Arc::new(pipe));
        }
        for pipe in server.pipes.clone() {
            let (stop, answer) = (server.stop.clone(), answer.clone());
            let thread = thread::Builder::new()
                .name("minutes-link".into())
                .spawn(move || serve(&pipe, &stop, answer.as_ref()))
                .map_err(OpenError::Failed)?;
            server.threads.push(thread);
        }
        Ok(server)
    }

    /// 閉じる。今している返事は、相手に届けずに捨てる
    pub fn close(self) {}
}

impl Drop for LinkServer {
    fn drop(&mut self) {
        self.stop.raise();
        self.pipes.iter().for_each(|pipe| pipe.cut());
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

fn serve(pipe: &Pipe, stop: &Signal, answer: &Answer) {
    loop {
        match pipe.wait_for_client(stop) {
            Ok(()) => {
                // 相手が途中でいなくなっただけなら、次の相手を待つ
                let _ = talk(pipe, stop, answer);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return,
            // つながった直後に相手が帰った時など。続けて失敗しても、CPU を使い切らないようにする
            Err(_) => thread::sleep(Duration::from_millis(20)),
        }
        pipe.cut();
    }
}

/// 1つの相手の、1つの頼みごと
fn talk(pipe: &Pipe, stop: &Signal, answer: &Answer) -> io::Result<()> {
    let line = read_line(pipe, stop)?;
    let reply = match serde_json::from_slice::<LinkRequest>(&line) {
        Ok(request) if request.link_version == LINK_VERSION => answer(request),
        Ok(_) => refuse(OLD_PART),
        Err(_) => refuse(NOT_A_REQUEST),
    };
    let mut bytes = serde_json::to_vec(&reply)?;
    bytes.push(b'\n');
    pipe.write_all(&bytes, stop, QUIET_LIMIT)?;
    // 相手が読み終えて帰るまで待つ。先に切ると、届く前の返事が消える
    let _ = pipe.read(&mut [0], stop, QUIET_LIMIT);
    Ok(())
}

fn refuse(text: &str) -> LinkReply {
    LinkReply {
        is_error: true,
        text: text.into(),
    }
}

fn read_line(pipe: &Pipe, stop: &Signal) -> io::Result<Vec<u8>> {
    let (mut line, mut part) = (Vec::new(), vec![0; 16 * 1024]);
    loop {
        let count = pipe.read(&mut part, stop, QUIET_LIMIT)?;
        line.extend_from_slice(&part[..count]);
        if line.len() > MAX_REQUEST_BYTES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if line.last() == Some(&b'\n') {
            return Ok(line);
        }
    }
}
