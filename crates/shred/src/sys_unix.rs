//! Unix のファイル操作。GNU と同じシステムコールを使う。

use std::ffi::{CString, OsStr};
use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom};
use std::os::fd::{AsRawFd, IntoRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};

use crate::{FileInfo, FileKind};

/// `DEV_BSIZE` (`st_blksize` が使えないときの IO ブロックの大きさ)。
const DEV_BSIZE: i64 = 512;

/// 上書きするファイルを開く (`open (name, O_WRONLY | O_NOCTTY)`)。
pub fn open_write(name: &OsStr) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(name)
}

/// `-f`: 所有者だけが書けるモード (`chmod (name, S_IWUSR)`) にする。
pub fn make_writable(name: &OsStr) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(name, std::fs::Permissions::from_mode(0o200))
}

/// 開けなかった理由が、`-f` で権限を変えてやり直す対象 (`EACCES`) か。
pub fn is_access_denied(err: &io::Error) -> bool {
    err.raw_os_error() == Some(libc::EACCES)
}

/// `fstat` の結果。
pub fn file_info(file: &File) -> io::Result<FileInfo> {
    let meta = file.metadata()?;
    let ft = meta.file_type();
    let kind = if ft.is_file() {
        FileKind::Regular
    } else if ft.is_char_device() {
        // SAFETY: 有効な記述子を渡すだけ。
        if unsafe { libc::isatty(file.as_raw_fd()) } == 1 {
            FileKind::Tty
        } else {
            FileKind::Char
        }
    } else if ft.is_fifo() {
        FileKind::Fifo
    } else if ft.is_socket() {
        FileKind::Socket
    } else {
        FileKind::Other
    };
    let b = meta.blksize();
    let blksize = if 0 < b && b <= (usize::MAX / 8 + 1) as u64 {
        b as i64
    } else {
        DEV_BSIZE
    };
    Ok(FileInfo {
        kind,
        // off_t の値を符号無しで受け取っているので、ビットをそのまま戻す
        size: meta.size() as i64,
        blksize,
    })
}

/// 標準出力 (`-`) の `fcntl (fd, F_GETFL)` が `O_APPEND` を含むか。
pub fn is_append(file: &File) -> io::Result<bool> {
    // SAFETY: 有効な記述子を渡すだけ。
    let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(flags & libc::O_APPEND != 0)
}

/// GNU の `direct_mode`: 直接 I/O (`O_DIRECT`) を有効・無効にする (できなければ何もしない)。
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn direct_mode(file: &File, enable: bool) {
    let fd = file.as_raw_fd();
    // SAFETY: 有効な記述子のフラグを読み書きするだけ。
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if 0 < flags {
            let new = if enable {
                flags | libc::O_DIRECT
            } else {
                flags & !libc::O_DIRECT
            };
            if new != flags {
                libc::fcntl(fd, libc::F_SETFL, new);
            }
        }
    }
}

/// `O_DIRECT` の無い OS (macOS 等) では何もしない (GNU も同じ)。
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub fn direct_mode(_file: &File, _enable: bool) {}

