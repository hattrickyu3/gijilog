//! 保存先の検査（設計書 9.2）：書けるか、クラウド同期の中ではないか、空きがあるか。
//!
//! 約束：同期サービスを見つけたら必ず名前を返す。ただし、すべての同期サービスを
//! 見つけられるわけではない（画面でも常にそう伝える）。

use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use super::{IoContext, StoreError};

/// 録音を始めるのに要る空き（設計書 6.2）
pub const NEEDED_FREE_BYTES: u64 = 500 * 1024 * 1024;
/// 既定の候補のフォルダ名。「ドキュメント」は OneDrive に移されていることがあるので使わない
pub const DEFAULT_FOLDER_NAME: &str = "議事録";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct SaveRootCheck {
    pub path: String,
    /// 試し書きができた。同期サービスの下では試さないので偽
    pub writable: bool,
    /// 見つけた同期サービスの名前
    pub sync_service: Option<String>,
    /// 真の時だけ設定に保存した
    pub accepted: bool,
}

/// 保存先を調べる。同期サービスの下だと分かったら、試し書きもしない。`accepted` は「使ってよいか」で、設定への保存は呼び出し側が行う
pub fn check_save_root(path: &Path) -> SaveRootCheck {
    let sync_service = find_sync_service(path);
    let writable = sync_service.is_none() && can_write(path);
    SaveRootCheck {
        path: path.display().to_string(),
        writable,
        accepted: writable,
        sync_service,
    }
}

/// 小さなファイルを作って消せるか
fn can_write(folder: &Path) -> bool {
    let probe = folder.join(format!(".minutes-write-test-{}", std::process::id()));
    let created = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .and_then(|mut file| std::io::Write::write_all(&mut file, b"ok"));
    let removed = fs::remove_file(&probe);
    created.is_ok() && removed.is_ok()
}

/// 同期サービスのフォルダの中なら、その名前を返す。まだ無いフォルダは、親で判断する
pub fn find_sync_service(path: &Path) -> Option<String> {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let existing = absolute.ancestors().find(|p| p.exists())?;
    // リンクで別の場所を指していることがあるので、指している先も調べる
    let real = fs::canonicalize(existing).unwrap_or_else(|_| existing.to_owned());
    let places = SyncPlaces::on_this_pc();
    windows_sync_provider(&real)
        .or_else(|| google_drive_volume(existing))
        .or_else(|| places.service_at(&absolute))
        .or_else(|| places.service_at(&real))
}

/// この PC で分かっている、同期フォルダの場所
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncPlaces {
    /// （フォルダ, サービスの名前）
    pub roots: Vec<(PathBuf, String)>,
    /// 利用者のフォルダ（C:\Users\名前）
    pub profile: Option<PathBuf>,
}

/// 利用者のフォルダの直下にある時、同期フォルダとみなす名前（前の部分が合えばよい）
const KNOWN_PROFILE_FOLDERS: [(&str, &str); 11] = [
    ("onedrive", "OneDrive"),
    ("dropbox", "Dropbox"),
    ("google drive", "Google ドライブ"),
    ("google ドライブ", "Google ドライブ"),
    ("googledrive", "Google ドライブ"),
    ("iclouddrive", "iCloud Drive"),
    ("box sync", "Box"),
    ("pclouddrive", "pCloud"),
    ("nextcloud", "Nextcloud"),
    ("owncloud", "ownCloud"),
    ("proton drive", "Proton Drive"),
];
/// 名前が短く、前の部分だけでは決められないもの（全体が合う時だけ）
const KNOWN_PROFILE_FOLDERS_EXACT: [(&str, &str); 2] = [("box", "Box"), ("mega", "MEGA")];
/// どこにあっても Google ドライブとみなす名前
const GOOGLE_ROOT_NAMES: [&str; 2] = ["my drive", "マイドライブ"];

impl SyncPlaces {
    pub fn on_this_pc() -> Self {
        let mut roots: Vec<(PathBuf, String)> = std::env::vars_os()
            .filter(|(key, value)| {
                key.to_string_lossy().to_lowercase().starts_with("onedrive") && !value.is_empty()
            })
            .map(|(_, value)| (PathBuf::from(value), "OneDrive".to_owned()))
            .collect();
        for base in ["APPDATA", "LOCALAPPDATA"] {
            let Some(base) = std::env::var_os(base) else {
                continue;
            };
            let info = Path::new(&base).join("Dropbox").join("info.json");
            if let Ok(bytes) = fs::read(info) {
                roots.extend(
                    dropbox_folders(&bytes)
                        .into_iter()
                        .map(|p| (p, "Dropbox".to_owned())),
                );
            }
        }
        Self {
            roots,
            profile: std::env::var_os("USERPROFILE").map(PathBuf::from),
        }
    }

