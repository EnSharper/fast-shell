//! Unix でのファイル操作。GNU と同じシステムコール (`open`・`dup2`・`futimens`・`utimensat`・
//! `close`) を同じ順で使う。

use std::ffi::{CString, OsStr};
use std::io;
use std::os::unix::ffi::OsStrExt;

use crate::Time;
use fsh_common::datetime::Timespec;

/// GNU の `fd_reopen (STDIN_FILENO, ...)` で開いたファイル (fd 0)。
pub struct Opened(());

/// `name` を NUL で終わる文字列にして `f` に渡す。短い名前はスタックの領域を使う
/// (ファイルごとのメモリの確保を避ける)。
fn with_cstr<T>(name: &OsStr, f: impl FnOnce(*const libc::c_char) -> T) -> io::Result<T> {
    let bytes = name.as_bytes();
    // 引数に NUL は含まれないが、念のため C と同じく無いファイルとして扱う
    if bytes.contains(&0) {
        return Err(io::Error::from_raw_os_error(libc::ENOENT));
    }
    let mut buf = [0u8; 512];
    if bytes.len() < buf.len() {
        buf[..bytes.len()].copy_from_slice(bytes);
        Ok(f(buf.as_ptr().cast()))
    } else {
        let c = CString::new(bytes).map_err(|_| io::Error::from_raw_os_error(libc::ENOENT))?;
        Ok(f(c.as_ptr()))
    }
}

fn last_error() -> io::Error {
    io::Error::last_os_error()
}

/// `fd_reopen (STDIN_FILENO, name, O_WRONLY | O_CREAT | O_NONBLOCK | O_NOCTTY, 0666)`。
///
/// GNU と同じく fd 0 (標準入力) に開き直す。`/dev/stdin` などを 2 回指定したときの結果も
/// GNU と同じになる。
pub fn open(name: &OsStr) -> io::Result<Opened> {
    // 32bit の glibc では LFS の版 (open64) を使う (大きいファイルで EOVERFLOW にならないように)
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    use libc::open;
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    use libc::open64 as open;
    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_NONBLOCK | libc::O_NOCTTY;
    // SAFETY: path は NUL で終わる文字列。可変長引数のモードは C の昇格後の型 (unsigned int) で渡す。
    let fd = with_cstr(name, |path| unsafe {
        open(path, flags, 0o666 as libc::c_uint)
    })?;
    if fd < 0 {
        return Err(last_error());
    }
    if fd != libc::STDIN_FILENO {
        // SAFETY: fd は直前に開いた記述子。このプログラムは fd 0 を所有する値 (`File` 等) を
        // 作らない (標準入力を読まず、起動時に stdfds が埋めた /dev/null も main で閉じ直している)
        // ので、fd 0 を置き換えても他の値の前提を壊さない。
        let fd2 = unsafe { libc::dup2(fd, libc::STDIN_FILENO) };
        // dup2 の errno は close で上書きされる前に取っておく
        let err = last_error();
        // SAFETY: fd は直前に開いた記述子で、ここで一度だけ閉じる。
        unsafe { libc::close(fd) };
        if fd2 < 0 {
            return Err(err);
        }
    }
    Ok(Opened(()))
}

/// 開いたファイル (fd 0) を閉じる。
pub fn close(_opened: Opened) -> io::Result<()> {
    // SAFETY: fd 0 は `open` で開き直したもので、ここで一度だけ閉じる。
    if unsafe { libc::close(libc::STDIN_FILENO) } == 0 {
        Ok(())
    } else {
        Err(last_error())
    }
}

/// `Time` を `struct timespec` にする。`time_t` に収まらなければ `EOVERFLOW`。
#[allow(
    clippy::useless_conversion,
    reason = "time_t・tv_nsec の幅がターゲットによって異なる"
)]
fn to_c(t: Time) -> io::Result<libc::timespec> {
    // SAFETY: timespec は整数だけなので、0 で埋めた値は有効。
    let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
    match t {
        Time::Now => ts.tv_nsec = libc::UTIME_NOW,
        Time::Omit => ts.tv_nsec = libc::UTIME_OMIT,
        Time::At(Timespec { sec, nsec }) => {
            ts.tv_sec = sec
                .try_into()
                .map_err(|_| io::Error::from_raw_os_error(libc::EOVERFLOW))?;
            ts.tv_nsec = nsec.into();
        }
    }
    Ok(ts)
}

