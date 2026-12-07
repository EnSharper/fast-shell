//! 1 つのファイルへの操作 (Windows)。
//!
//! 走査 ([`fsh_common::fts`]) が渡す完全な名前 ([`Entry::access_path`]) で `std::fs` を使う。
//!
//! - 書き込み禁止の判定は、ディレクトリ以外のファイルの読み込み専用の属性で行う (ディレクトリの
//!   読み込み専用の属性は中身の作成・削除を妨げないため、書き込み禁止とみなさない)。
//! - Windows は読み込み専用のファイル (とディレクトリ) を削除できないため、削除がアクセス拒否で
//!   失敗し、読み込み専用の属性が付いていれば、属性を外して削除し直す (Unix の rm は親に書き込めれば
//!   ファイルの権限によらず削除できる)。削除し直しても失敗すれば属性を元に戻す。
//! - ディレクトリへのシンボリックリンクとジャンクションは `RemoveDirectoryW` で削除する
//!   (リンク自体を削除し、参照先には触れない)。

use std::io;
use std::os::windows::fs::FileTypeExt;
use std::path::Path;

use fsh_common::fts::{Entry, Stat};

use crate::{DirStatus, EntryOps, FileInfo};

/// ERROR_ACCESS_DENIED。
const ACCESS_DENIED: i32 = 5;

impl EntryOps for Entry<'_> {
    fn lstat(&self) -> io::Result<FileInfo> {
        std::fs::symlink_metadata(self.access_path()).map(|m| FileInfo {
            size: i64::try_from(m.len()).unwrap_or(i64::MAX),
            mode: Stat::from(m).mode(),
        })
    }

    fn access_write(&self) -> io::Result<bool> {
        let m = std::fs::symlink_metadata(self.access_path())?;
        Ok(m.is_dir() || !m.permissions().readonly())
    }

    fn dir_status(&self) -> DirStatus {
        match std::fs::read_dir(self.access_path()) {
            Ok(mut it) => match it.next() {
                None => DirStatus::Empty,
                Some(Ok(_)) => DirStatus::NonEmpty,
                Some(Err(e)) => DirStatus::Error(e),
            },
            Err(e) => DirStatus::Error(e),
        }
    }

    fn remove(&self, is_dir: bool) -> io::Result<()> {
        let path = self.access_path();
        let link_dir = !is_dir
            && std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink_dir());
        let remove = |p: &Path| {
            if is_dir || link_dir {
                std::fs::remove_dir(p)
            } else {
                std::fs::remove_file(p)
            }
        };
        match remove(path) {
            Err(e) if e.raw_os_error() == Some(ACCESS_DENIED) => {
                let Ok(meta) = std::fs::symlink_metadata(path) else {
                    return Err(e);
                };
                let mut perm = meta.permissions();
                if !perm.readonly() {
                    return Err(e);
                }
                #[expect(
                    clippy::permissions_set_readonly_false,
                    reason = "Windows の読み込み専用の属性を外すだけ"
                )]
                perm.set_readonly(false);
                if std::fs::set_permissions(path, perm.clone()).is_err() {
                    return Err(e);
                }
                remove(path).inspect_err(|_| {
                    perm.set_readonly(true);
                    let _ = std::fs::set_permissions(path, perm);
                })
            }
            r => r,
        }
    }
}

/// GNU の `can_write_any_file` (Windows では常に偽)。
pub fn can_write_any_file() -> bool {
    false
}

/// `--preserve-root=all` で比べる、`name` のデバイス番号 (Windows には無いので、`stat` できれば 0)。
pub fn lstat_dev(name: &[u8]) -> io::Result<u64> {
    std::fs::symlink_metadata(fsh_common::osstr::from_bytes(name)).map(|_| 0)
}

/// エラー番号の分類 (GNU の remove.c が `errno` と比べるものに近い Windows のエラーコード)。
pub mod errno {
    use std::io;

    fn is(e: &io::Error, codes: &[i32]) -> bool {
        e.raw_os_error().is_some_and(|c| codes.contains(&c))
    }

    /// 存在しないことを表すエラーか (ERROR_FILE_NOT_FOUND・ERROR_PATH_NOT_FOUND・
    /// ERROR_INVALID_NAME・ERROR_DIRECTORY)。
    pub fn nonexistent(e: &io::Error) -> bool {
        is(e, &[2, 3, 123, 267])
    }

    /// 読めないディレクトリの削除の失敗で、走査のエラーに置き換えるもの
    /// (ERROR_DIR_NOT_EMPTY・ERROR_DIRECTORY)。
    pub fn replace_for_unreadable(e: &io::Error) -> bool {
        is(e, &[145, 267])
    }

    /// ERROR_ACCESS_DENIED か。
    pub fn is_eacces(e: &io::Error) -> bool {
        is(e, &[super::ACCESS_DENIED])
    }

    /// `Is a directory` (fsh_common の EISDIR 相当)。
    pub fn eisdir() -> io::Error {
        fsh_common::is_a_directory()
    }

    /// ERROR_DIR_NOT_EMPTY。
    pub fn enotempty() -> io::Error {
        io::Error::from_raw_os_error(145)
    }
}
