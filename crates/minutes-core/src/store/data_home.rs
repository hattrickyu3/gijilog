//! アプリのデータの置き場を決める。識別名を変える前の置き場があれば、中身を写して引っ越す。
//!
//! たとえると、荷物を新しい家へ「写し」で運び、全部そろったのを確かめてから表札を掛ける。
//! 前の家の荷物には触らない。
//!
//! 約束：
//!   - 前の置き場のファイルを、書き換えも消しもしない。引っ越した後も控えとして残る
//!   - 今の置き場（`home`）は、全部の写しが元と同じだと確かめた後に、1回の改名で現れる。
//!     途中で落ちても、欠けた置き場を使い始めることは無い
//!   - 引っ越せなかった時は、前の置き場をそのまま使う。次に開いた時に、もう一度試す
//!   - 今の置き場がすでにあれば、前の置き場は見ない（後から前の版で録った物で上書きしない）

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use super::atomic::rename_with_retry;
use super::save_root::{free_bytes, NEEDED_FREE_BYTES};
use super::{IoContext, StoreError};

/// 画面の部品（WebView2）の作業用。利用者の物は入っていないので写さない
const NOT_CARRIED: &str = "EBWebView";
const CHUNK: usize = 1024 * 1024;

/// 引っ越しがどうなったか
#[derive(Debug, PartialEq, Eq)]
pub enum Move {
    /// 前の置き場が無いか、もう引っ越してある
    NotNeeded,
    Done {
        files: usize,
        bytes: u64,
    },
    /// 前の置き場のまま使う。中身は、画面に出せる理由
    Failed(String),
}

/// 決まった置き場
#[derive(Debug, PartialEq, Eq)]
pub struct DataHome {
    pub folder: PathBuf,
    pub moved: Move,
}

/// 引っ越しの各段。試験がここで止めて、前の置き場が使えることを確かめる
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveStage {
    /// ファイルを1つ写した
    FileCopied,
    /// 全部を写した。まだ確かめていない
    AllCopied,
    /// 写しが元と同じだと確かめた。まだ改名していない
    Checked,
}

/// 引っ越しが要るか：今の置き場がまだ無く、前の置き場に中身がある。
/// どちらかを確かめられない時は失敗を返す（空の置き場で始めて、録音が消えたように見せないため）
pub fn needs_move(home: &Path, before: &Path) -> Result<bool, StoreError> {
    const ACTION: &str = "データの置き場の確認";
    if home.try_exists().at(ACTION, home)? {
        return Ok(false);
    }
    let entries = match fs::read_dir(before) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e).at(ACTION, before),
    };
    for entry in entries {
        if entry.at(ACTION, before)?.file_name() != OsStr::new(NOT_CARRIED) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 使う置き場を決める。要れば引っ越す。前の置き場を書き換えるアプリが動いていない時に呼ぶ
pub fn settle(home: &Path, before: &Path) -> Result<DataHome, StoreError> {
    settle_with_hook(home, before, &mut |_, _| Ok(()))
}

/// `settle` と同じ。各段で止める試験のための入口。渡すのは、段と、写している途中のフォルダ
pub fn settle_with_hook(
    home: &Path,
    before: &Path,
    hook: &mut dyn FnMut(MoveStage, &Path) -> io::Result<()>,
) -> Result<DataHome, StoreError> {
    if !needs_move(home, before)? {
        return Ok(DataHome {
            folder: home.to_owned(),
            moved: Move::NotNeeded,
        });
    }
    let moving = home.with_extension("moving");
    match carry(home, before, &moving, hook) {
        Ok(moved) => Ok(DataHome {
            folder: home.to_owned(),
            moved,
        }),
        Err(error) => {
            // 消せなくても、次に引っ越す前に消す
            let _ = fs::remove_dir_all(&moving);
            Ok(DataHome {
                folder: before.to_owned(),
                moved: Move::Failed(error.to_string()),
            })
        }
    }
}

fn carry(
    home: &Path,
    before: &Path,
    moving: &Path,
    hook: &mut dyn FnMut(MoveStage, &Path) -> io::Result<()>,
) -> Result<Move, StoreError> {
    const ACTION: &str = "データの引っ越し";
    // 前に途中で落ちた時の、写しかけ
    if moving.try_exists().at(ACTION, moving)? {
        fs::remove_dir_all(moving).at(ACTION, moving)?;
    }
    fs::create_dir_all(moving).at(ACTION, moving)?;
    let goods = Goods::list(before)?;
    require_room(moving, goods.bytes)?;
    for folder in &goods.folders {
        fs::create_dir(moving.join(folder)).at(ACTION, folder)?;
    }
    for file in &goods.files {
        copy_file(&before.join(file), &moving.join(file)).at(ACTION, file)?;
        hook(MoveStage::FileCopied, moving).at(ACTION, file)?;
    }
    hook(MoveStage::AllCopied, moving).at(ACTION, moving)?;
    // 写している間に増えた物・変わった物があれば、ここで分かる
    if Goods::list(before)? != goods || Goods::list(moving)? != goods {
        return Err(changed(before));
    }
    for file in &goods.files {
        if !is_same(&before.join(file), &moving.join(file)).at(ACTION, file)? {
            return Err(changed(&before.join(file)));
        }
    }
    hook(MoveStage::Checked, moving).at(ACTION, moving)?;
    rename_with_retry(moving, home).at(ACTION, home)?;
    Ok(Move::Done {
        files: goods.files.len(),
        bytes: goods.bytes,
    })
}

fn changed(path: &Path) -> StoreError {
    StoreError::Invalid {
        path: path.to_owned(),
        why: "写した物が元と違いました".into(),
    }
}

fn require_room(folder: &Path, bytes: u64) -> Result<(), StoreError> {
    const MIB: u64 = 1024 * 1024;
    // 引っ越しでディスクを使い切り、録音できなくならないようにする
    let needed = bytes.saturating_add(NEEDED_FREE_BYTES);
    if free_bytes(folder)? >= needed {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::StorageFull,
        format!("ディスクの空きが{}MB以上必要です", needed / MIB),
    ))
    .at("データの引っ越し", folder)
}