fn to_c_times(times: Option<[Time; 2]>) -> io::Result<Option<[libc::timespec; 2]>> {
    match times {
        None => Ok(None),
        Some([a, m]) => Ok(Some([to_c(a)?, to_c(m)?])),
    }
}

fn ptr(ts: &Option<[libc::timespec; 2]>) -> *const libc::timespec {
    match ts {
        Some(t) => t.as_ptr(),
        None => std::ptr::null(),
    }
}

/// `futimens (fd, times)`。`times` が `None` なら両方を今の時刻にする (NULL を渡す)。
fn futimens(fd: libc::c_int, times: Option<[Time; 2]>) -> io::Result<()> {
    let ts = to_c_times(times)?;
    // SAFETY: ptr(&ts) は NULL か、2 要素の timespec を指す。
    if unsafe { libc::futimens(fd, ptr(&ts)) } == 0 {
        Ok(())
    } else {
        Err(last_error())
    }
}

/// 開いたファイルの時刻を変える。
pub fn set_times_opened(_opened: &Opened, times: Option<[Time; 2]>) -> io::Result<()> {
    futimens(libc::STDIN_FILENO, times)
}

/// 標準出力のファイルの時刻を変える (`-`)。
pub fn set_times_stdout(times: Option<[Time; 2]>) -> io::Result<()> {
    // 起動時に閉じていた標準出力は main で閉じ直しているので、GNU と同じく EBADF になる
    futimens(libc::STDOUT_FILENO, times)
}

/// `utimensat (AT_FDCWD, name, times, no_dereference ? AT_SYMLINK_NOFOLLOW : 0)`。
pub fn set_times_path(
    name: &OsStr,
    times: Option<[Time; 2]>,
    no_dereference: bool,
) -> io::Result<()> {
    let ts = to_c_times(times)?;
    let flag = if no_dereference {
        libc::AT_SYMLINK_NOFOLLOW
    } else {
        0
    };
    // SAFETY: path は NUL で終わる文字列、ptr(&ts) は NULL か 2 要素の timespec を指す。
    let r = with_cstr(name, |path| unsafe {
        libc::utimensat(libc::AT_FDCWD, path, ptr(&ts), flag)
    })?;
    if r == 0 {
        Ok(())
    } else {
        Err(last_error())
    }
}

/// 開けなかった理由がディレクトリだからか (GNU の `EISDIR`、または `EINVAL` でディレクトリ)。
pub fn open_error_is_dir(e: &io::Error, name: &OsStr) -> bool {
    match e.raw_os_error() {
        Some(libc::EISDIR) => true,
        Some(libc::EINVAL) => std::fs::metadata(name).is_ok_and(|m| m.is_dir()),
        _ => false,
    }
}

/// `-c` で無いファイルを黙って飛ばすか (`ENOENT`)。
pub fn is_enoent(e: &io::Error) -> bool {
    e.raw_os_error() == Some(libc::ENOENT)
}

/// 標準出力が閉じているか (`EBADF`)。
pub fn is_ebadf(e: &io::Error) -> bool {
    e.raw_os_error() == Some(libc::EBADF)
}

/// `-r` のファイルのアクセス時刻と更新時刻 (`-h` なら `lstat`)。
#[allow(
    clippy::useless_conversion,
    reason = "st_atime_nsec の幅がターゲットによって異なる"
)]
pub fn reference_times(name: &OsStr, no_dereference: bool) -> io::Result<[Timespec; 2]> {
    use std::os::unix::fs::MetadataExt;
    let meta = if no_dereference {
        std::fs::symlink_metadata(name)?
    } else {
        std::fs::metadata(name)?
    };
    // 32 ビットの time_t に収まらない時刻は、GNU (stat の EOVERFLOW) と同じく参照の失敗とする
    let range = fsh_common::datetime::TIME_T_MIN..=fsh_common::datetime::TIME_T_MAX;
    if !range.contains(&meta.atime()) || !range.contains(&meta.mtime()) {
        return Err(io::Error::from_raw_os_error(libc::EOVERFLOW));
    }
    // ナノ秒は 0〜999999999
    Ok([
        Timespec {
            sec: meta.atime(),
            nsec: meta.atime_nsec() as i32,
        },
        Timespec {
            sec: meta.mtime(),
            nsec: meta.mtime_nsec() as i32,
        },
    ])
}
