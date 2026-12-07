//! ファイルシステムの操作 (Windows)。作る先のディレクトリは名前で持ち、`std::fs` で操作する。
//!
//! - ハードリンクは `CreateHardLinkW` (`std::fs::hard_link`)。`-L` でシンボリックリンクを辿る場合は
//!   辿った先の名前 (`std::fs::canonicalize`) へのリンクを作る。
//! - シンボリックリンクは、値をリンクの親ディレクトリから解決した先がディレクトリなら
//!   ディレクトリのシンボリックリンク (`symlink_dir`)、そうでなければファイルのシンボリックリンク
//!   (`symlink_file`) にする。作るには管理者の権限か開発者モードが要る。
//! - デバイスと i ノード番号はボリュームのシリアル番号とファイルのインデックス
//!   (`GetFileInformationByHandle`) で代用する。

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
};

use crate::backup::{BackupFs, NameMax};

/// ERROR_DIRECTORY (ディレクトリ名が無効。`ENOTDIR` に当たる)。
const ERROR_DIRECTORY: i32 = 267;

/// 作る先のディレクトリ (`None` は現在のディレクトリ)。
#[derive(Debug)]
pub struct Dir {
    path: Option<PathBuf>,
}

fn os(name: &[u8]) -> OsString {
    fsh_common::osstr::from_bytes(name)
}

impl Dir {
    /// 現在のディレクトリ。
    pub fn cwd() -> Dir {
        Dir { path: None }
    }

    /// `path` がディレクトリなら、それを作る先にする (`follow` が偽なら、ディレクトリへの
    /// シンボリックリンク・ジャンクションは受け付けない)。
    pub fn open(path: &[u8], follow: bool) -> io::Result<Dir> {
        let p = PathBuf::from(os(path));
        let m = if follow {
            std::fs::metadata(&p)?
        } else {
            std::fs::symlink_metadata(&p)?
        };
        if !m.is_dir() || m.file_type().is_symlink() {
            return Err(io::Error::from_raw_os_error(ERROR_DIRECTORY));
        }
        Ok(Dir { path: Some(p) })
    }

    fn join(&self, name: &[u8]) -> PathBuf {
        match &self.path {
            Some(d) => d.join(os(name)),
            None => PathBuf::from(os(name)),
        }
    }
}

/// `stat` の結果のうち使うもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meta {
    pub dev: u64,
    pub ino: u64,
    pub nlink: u64,
    pub is_dir: bool,
}

fn meta(path: &Path, follow: bool) -> io::Result<Meta> {
    let flags = FILE_FLAG_BACKUP_SEMANTICS
        | if follow {
            0
        } else {
            FILE_FLAG_OPEN_REPARSE_POINT
        };
    // 属性だけを読む (アクセス権 0)
    let file: File = OpenOptions::new()
        .access_mode(0)
        .custom_flags(flags)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `file` が有効なハンドルを所有しており、`info` は書き込み可能な構造体。
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let link = !follow && std::fs::symlink_metadata(path)?.file_type().is_symlink();
    Ok(Meta {
        dev: u64::from(info.dwVolumeSerialNumber),
        ino: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        nlink: u64::from(info.nNumberOfLinks),
        is_dir: !link && info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0,
    })
}

/// 現在のディレクトリからの `path` の `stat` (`follow` が偽なら `lstat`)。
pub fn stat(path: &[u8], follow: bool) -> io::Result<Meta> {
    meta(Path::new(&os(path)), follow)
}

/// `dir` からの `name` の `lstat`。
pub fn lstat_at(dir: &Dir, name: &[u8]) -> io::Result<Meta> {
    meta(&dir.join(name), false)
}

/// `source` へのハードリンク `dir`/`name` を作る。
pub fn link_at(source: &[u8], dir: &Dir, name: &[u8], follow: bool) -> io::Result<()> {
    let src = PathBuf::from(os(source));
    let src = if follow && std::fs::symlink_metadata(&src)?.file_type().is_symlink() {
        std::fs::canonicalize(&src)?
    } else {
        src
    };
    std::fs::hard_link(src, dir.join(name))
}