    /// 場所の名前だけで判断する。ファイルには触らない
    pub fn service_at(&self, path: &Path) -> Option<String> {
        let parts = lower_parts(path);
        let is_inside = |root: &Path| {
            let root = lower_parts(root);
            !root.is_empty() && parts.starts_with(&root)
        };
        if let Some((_, name)) = self.roots.iter().find(|(root, _)| is_inside(root)) {
            return Some(name.clone());
        }
        if parts
            .iter()
            .any(|part| GOOGLE_ROOT_NAMES.contains(&part.as_str()))
        {
            return Some("Google ドライブ".into());
        }
        let profile = self.profile.as_deref().filter(|p| is_inside(p))?;
        let child = parts.get(lower_parts(profile).len())?;
        let by_prefix = KNOWN_PROFILE_FOLDERS
            .iter()
            .find(|(folder, _)| child.starts_with(folder));
        let exact = KNOWN_PROFILE_FOLDERS_EXACT
            .iter()
            .find(|(folder, _)| child == folder);
        by_prefix.or(exact).map(|(_, name)| (*name).to_owned())
    }
}

/// 比べるために、フォルダ名ごとに分けて小文字にする。`\\?\` の書き方の違いは無くす
fn lower_parts(path: &Path) -> Vec<String> {
    let text = path.to_string_lossy();
    let plain = text.strip_prefix(r"\\?\").unwrap_or(&text);
    Path::new(plain)
        .components()
        .filter(|part| !matches!(part, Component::RootDir | Component::CurDir))
        .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
        .collect()
}

/// Dropbox が場所を書いているファイル（info.json）から、フォルダを取り出す
fn dropbox_folders(json: &[u8]) -> Vec<PathBuf> {
    let Ok(serde_json::Value::Object(accounts)) = serde_json::from_slice(json) else {
        return Vec::new();
    };
    accounts
        .values()
        .filter_map(|account| account.get("path")?.as_str())
        .map(PathBuf::from)
        .collect()
}

// ---- Windows への問い合わせ ----

#[cfg(windows)]
fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

#[cfg(windows)]
fn from_wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

/// Windows のクラウド同期の仕組みに登録されたフォルダなら、サービスの名前
#[cfg(windows)]
fn windows_sync_provider(path: &Path) -> Option<String> {
    use windows_sys::Win32::Storage::CloudFilters::{
        CfGetSyncRootInfoByPath, CF_SYNC_ROOT_INFO_PROVIDER, CF_SYNC_ROOT_PROVIDER_INFO,
    };
    let path = wide(path);
    let mut info = CF_SYNC_ROOT_PROVIDER_INFO::default();
    let mut returned = 0u32;
    // 安全：path は0で終わる文字列、info は求める種類と同じ型で、大きさも正しく渡している
    let result = unsafe {
        CfGetSyncRootInfoByPath(
            path.as_ptr(),
            CF_SYNC_ROOT_INFO_PROVIDER,
            std::ptr::from_mut(&mut info).cast(),
            std::mem::size_of::<CF_SYNC_ROOT_PROVIDER_INFO>() as u32,
            &mut returned,
        )
    };
    if result < 0 {
        return None;
    }
    let name = from_wide(&info.ProviderName);
    Some(if name.is_empty() {
        "クラウド同期".into()
    } else {
        name
    })
}

/// Google ドライブ（ストリーミング）は、別のディスクとしてつながる。その名前で見分ける
#[cfg(windows)]
fn google_drive_volume(path: &Path) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};
    let path = wide(path);
    let mut root = [0u16; 1024];
    let mut label = [0u16; 261];
    // 安全：どの入れ物も、渡した長さのとおりの大きさがある。使わない値は null で断っている
    let is_known = unsafe {
        GetVolumePathNameW(path.as_ptr(), root.as_mut_ptr(), root.len() as u32) != 0
            && GetVolumeInformationW(
                root.as_ptr(),
                label.as_mut_ptr(),
                label.len() as u32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            ) != 0
    };
    (is_known && from_wide(&label).to_lowercase().contains("google drive"))
        .then(|| "Google ドライブ".into())
}