/// 運ぶ物の一覧。場所は、置き場からの相対。並びはいつも同じ
#[derive(Debug, Default, PartialEq, Eq)]
struct Goods {
    /// 親が先に来る
    folders: Vec<PathBuf>,
    files: Vec<PathBuf>,
    bytes: u64,
}

impl Goods {
    fn list(root: &Path) -> Result<Self, StoreError> {
        let mut goods = Self::default();
        goods.add(root, Path::new(""))?;
        Ok(goods)
    }

    fn add(&mut self, root: &Path, inside: &Path) -> Result<(), StoreError> {
        const ACTION: &str = "引っ越す物の確認";
        let folder = root.join(inside);
        let mut entries = fs::read_dir(&folder)
            .and_then(|entries| entries.collect::<io::Result<Vec<_>>>())
            .at(ACTION, &folder)?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let place = inside.join(entry.file_name());
            if place == Path::new(NOT_CARRIED) {
                continue;
            }
            let about = entry.metadata().at(ACTION, &entry.path())?;
            if about.is_dir() {
                self.folders.push(place.clone());
                self.add(root, &place)?;
            } else if about.is_file() {
                self.files.push(place);
                self.bytes += about.len();
            } else {
                // アプリは作らない。指す先まで写すと、終わらないことがある
                return Err(StoreError::Invalid {
                    path: entry.path(),
                    why: "別の場所を指すリンクは引っ越せません".into(),
                });
            }
        }
        Ok(())
    }
}

/// 中身と更新日時を写す。成功を返した時、ディスクまで届いている
fn copy_file(from: &Path, to: &Path) -> io::Result<()> {
    let mut source = File::open(from)?;
    let mut copy = File::create_new(to)?;
    let mut chunk = vec![0; CHUNK];
    loop {
        let count = source.read(&mut chunk)?;
        if count == 0 {
            break;
        }
        copy.write_all(&chunk[..count])?;
    }
    copy.set_modified(source.metadata()?.modified()?)?;
    copy.sync_all()
}

fn is_same(one: &Path, other: &Path) -> io::Result<bool> {
    let (mut one, mut other) = (File::open(one)?, File::open(other)?);
    if one.metadata()?.len() != other.metadata()?.len() {
        return Ok(false);
    }
    let (mut left, mut right) = (vec![0; CHUNK], vec![0; CHUNK]);
    loop {
        let count = one.read(&mut left)?;
        if count == 0 {
            return Ok(true);
        }
        other.read_exact(&mut right[..count])?;
        if left[..count] != right[..count] {
            return Ok(false);
        }
    }
}
