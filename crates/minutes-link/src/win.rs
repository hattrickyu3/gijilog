//! Windows の部品を呼ぶ所。`unsafe` はこのファイルだけに置く。

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::ptr::{null, null_mut};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    LocalFree, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::Cryptography::{
    BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId,
    WaitNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, OpenProcess, OpenProcessToken, SetEvent,
    WaitForMultipleObjects, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

const BUFFER_BYTES: u32 = 64 * 1024;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn check(is_ok: i32) -> io::Result<()> {
    if is_ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // 安全：今もらったばかりの、ほかの誰も閉じないハンドル
    Ok(unsafe { OwnedHandle::from_raw_handle(handle as RawHandle) })
}

// ---- 利用者 ----

/// このプログラムを動かしている利用者の番号（SID）
pub fn current_user() -> io::Result<String> {
    // 安全：返るのは閉じなくてよい、自分を指す特別なハンドル
    user_of(unsafe { GetCurrentProcess() })
}

fn user_of(process: HANDLE) -> io::Result<String> {
    let mut token = null_mut();
    // 安全：`process` は呼ぶ側が開いたもの。受け取ったハンドルは `owned` が閉じる
    check(unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) })?;
    let token = owned(token)?;
    // TOKEN_USER の後ろに SID が続く。SID は最大68バイトなので、これで必ず足りる
    let mut space = [0u64; 32];
    let mut used = 0;
    // 安全：`space` は8バイトにそろい、大きさを正しく伝えている。SID の文字は複製してから返す
    unsafe {
        check(GetTokenInformation(
            token.as_raw_handle() as HANDLE,
            TokenUser,
            space.as_mut_ptr().cast(),
            size_of_val(&space) as u32,
            &mut used,
        ))?;
        let user = &*space.as_ptr().cast::<TOKEN_USER>();
        let mut text = null_mut();
        check(ConvertSidToStringSidW(user.User.Sid, &mut text))?;
        let len = (0..).take_while(|at| *text.add(*at) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        Ok(sid)
    }
}

/// パイプの相手（アプリの側）を動かしている利用者
pub fn user_of_server(pipe: &impl AsRawHandle) -> io::Result<String> {
    let mut id = 0;
    // 安全：`pipe` は開いている間だけ借りている
    let process = unsafe {
        check(GetNamedPipeServerProcessId(
            pipe.as_raw_handle() as HANDLE,
            &mut id,
        ))?;
        owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id))?
    };
    user_of(process.as_raw_handle() as HANDLE)
}

/// 新しい合い札。でたらめな32バイトを、16進の64文字で返す
pub fn new_pass() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    // 安全：`bytes` の大きさを正しく伝えている
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(io::Error::other("でたらめな数を作れませんでした"));
    }
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

// ---- 合図 ----

/// 一度立てたら立ったままの合図
pub struct Signal(OwnedHandle);

impl Signal {
    pub fn new() -> io::Result<Self> {
        // 安全：引数は全部「無し」か定数
        owned(unsafe { CreateEventW(null(), 1, 0, null()) }).map(Self)
    }
    pub fn raise(&self) {
        // 安全：ハンドルは `self` が持っている
        unsafe { SetEvent(self.0.as_raw_handle() as HANDLE) };
    }
}

// ---- パイプ ----

/// 使える人を今の利用者だけにした、権限の記述
struct OnlyThisUser(PSECURITY_DESCRIPTOR);

impl OnlyThisUser {
    fn new() -> io::Result<Self> {
        // P：上から権限を受け継がない。1行だけなので、ほかの利用者も匿名も入れない
        let rule = wide(&format!("D:P(A;;GA;;;{})", current_user()?));
        let mut descriptor = null_mut();
        // 安全：`rule` は 0 で終わる。受け取った物は Drop で返す
        check(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                rule.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        })?;
        Ok(Self(descriptor))
    }
}
impl Drop for OnlyThisUser {
    fn drop(&mut self) {
        // 安全：`new` で受け取った物を、1回だけ返す
        unsafe { LocalFree(self.0) };
    }
}

/// アプリの側のパイプ1本
pub struct Pipe(OwnedHandle);