/// そのフォルダのあるディスクの空き（バイト）
#[cfg(windows)]
pub fn free_bytes(folder: &Path) -> Result<u64, StoreError> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide_path = wide(folder);
    let mut free = 0u64;
    // 安全：wide_path は0で終わる文字列、free は書き込み先として有効
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide_path.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error()).at("ディスクの空きの確認", folder);
    }
    Ok(free)
}

// ---- Android への問い合わせ ----

// 保存先はアプリの中だけなので、同期サービスのフォルダになることは無い
#[cfg(not(windows))]
fn windows_sync_provider(_: &Path) -> Option<String> {
    None
}
#[cfg(not(windows))]
fn google_drive_volume(_: &Path) -> Option<String> {
    None
}
/// そのフォルダのある所の空き（バイト）。システムだけが使える分は数えない
#[cfg(unix)]
pub fn free_bytes(folder: &Path) -> Result<u64, StoreError> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(folder.as_os_str().as_bytes())
        .map_err(std::io::Error::from)
        .at("空き容量の確認", folder)?;
    let mut found = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // 安全：path は0で終わる文字列、found は求める種類と同じ型。成功した時だけ中身を読む
    let found = unsafe {
        if libc::statvfs(path.as_ptr(), found.as_mut_ptr()) != 0 {
            return Err(std::io::Error::last_os_error()).at("空き容量の確認", folder);
        }
        found.assume_init()
    };
    // 型の大きさは、端末の種類で違う
    #[allow(clippy::unnecessary_cast)]
    Ok((found.f_bavail as u64).saturating_mul(found.f_frsize as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places() -> SyncPlaces {
        SyncPlaces {
            roots: vec![(PathBuf::from(r"D:\会社\OneDrive"), "OneDrive".into())],
            profile: Some(PathBuf::from(r"C:\Users\me")),
        }
    }

    #[test]
    fn known_sync_folders_are_found_by_place() {
        let service = |path: &str| places().service_at(Path::new(path));
        assert_eq!(service(r"D:\会社\OneDrive").as_deref(), Some("OneDrive"));
        assert_eq!(
            service(r"d:\会社\onedrive\授業\a").as_deref(),
            Some("OneDrive")
        );
        assert_eq!(
            service(r"\\?\D:\会社\OneDrive\a").as_deref(),
            Some("OneDrive")
        );
        assert_eq!(
            service(r"C:\Users\me\OneDrive - 大学\a").as_deref(),
            Some("OneDrive")
        );
        assert_eq!(
            service(r"C:\Users\me\Dropbox (個人)").as_deref(),
            Some("Dropbox")
        );
        assert_eq!(service(r"C:\Users\me\Box\a").as_deref(), Some("Box"));
        assert_eq!(
            service(r"G:\マイドライブ\授業").as_deref(),
            Some("Google ドライブ")
        );
        assert_eq!(
            service(r"C:\Users\me\Google ドライブ ストリーミング\a").as_deref(),
            Some("Google ドライブ")
        );
    }

    #[test]
    fn ordinary_folders_are_not_refused() {
        for path in [
            r"C:\Users\me\議事録",
            r"D:\会社\OneDriveの説明",
            r"D:\OneDrive",
            r"C:\Users\me\Boxing",
            r"C:\Users\me\a\Dropbox",
            r"C:\Users\other\Dropbox",
            r"C:\Users\me",
            r"C:\",
        ] {
            assert_eq!(places().service_at(Path::new(path)), None, "{path}");
        }
    }

    #[test]
    fn dropbox_locations_are_read_from_its_own_file() {
        let json =
            br#"{"personal":{"path":"E:\\Dropbox","host":1},"business":{"path":"E:\\Work"}}"#;
        let mut folders = dropbox_folders(json);
        folders.sort();
        assert_eq!(folders, [PathBuf::from(r"E:\Dropbox"), r"E:\Work".into()]);
        assert!(dropbox_folders(b"broken").is_empty());
    }

    #[test]
    fn a_writable_folder_passes_and_nothing_is_left_behind() {
        let folder = std::env::temp_dir().join(format!("minutes-root-{}", std::process::id()));
        assert!(
            !check_save_root(&folder).writable,
            "無いフォルダには書けない"
        );
        fs::create_dir_all(&folder).unwrap();
        let check = check_save_root(&folder);
        let left = fs::read_dir(&folder).unwrap().count();
        fs::remove_dir(&folder).unwrap();
        assert!(check.accepted && check.writable, "{check:?}");
        assert_eq!(left, 0);
        assert!(free_bytes(&std::env::temp_dir()).unwrap() > 0);
    }
}
