//! 1 つのファイルへの操作 (Unix)。
//!
//! 走査 ([`fsh_common::fts`]) が渡すディレクトリの記述子からの相対名で、GNU の remove.c と同じ
//! システムコール (`fstatat (AT_SYMLINK_NOFOLLOW)`・`faccessat (W_OK, AT_EACCESS)`・
//! `openat (O_DIRECTORY | O_NOFOLLOW)` と `readdir`・`unlinkat`) を呼ぶ。

use std::ffi::CStr;
use std::io;

use fsh_common::fts::{self, Entry};

use crate::{DirStatus, EntryOps, FileInfo};

impl EntryOps for Entry<'_> {
    fn lstat(&self) -> io::Result<FileInfo> {
        fts::lstat_at(self.dir_fd(), self.name()).map(|st| FileInfo {
            mode: st.mode(),
            size: st.size(),
        })
    }

    fn access_write(&self) -> io::Result<bool> {
        // SAFETY: name は NUL で終わる有効な文字列。
        let r = unsafe {
            libc::faccessat(
                self.dir_fd(),
                self.name().as_ptr(),
                libc::W_OK,
                libc::AT_EACCESS,
            )
        };
        if r == 0 {
            return Ok(true);
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EACCES) {
            Ok(false)
        } else {
            Err(e)
        }
    }

    fn dir_status(&self) -> DirStatus {
        directory_status(self.dir_fd(), self.name())
    }

    fn remove(&self, is_dir: bool) -> io::Result<()> {
        let flag = if is_dir { libc::AT_REMOVEDIR } else { 0 };
        // SAFETY: name は NUL で終わる有効な文字列。
        if unsafe { libc::unlinkat(self.dir_fd(), self.name().as_ptr(), flag) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        // 古いカーネルは存在しないファイルでも EROFS を返すため、無いなら ENOENT にする (GNU と同じ)
        if e.raw_os_error() == Some(libc::EROFS) {
            if let Err(se) = fts::lstat_at(self.dir_fd(), self.name()) {
                if se.raw_os_error() == Some(libc::ENOENT) {
                    return Err(se);
                }
            }
        }
        Err(e)
    }
}

/// GNU の `directory_status`: `dir_fd` からの相対名 `name` のディレクトリが空か。
fn directory_status(dir_fd: libc::c_int, name: &CStr) -> DirStatus {
    // 32bit の glibc では LFS でない `readdir` が i-node 番号の大きい項目で EOVERFLOW になるため、
    // GNU と同じく 64bit 版を使う (rmdir の sys.rs と同じ)
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    use libc::{openat, readdir};
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    use libc::{openat64 as openat, readdir64 as readdir};

    let flags =
        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOCTTY | libc::O_NOFOLLOW | libc::O_NONBLOCK;
    // SAFETY: name は NUL で終わる有効な文字列。
    let fd = unsafe { openat(dir_fd, name.as_ptr(), flags) };
    if fd < 0 {
        return DirStatus::Error(io::Error::last_os_error());
    }
    // SAFETY: fd は上で開いた有効なディレクトリの記述子。成功すれば dirp が所有する。
    let dirp = unsafe { libc::fdopendir(fd) };
    if dirp.is_null() {
        let e = io::Error::last_os_error();
        // SAFETY: fdopendir が失敗したので fd はまだこちらが所有している。
        unsafe { libc::close(fd) };
        return DirStatus::Error(e);
    }
    let status = loop {
        set_errno(0);
        // SAFETY: dirp は closedir するまで有効な DIR。
        let ent = unsafe { readdir(dirp) };
        if ent.is_null() {
            let e = io::Error::last_os_error();
            break match e.raw_os_error() {
                Some(0) | None => DirStatus::Empty,
                Some(_) => DirStatus::Error(e),
            };
        }
        // SAFETY: readdir が返した項目は次の readdir・closedir まで有効で、d_name は NUL で終わる。
        let name = unsafe { CStr::from_ptr((&raw const (*ent).d_name).cast()) }.to_bytes();
        if name != b"." && name != b".." {
            break DirStatus::NonEmpty;
        }
    };
    // SAFETY: dirp は有効で、この後は使わない (fd も一緒に閉じる)。
    unsafe { libc::closedir(dirp) };
    status
}

/// `errno` を設定する (`readdir` の終わりとエラーを区別するため)。
fn set_errno(v: libc::c_int) {
    #[cfg(target_vendor = "apple")]
    // SAFETY: __error はスレッドの errno の位置を返す。
    unsafe {
        *libc::__error() = v;
    }
    #[cfg(not(target_vendor = "apple"))]
    // SAFETY: __errno_location はスレッドの errno の位置を返す。
    unsafe {
        *libc::__errno_location() = v;
    }
}

/// GNU の `can_write_any_file`: 実効ユーザーが root ならどのファイルにも書き込めるとみなす。
pub fn can_write_any_file() -> bool {
    // SAFETY: geteuid は常に成功する。
    unsafe { libc::geteuid() == 0 }
}

/// `--preserve-root=all` で比べる、`name` (コマンドラインの名前に `/..` を続けたもの) の
/// デバイス番号 (`lstat`)。
pub fn lstat_dev(name: &[u8]) -> io::Result<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(fsh_common::osstr::from_bytes(name)).map(|m| m.dev())
}

/// エラー番号の分類 (GNU の remove.c が `errno` と比べるもの)。
pub mod errno {
    use std::io;

    fn is(e: &io::Error, codes: &[i32]) -> bool {
        e.raw_os_error().is_some_and(|c| codes.contains(&c))
    }

    /// GNU の `nonexistent_file_errno`: ファイルが確かに存在しないことを表すエラーか。
    pub fn nonexistent(e: &io::Error) -> bool {
        is(
            e,
            &[libc::EILSEQ, libc::EINVAL, libc::ENOENT, libc::ENOTDIR],
        )
    }

    /// 読めないディレクトリの削除の失敗で、走査のエラーに置き換えるもの。
    pub fn replace_for_unreadable(e: &io::Error) -> bool {
        is(
            e,
            &[libc::ENOTEMPTY, libc::EISDIR, libc::ENOTDIR, libc::EEXIST],
        )
    }

    /// EACCES か。
    pub fn is_eacces(e: &io::Error) -> bool {
        is(e, &[libc::EACCES])
    }

    /// EISDIR。
    pub fn eisdir() -> io::Error {
        io::Error::from_raw_os_error(libc::EISDIR)
    }

    /// ENOTEMPTY。
    pub fn enotempty() -> io::Error {
        io::Error::from_raw_os_error(libc::ENOTEMPTY)
    }
}