impl Pipe {
    /// `is_first` なら、同じ名前がもうある時に失敗する（なりすましを防ぐ）
    pub fn create(name: &str, count: usize, is_first: bool) -> io::Result<Self> {
        let user = OnlyThisUser::new()?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: user.0,
            bInheritHandle: 0,
        };
        let first = if is_first {
            FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            0
        };
        // 安全：名前は 0 で終わり、権限の記述はこの呼び出しの間ずっと生きている
        owned(unsafe {
            CreateNamedPipeW(
                wide(name).as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | first,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                count as u32,
                BUFFER_BYTES,
                BUFFER_BYTES,
                0,
                &attributes,
            )
        })
        .map(Self)
    }

    /// 相手が来るまで待つ
    pub fn wait_for_client(&self, stop: &Signal) -> io::Result<()> {
        self.run(stop, None, |pipe, work| unsafe {
            ConnectNamedPipe(pipe, work)
        })
        .map(drop)
    }

    pub fn read(&self, into: &mut [u8], stop: &Signal, limit: Duration) -> io::Result<usize> {
        self.run(stop, Some(limit), |pipe, work| unsafe {
            ReadFile(pipe, into.as_mut_ptr(), into.len() as u32, null_mut(), work)
        })
    }

    pub fn write_all(&self, mut bytes: &[u8], stop: &Signal, limit: Duration) -> io::Result<()> {
        while !bytes.is_empty() {
            let part = bytes.len().min(BUFFER_BYTES as usize);
            let written = self.run(stop, Some(limit), |pipe, work| unsafe {
                WriteFile(pipe, bytes.as_ptr(), part as u32, null_mut(), work)
            })?;
            bytes = &bytes[written..];
        }
        Ok(())
    }

    /// 相手を切り離す。切り離した相手は、読むことも書くこともできなくなる
    pub fn cut(&self) {
        // 安全：ハンドルは `self` が持っている
        unsafe { DisconnectNamedPipe(self.0.as_raw_handle() as HANDLE) };
    }

    /// 時間のかかる操作を1つ始め、終わるか、やめる合図か、時間切れまで待つ。
    ///
    /// 約束：戻った時、その操作はもう `work` にも渡した場所にも触らない
    fn run(
        &self,
        stop: &Signal,
        limit: Option<Duration>,
        start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> i32,
    ) -> io::Result<usize> {
        let done = Signal::new()?;
        let pipe = self.0.as_raw_handle() as HANDLE;
        let mut work = OVERLAPPED {
            hEvent: done.0.as_raw_handle() as HANDLE,
            ..OVERLAPPED::default()
        };
        if start(pipe, &mut work) == 0 {
            let error = io::Error::last_os_error();
            match error.raw_os_error().map(|code| code as u32) {
                Some(ERROR_IO_PENDING) => {}
                Some(ERROR_PIPE_CONNECTED) => return Ok(0),
                _ => return Err(error),
            }
        }
        let waits = [work.hEvent, stop.0.as_raw_handle() as HANDLE];
        let limit = limit.map_or(INFINITE, |limit| limit.as_millis() as u32);
        let mut moved = 0;
        // 安全：`work` は、取り消した時も GetOverlappedResult が終わりを見届けるまで動かさない
        unsafe {
            let woke = WaitForMultipleObjects(2, waits.as_ptr(), 0, limit);
            if woke != WAIT_OBJECT_0 {
                CancelIoEx(pipe, &work);
            }
            let result = check(GetOverlappedResult(pipe, &work, &mut moved, 1));
            match woke {
                WAIT_OBJECT_0 => result.map(|()| moved as usize),
                WAIT_TIMEOUT => Err(io::ErrorKind::TimedOut.into()),
                _ => Err(io::ErrorKind::Interrupted.into()),
            }
        }
    }
}

/// 全部ふさがっているパイプが空くのを待つ。空いたら真
pub fn wait_until_free(name: &str, limit: Duration) -> bool {
    // 安全：名前は 0 で終わる
    unsafe { WaitNamedPipeW(wide(name).as_ptr(), limit.as_millis() as u32) != 0 }
}
