//! 1 つのファイルへの操作 (Windows)。
//!
//! 走査 ([`fsh_common::fts`]) が渡す完全な名前 ([`Entry::access_path`]) で `std::fs` を使う。
//!
//! - 書き込み禁止の判定は、ディレクトリ以外のファイルの読み込み専用の属性で行う (ディレクトリの
//!   読み込み専用の属性は中身の作成・削除を妨げないため、書き込み禁止とみなさない)。
//! - Windows は読み込み専用のファイル (とディレクトリ) を通常の方法 (`DeleteFileW`・
//!   `RemoveDirectoryW`) では削除できないため、削除がアクセス拒否で失敗し、読み込み専用の属性が
//!   付いていれば、`FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE` を付けた
//!   `SetFileInformationByHandle (FileDispositionInfoEx)` で削除し直す (Unix の rm は親に書き込めれば
//!   ファイルの権限によらず削除できる)。属性は変えないので、残ったハードリンクの属性も変わらない。
//!   ハンドルは `FILE_FLAG_OPEN_REPARSE_POINT` で開き、シンボリックリンクの参照先には触れない。
//! - ディレクトリへのシンボリックリンクとジャンクションは `RemoveDirectoryW` で削除する
//!   (リンク自体を削除し、参照先には触れない)。

use std::ffi::c_void;
use std::io;
use std::os::windows::fs::{FileTypeExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path};

use fsh_common::fts::{Entry, Stat};

use crate::{DirStatus, EntryOps, FileInfo};

/// ERROR_ACCESS_DENIED。
const ACCESS_DENIED: i32 = 5;

/// `lstat` の結果 (走査の `stat` があればそれを使う。`Follow::Physical` なのでリンク自体の結果)。
fn metadata(ent: &Entry<'_>) -> io::Result<std::fs::Metadata> {
    match ent.stat() {
        Some(st) => Ok(st.metadata().clone()),
        None => std::fs::symlink_metadata(ent.access_path()),
    }
}

impl EntryOps for Entry<'_> {
    fn lstat(&self) -> io::Result<FileInfo> {
        metadata(self).map(|m| FileInfo {
            size: i64::try_from(m.len()).unwrap_or(i64::MAX),
            mode: Stat::from(m).mode(),
        })
    }

    fn access_write(&self) -> io::Result<bool> {
        let m = metadata(self)?;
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
        let meta = metadata(self).ok();
        let link_dir = !is_dir
            && meta
                .as_ref()
                .is_some_and(|m| m.file_type().is_symlink_dir());
        let r = if is_dir || link_dir {
            std::fs::remove_dir(path)
        } else {
            std::fs::remove_file(path)
        };
        match r {
            Err(e) if e.raw_os_error() == Some(ACCESS_DENIED) => {
                // 走査の後に変わっていることもあるので、属性は読み直す
                let readonly =
                    std::fs::symlink_metadata(path).is_ok_and(|m| m.permissions().readonly());
                if !readonly {
                    return Err(e);
                }
                match delete_ignoring_readonly(path) {
                    Ok(()) => Ok(()),
                    // 開けない・削除できない理由がアクセス拒否以外なら、そちらを表示する
                    Err(e2) if e2.raw_os_error() != Some(ACCESS_DENIED) => Err(e2),
                    Err(_) => Err(e),
                }
            }
            r => r,
        }
    }
}

/// 読み込み専用の属性を無視して削除する (属性は変えない)。
fn delete_ignoring_readonly(path: &Path) -> io::Result<()> {
    const DELETE: u32 = 0x0001_0000;
    const FILE_SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;
    // ディレクトリも開けるようにし、シンボリックリンク・ジャンクションは辿らない
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_DISPOSITION_INFO_EX: i32 = 21;
    const FLAG_DELETE: u32 = 0x1;
    const FLAG_POSIX_SEMANTICS: u32 = 0x2;
    const FLAG_IGNORE_READONLY_ATTRIBUTE: u32 = 0x10;

    #[repr(C)]
    struct FileDispositionInfoEx {
        flags: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn SetFileInformationByHandle(
            handle: *mut c_void,
            class: i32,
            info: *const c_void,
            size: u32,
        ) -> i32;
    }

    let file = std::fs::OpenOptions::new()
        .access_mode(DELETE)
        .share_mode(FILE_SHARE_ALL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let set = |flags: u32| {
        let info = FileDispositionInfoEx { flags };
        // SAFETY: ハンドルは上で開いた有効なもので、info は FILE_DISPOSITION_INFO_EX と同じ配置の
        // 読み取り可能な領域。
        let ok = unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FILE_DISPOSITION_INFO_EX,
                std::ptr::from_ref(&info).cast(),
                // 4 バイトの構造体
                std::mem::size_of::<FileDispositionInfoEx>() as u32,
            )
        };
        if ok != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    };
    // POSIX の削除の意味 (すぐに名前を消す) に対応しないファイルシステム (FAT 等) では
    // ERROR_INVALID_PARAMETER・ERROR_NOT_SUPPORTED になるので、そのときだけ外して試す
    match set(FLAG_DELETE | FLAG_POSIX_SEMANTICS | FLAG_IGNORE_READONLY_ATTRIBUTE) {
        Err(e) if matches!(e.raw_os_error(), Some(87 | 50)) => {
            set(FLAG_DELETE | FLAG_IGNORE_READONLY_ATTRIBUTE)
        }
        r => r,
    }
}

/// `--preserve-root` で守るルートか (GNU の `ROOT_DEV_INO_CHECK` の代わり)。名前の上でルートを
/// 指す ([`is_root_name`]) か、正規化した名前に親が無い (ドライブ `C:\`・UNC の共有
/// `\\server\share\` のルート) なら真。
///
/// 名前による判定を先に行う: ネットワークドライブや `subst` のドライブのルート (`Z:\`) は
/// `canonicalize` で `\\?\UNC\srv\share\dir`・`\\?\C:\work` のような親を持つ名前になるため、
/// 正規化した名前だけでは守れない。
pub fn is_root_dir(path: &Path) -> bool {
    is_root_name(path) || std::fs::canonicalize(path).is_ok_and(|c| c.parent().is_none())
}

/// 名前だけで見て、ルートを指すか (安全側に倒す)。ルートから始まり、Win32 と同じく `..` を名前の
/// 上で畳んだ後に通常の要素が残らなければ真 (`\`・`C:\`・`/`・`C:\..\.`・`\x\..`・
/// `C:\nonexist\..` など)。Win32 は最後の要素の末尾の `.`・空白を取り除くため、`.` と空白だけで
/// できた要素 (`...`・`. `・`.. `) は `..` とみなす (ルートとみなす側に倒す)。
pub fn is_root_name(path: &Path) -> bool {
    if !path.has_root() {
        return false;
    }
    let mut depth = 0usize;
    for c in path.components() {
        match c {
            Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
            Component::ParentDir => depth = depth.saturating_sub(1),
            Component::Normal(name) => {
                let name = name.as_encoded_bytes();
                if name.iter().all(|&b| b == b'.' || b == b' ') {
                    depth = depth.saturating_sub(1);
                } else {
                    depth += 1;
                }
            }
        }
    }
    depth == 0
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