/// 値が `target` のシンボリックリンク `dir`/`name` を作る。
pub fn symlink_at(target: &[u8], dir: &Dir, name: &[u8]) -> io::Result<()> {
    let link = dir.join(name);
    let target = PathBuf::from(os(target));
    // 相対パスの値はリンクの親ディレクトリから解決する
    let resolved = match link.parent() {
        Some(p) if target.is_relative() => p.join(&target),
        _ => target.clone(),
    };
    if std::fs::metadata(resolved).is_ok_and(|m| m.is_dir()) {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    }
}

/// ERROR_ACCESS_DENIED。
const ERROR_ACCESS_DENIED: i32 = 5;

/// `dir` の中で名前を変える (既存のファイルは置き換える)。`MoveFileExW` はディレクトリへの
/// シンボリックリンク・ジャンクションを置き換えられない (ERROR_ACCESS_DENIED) ため、その場合に
/// 限り、置き換え先がそれ (名前代理の再解析点でディレクトリの属性を持つもの) なら削除してから
/// 名前を変え直す (この場合は作る先が無い瞬間ができる)。
pub fn rename_at(dir: &Dir, from: &[u8], to: &[u8]) -> io::Result<()> {
    let (from, to) = (dir.join(from), dir.join(to));
    std::fs::rename(&from, &to).or_else(|e| {
        if e.raw_os_error() != Some(ERROR_ACCESS_DENIED) {
            return Err(e);
        }
        match std::fs::symlink_metadata(&to) {
            Ok(m) if is_dir_link(&m) => {
                std::fs::remove_dir(&to)?;
                std::fs::rename(&from, &to)
            }
            _ => Err(e),
        }
    })
}

/// ディレクトリへのシンボリックリンクかジャンクション (名前代理の再解析点で、ディレクトリの属性を
/// 持つもの。クラウドファイルのプレースホルダーなど名前代理でない再解析点は含めない)。
fn is_dir_link(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    m.file_type().is_symlink() && m.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0
}

/// `dir` の中のファイル (ディレクトリへのシンボリックリンクを含む) を削除する。
pub fn unlink_at(dir: &Dir, name: &[u8]) -> io::Result<()> {
    let p = dir.join(name);
    std::fs::remove_file(&p).or_else(|e| match std::fs::symlink_metadata(&p) {
        Ok(m) if m.file_type().is_symlink() => std::fs::remove_dir(&p),
        _ => Err(e),
    })
}

/// ディレクトリを unlink できるかもしれないか (gnulib の `UNLINK_CANNOT_UNLINK_DIR` で、できない)。
pub fn may_unlink_dir() -> bool {
    false
}

/// エラーの種類 (`errno` のうち、GNU が区別するもの)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Errno {
    Exist,
    NotDir,
    Inval,
    NoEnt,
    MLink,
    /// ディスクが一杯・書き込み禁止 (リンク先のファイル名を表示しない)。
    NoSpace,
    NameTooLong,
    Other,
}

/// `e` の種類 (Windows のエラーコードから)。
pub fn errno(e: &io::Error) -> Errno {
    match e.raw_os_error() {
        Some(80 | 183) => Errno::Exist,
        Some(ERROR_DIRECTORY) => Errno::NotDir,
        Some(87 | 123) => Errno::Inval,
        Some(2 | 3) => Errno::NoEnt,
        Some(1142) => Errno::MLink,
        Some(19 | 39 | 112) => Errno::NoSpace,
        Some(206) => Errno::NameTooLong,
        _ => Errno::Other,
    }
}

/// `EEXIST` に当たるエラー (ERROR_ALREADY_EXISTS)。
pub fn exist_error() -> io::Error {
    io::Error::from_raw_os_error(183)
}

/// 相対パスの長さの上限 (Windows では検査しない)。
pub const PATH_MAX: Option<usize> = None;

/// バックアップの名前を決めるための、`dir` からの相対名での操作。
pub struct DirFs<'a>(pub &'a Dir);

impl BackupFs for DirFs<'_> {
    fn for_each_name(&mut self, dir: &[u8], f: &mut dyn FnMut(&[u8])) {
        let Ok(it) = std::fs::read_dir(self.0.join(dir)) else {
            return;
        };
        for ent in it.flatten() {
            f(&fsh_common::osstr::to_bytes(&ent.file_name()));
        }
    }

    fn name_max(&mut self, _dir: &[u8]) -> NameMax {
        // NTFS・ReFS・FAT32 (長い名前) の上限
        NameMax::Limit(255)
    }
}
