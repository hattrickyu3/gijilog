//! Windows だけで使う所：エクスプローラーと、前の版のアプリの見張り。

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Shell::{
    AssocQueryStringW, ASSOCF_INIT_IGNOREUNKNOWN, ASSOCSTR_FRIENDLYAPPNAME,
};

/// 前の識別名のアプリの「動いている印」。持っている間、そのアプリは起動してもすぐ終わる
pub struct OldAppStopped(#[allow(dead_code)] OwnedHandle);

impl OldAppStopped {
    /// `identifier` のアプリが動いていなければ印を取る。動いていれば `None`
    pub fn hold(identifier: &str) -> std::io::Result<Option<Self>> {
        // 二重起動の検査の部品（tauri-plugin-single-instance）が使う名前
        let name = wide(OsStr::new(&format!("{identifier}-sim")));
        // SAFETY：名前は 0 で終わる。できた物は、すぐに閉じる係へ渡す
        unsafe {
            let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            let is_running = GetLastError() == ERROR_ALREADY_EXISTS;
            if handle.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let held = OwnedHandle::from_raw_handle(handle);
            Ok((!is_running).then_some(Self(held)))
        }
    }
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// フォルダをエクスプローラーで開く。開くのを待たない
pub fn open_in_explorer(folder: &Path) -> std::io::Result<()> {
    // 「,」を含む名前を引数の区切りと読まれないよう、必ず引用符で囲む（パスに「"」は使えない）
    explorer(&format!("\"{}\"", folder.display()))
}

/// 作ったファイルを利用者に渡す。開くアプリが決まっていればそれで開き、無ければ、選んだ形でフォルダを開く
pub fn hand_over(file: &Path) -> std::io::Result<()> {
    if file.extension().is_some_and(has_app_for) {
        return explorer(&format!("\"{}\"", file.display()));
    }
    explorer(&format!("/select,\"{}\"", file.display()))
}

fn explorer(argument: &str) -> std::io::Result<()> {
    // 同じ名前の別の実行ファイルを拾わないよう、Windows のフォルダの中のものを指す
    let windows = std::env::var_os("SystemRoot").map_or("C:\\Windows".into(), PathBuf::from);
    Command::new(windows.join("explorer.exe"))
        .raw_arg(argument)
        .spawn()
        .map(drop)
}

/// この拡張子を開くアプリが、Windows で決まっているか
fn has_app_for(extension: &OsStr) -> bool {
    let mut name = std::ffi::OsString::from(".");
    name.push(extension);
    let name = wide(&name);
    let mut length = 0;
    // SAFETY：名前は 0 で終わる。長さだけを聞くので、書き込み先は要らない
    let answer = unsafe {
        AssocQueryStringW(
            ASSOCF_INIT_IGNOREUNKNOWN,
            ASSOCSTR_FRIENDLYAPPNAME,
            name.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            &mut length,
        )
    };
    answer >= 0 && length > 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_knows_which_files_have_an_app() {
        assert!(has_app_for(OsStr::new("txt")));
        assert!(!has_app_for(OsStr::new("gijilog-nothing-opens-this")));
    }

    /// T-71：前の版のアプリが動いている間は引っ越さない。引っ越す間は、前の版を始めさせない
    #[test]
    fn only_one_side_can_hold_the_old_place() {
        let name = format!("gijilog-test-{}", std::process::id());
        let held = OldAppStopped::hold(&name).unwrap();
        assert!(held.is_some());
        assert!(OldAppStopped::hold(&name).unwrap().is_none());
        drop(held);
        assert!(OldAppStopped::hold(&name).unwrap().is_some());
    }
}