/// GNU の `dorewind`: 先頭へ戻す。Linux の文字デバイスは先にテープの巻き戻し (`MTREW`) を試す。
pub fn rewind(file: &File, kind: FileKind) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    if kind == FileKind::Char {
        /// `struct mtop`。
        #[repr(C)]
        struct MtOp {
            mt_op: libc::c_short,
            mt_count: libc::c_int,
        }
        /// `_IOW ('m', 1, struct mtop)` (x86・ARM の Linux の値)。
        const MTIOCTOP: libc::c_ulong = 0x4008_6d01;
        /// `MTREW`。
        const MTREW: libc::c_short = 6;
        let op = MtOp {
            mt_op: MTREW,
            mt_count: 1,
        };
        // SAFETY: `op` は呼び出しの間有効な `struct mtop`。テープ以外では失敗するだけ。
        if unsafe { libc::ioctl(file.as_raw_fd(), MTIOCTOP as _, &op) } == 0 {
            return Ok(());
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = kind;
    let mut f = file;
    match f.seek(SeekFrom::Start(0))? {
        0 => Ok(()),
        _ => Err(io::Error::from_raw_os_error(libc::EINVAL)),
    }
}

/// `lseek (fd, 0, SEEK_END)`。
pub fn seek_end(file: &File) -> io::Result<i64> {
    let mut f = file;
    f.seek(SeekFrom::End(0)).map(|n| n as i64)
}

/// `lseek (fd, offset, SEEK_SET)`。
pub fn seek_to(file: &File, offset: u64) -> io::Result<()> {
    let mut f = file;
    f.seek(SeekFrom::Start(offset)).map(drop)
}

/// `write` を 1 回行う (EINTR は GNU と同じくエラーとして扱わず再試行する)。
pub fn write(file: &File, buf: &[u8]) -> io::Result<usize> {
    loop {
        // SAFETY: `buf` は呼び出しの間有効な `buf.len()` バイトの領域。
        let n = unsafe { libc::write(file.as_raw_fd(), buf.as_ptr().cast(), buf.len()) };
        if n >= 0 {
            return Ok(n as usize);
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// 書き込みの失敗が `ENOSPC` (デバイスの末尾) か。
pub fn is_no_space(err: &io::Error) -> bool {
    err.raw_os_error() == Some(libc::ENOSPC)
}

/// 書き込みの失敗が `EINVAL` (直接 I/O で扱えない大きさ) か。
pub fn is_invalid(err: &io::Error) -> bool {
    err.raw_os_error() == Some(libc::EINVAL)
}

/// 書き込みの失敗が `EIO` (不良セクタ) か。
pub fn is_io_error(err: &io::Error) -> bool {
    err.raw_os_error() == Some(libc::EIO)
}

/// GNU の `ignorable_sync_errno`。
fn ignorable_sync_error(err: &io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        Some(libc::EINVAL | libc::EBADF | libc::EISDIR)
    )
}

fn check(r: libc::c_int) -> io::Result<()> {
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// GNU の `dosync`: データを記憶装置へ送る。失敗したら関数名 (`fdatasync`・`fsync`) と
/// エラーを返す。同期できない種類のファイルは `sync ()` で代える。
///
/// macOS には `fdatasync` が無く、`fsync` は装置のキャッシュまでは送らないので、先に
/// `F_FULLFSYNC` を試す (GNU は `fsync` だけ)。
pub fn sync(file: &File) -> Result<(), (&'static str, io::Error)> {
    let fd = file.as_raw_fd();
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // SAFETY: 有効な記述子を渡すだけ。
        match check(unsafe { libc::fdatasync(fd) }) {
            Ok(()) => return Ok(()),
            Err(e) if !ignorable_sync_error(&e) => return Err(("fdatasync", e)),
            Err(_) => {}
        }
    }
    #[cfg(target_vendor = "apple")]
    {
        // SAFETY: 有効な記述子を渡すだけ。
        if unsafe { libc::fcntl(fd, libc::F_FULLFSYNC) } == 0 {
            return Ok(());
        }
    }
    // SAFETY: 有効な記述子を渡すだけ。
    match check(unsafe { libc::fsync(fd) }) {
        Ok(()) => Ok(()),
        Err(e) if !ignorable_sync_error(&e) => Err(("fsync", e)),
        Err(_) => {
            // SAFETY: 引数の無いシステムコール。
            unsafe { libc::sync() };
            Ok(())
        }
    }
}

/// ファイルを閉じ、`close` のエラーを返す。
pub fn close(file: File) -> io::Result<()> {
    let fd = file.into_raw_fd();
    // SAFETY: `into_raw_fd` で所有権を受け取った記述子を一度だけ閉じる。
    check(unsafe { libc::close(fd) })
}

/// 名前を変える。`new` が既にあれば `AlreadyExists` で失敗する (gnulib の
/// `renameatu (..., RENAME_NOREPLACE)`)。
pub fn rename_noreplace(old: &OsStr, new: &OsStr) -> io::Result<()> {
    let c_old = cstring(old)?;
    let c_new = cstring(new)?;
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: 2 つの NUL 終端の文字列を渡すだけ。
        let r = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                c_old.as_ptr(),
                libc::AT_FDCWD,
                c_new.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        match check(r) {
            Ok(()) => return Ok(()),
            Err(e)
                if !matches!(
                    e.raw_os_error(),
                    Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)
                ) =>
            {
                return Err(e)
            }
            Err(_) => {}
        }
    }
    // renameat2 が使えなければ、gnulib と同じく先に lstat で確かめてから rename する
    match std::fs::symlink_metadata(new) {
        Ok(_) => return Err(io::Error::from_raw_os_error(libc::EEXIST)),
        Err(e) if e.raw_os_error() == Some(libc::EOVERFLOW) => {
            return Err(io::Error::from_raw_os_error(libc::EEXIST))
        }
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        Err(_) => {}
    }
    // SAFETY: 2 つの NUL 終端の文字列を渡すだけ。
    check(unsafe { libc::rename(c_old.as_ptr(), c_new.as_ptr()) })
}

fn cstring(s: &OsStr) -> io::Result<CString> {
    CString::new(s.as_bytes()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

/// `--remove=wipesync` で同期するためにディレクトリを開く
/// (`open (dir, O_RDONLY | O_DIRECTORY | O_NOCTTY | O_NONBLOCK)`)。開けなければ `None`。
pub fn open_dir(dir: &OsStr) -> Option<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOCTTY | libc::O_NONBLOCK)
        .open(dir)
        .ok()
}

/// OS の乱数で `buf` を埋める (gnulib の `get_nonce`)。
pub fn os_random(buf: &mut [u8]) -> io::Result<()> {
    let mut filled = 0;
    while filled < buf.len() {
        let rest = &mut buf[filled..];
        #[cfg(any(target_os = "linux", target_os = "android"))]
        // SAFETY: `rest` は書き込み可能な `rest.len()` バイトの領域。
        let r = unsafe { libc::getrandom(rest.as_mut_ptr().cast(), rest.len(), 0) };
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let r = {
            // getentropy は 1 回に 256 バイトまで
            let n = rest.len().min(256);
            // SAFETY: `rest` は書き込み可能な `n` バイト以上の領域。
            match unsafe { libc::getentropy(rest.as_mut_ptr().cast(), n) } {
                0 => n as isize,
                r => r as isize,
            }
        };
        if r >= 0 {
            filled += r as usize;
        } else {
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }
    Ok(())
}
