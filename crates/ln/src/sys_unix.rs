//! ファイルシステムの操作 (Unix)。GNU と同じく、作る先のディレクトリを記述子で開き、
//! その記述子からの相対名で `linkat`・`symlinkat`・`renameat` 等を呼ぶ。

use std::ffi::{c_int, CStr, CString};
use std::io;

use crate::backup::{BackupFs, NameMax};

// 32bit の glibc では、libc クレートの `fstatat`・`readdir` は LFS でない版に結び付き、大きな
// ファイル (2 GiB 以上) や 32bit に収まらない i ノード番号で `EOVERFLOW` になる。GNU と同じく
// 64bit 版を使う (64bit の glibc では同じ関数)
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
use libc::{fstatat as c_fstatat, readdir, stat as stat_t};
#[cfg(all(target_os = "linux", target_env = "gnu"))]
use libc::{fstatat64 as c_fstatat, readdir64 as readdir, stat64 as stat_t};

/// 作る先のディレクトリ (`AT_FDCWD` か、開いた記述子)。
#[derive(Debug)]
pub struct Dir {
    fd: c_int,
}

impl Drop for Dir {
    fn drop(&mut self) {
        if self.fd >= 0 {
            // SAFETY: self.fd はこの構造体が所有する、開いた記述子。
            unsafe { libc::close(self.fd) };
        }
    }
}

fn c_path(name: &[u8]) -> io::Result<CString> {
    CString::new(name).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

/// `name` を NUL で終わる文字列にして `f` を呼ぶ。短い名前はスタックの領域に写し、ファイルごとの
/// 確保を避ける (多数のファイルを扱う場合の速さのため)。
fn with_c<R>(name: &[u8], f: impl FnOnce(&CStr) -> R) -> io::Result<R> {
    const SMALL: usize = 256;
    if name.len() < SMALL {
        let mut buf = [0u8; SMALL];
        buf[..name.len()].copy_from_slice(name);
        let c = CStr::from_bytes_until_nul(&buf).expect("末尾は NUL");
        if c.to_bytes().len() != name.len() {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        Ok(f(c))
    } else {
        Ok(f(&c_path(name)?))
    }
}

fn check(r: c_int) -> io::Result<()> {
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// ディレクトリを検索だけのために開くフラグ (gnulib の `O_PATHSEARCH`)。
#[cfg(any(target_os = "linux", target_os = "android"))]
const O_PATHSEARCH: c_int = libc::O_PATH;
/// macOS 13 以降の `O_SEARCH` (古い macOS で `EINVAL` になれば `O_RDONLY` で開き直す)。
#[cfg(target_vendor = "apple")]
const O_PATHSEARCH: c_int = libc::O_SEARCH;
#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
const O_PATHSEARCH: c_int = libc::O_RDONLY;

/// `openat (dirfd, path, flags)`。macOS で `O_SEARCH` を知らない (`EINVAL`) なら `O_RDONLY` で開き直す。
fn open_dir_fd(dirfd: c_int, path: &CStr, flags: c_int) -> c_int {
    // SAFETY: path は NUL で終わる有効な文字列。
    let fd = unsafe { libc::openat(dirfd, path.as_ptr(), flags) };
    #[cfg(target_vendor = "apple")]
    if fd < 0
        && flags & libc::O_EXEC != 0
        && io::Error::last_os_error().raw_os_error() == Some(libc::EINVAL)
    {
        // SAFETY: 同上。
        return unsafe {
            libc::openat(
                dirfd,
                path.as_ptr(),
                flags & !libc::O_SEARCH | libc::O_RDONLY | libc::O_DIRECTORY,
            )
        };
    }
    fd
}

impl Dir {
    /// 現在のディレクトリ (`AT_FDCWD`)。
    pub fn cwd() -> Dir {
        Dir { fd: libc::AT_FDCWD }
    }

    /// `path` をディレクトリとして開く (`O_PATHSEARCH | O_DIRECTORY`。`follow` が偽なら
    /// `O_NOFOLLOW` も付け、ディレクトリへのシンボリックリンクを開かない)。
    pub fn open(path: &[u8], follow: bool) -> io::Result<Dir> {
        let p = c_path(path)?;
        let flags = O_PATHSEARCH
            | libc::O_DIRECTORY
            | libc::O_CLOEXEC
            | if follow { 0 } else { libc::O_NOFOLLOW };
        let fd = open_dir_fd(libc::AT_FDCWD, &p, flags);
        if fd < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(Dir { fd })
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

fn fstatat(dirfd: c_int, name: &[u8], flags: c_int) -> io::Result<Meta> {
    let mut st = std::mem::MaybeUninit::<stat_t>::uninit();
    with_c(name, |p| {
        // SAFETY: p は NUL で終わる有効な文字列、st は書き込み可能な領域。
        check(unsafe { c_fstatat(dirfd, p.as_ptr(), st.as_mut_ptr(), flags) })
    })??;
    // SAFETY: fstatat が成功したので st は初期化されている。
    let st = unsafe { st.assume_init() };
    #[allow(
        clippy::useless_conversion,
        clippy::unnecessary_cast,
        reason = "型はプラットフォームによって異なる"
    )]
    Ok(Meta {
        dev: st.st_dev as u64,
        ino: st.st_ino as u64,
        nlink: st.st_nlink as u64,
        is_dir: st.st_mode & libc::S_IFMT == libc::S_IFDIR,
    })
}

/// 現在のディレクトリからの `path` の `stat` (`follow` が偽なら `lstat`)。
pub fn stat(path: &[u8], follow: bool) -> io::Result<Meta> {
    fstatat(
        libc::AT_FDCWD,
        path,
        if follow { 0 } else { libc::AT_SYMLINK_NOFOLLOW },
    )
}

/// `dir` からの `name` の `lstat`。
pub fn lstat_at(dir: &Dir, name: &[u8]) -> io::Result<Meta> {
    fstatat(dir.fd, name, libc::AT_SYMLINK_NOFOLLOW)
}

/// `source` (現在のディレクトリから) へのハードリンク `dir`/`name` を作る (`linkat`。`follow` なら
/// `AT_SYMLINK_FOLLOW`)。
pub fn link_at(source: &[u8], dir: &Dir, name: &[u8], follow: bool) -> io::Result<()> {
    let flags = if follow { libc::AT_SYMLINK_FOLLOW } else { 0 };
    with_c(source, |s| {
        with_c(name, |n| {
            // SAFETY: どちらも NUL で終わる有効な文字列。
            check(unsafe { libc::linkat(libc::AT_FDCWD, s.as_ptr(), dir.fd, n.as_ptr(), flags) })
        })
    })??
}

/// 値が `target` のシンボリックリンク `dir`/`name` を作る (`symlinkat`)。
pub fn symlink_at(target: &[u8], dir: &Dir, name: &[u8]) -> io::Result<()> {
    with_c(target, |t| {
        with_c(name, |n| {
            // SAFETY: どちらも NUL で終わる有効な文字列。
            check(unsafe { libc::symlinkat(t.as_ptr(), dir.fd, n.as_ptr()) })
        })
    })??
}

/// `dir` の中で名前を変える (`renameat`)。
pub fn rename_at(dir: &Dir, from: &[u8], to: &[u8]) -> io::Result<()> {
    with_c(from, |f| {
        with_c(to, |t| {
            // SAFETY: どちらも NUL で終わる有効な文字列。
            check(unsafe { libc::renameat(dir.fd, f.as_ptr(), dir.fd, t.as_ptr()) })
        })
    })??
}

/// `dir` の中のファイルを削除する (`unlinkat`)。
pub fn unlink_at(dir: &Dir, name: &[u8]) -> io::Result<()> {
    with_c(name, |n| {
        // SAFETY: n は NUL で終わる有効な文字列。
        check(unsafe { libc::unlinkat(dir.fd, n.as_ptr(), 0) })
    })?
}

/// ディレクトリを unlink できるかもしれないか (gnulib の `cannot_unlink_dir` の否定)。Linux では
/// root でもできない (`UNLINK_CANNOT_UNLINK_DIR`)。それ以外の Unix (macOS) では root ならできるとみなす。
pub fn may_unlink_dir() -> bool {
    // SAFETY: geteuid は常に成功し、副作用も無い。
    !cfg!(any(target_os = "linux", target_os = "android")) && unsafe { libc::geteuid() == 0 }
}

/// エラーの種類 (`errno` のうち、GNU が区別するもの)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Errno {
    Exist,
    NotDir,
    Inval,
    NoEnt,
    MLink,
    /// `EDQUOT`・`ENOSPC`・`EROFS` (リンク先のファイル名を表示しない)。
    NoSpace,
    NameTooLong,
    Other,
}

/// `e` の種類。
pub fn errno(e: &io::Error) -> Errno {
    match e.raw_os_error() {
        Some(libc::EEXIST) => Errno::Exist,
        Some(libc::ENOTDIR) => Errno::NotDir,
        Some(libc::EINVAL) => Errno::Inval,
        Some(libc::ENOENT) => Errno::NoEnt,
        Some(libc::EMLINK) => Errno::MLink,
        Some(libc::EDQUOT | libc::ENOSPC | libc::EROFS) => Errno::NoSpace,
        Some(libc::ENAMETOOLONG) => Errno::NameTooLong,
        _ => Errno::Other,
    }
}

/// `EEXIST` のエラー。
pub fn exist_error() -> io::Error {
    io::Error::from_raw_os_error(libc::EEXIST)
}

/// 相対パスの長さの上限 (`PATH_MAX`。GNU の `relpath` のバッファの大きさ)。
pub const PATH_MAX: Option<usize> = Some(libc::PATH_MAX as usize);

/// バックアップの名前を決めるための、`dir` からの相対名での操作。
pub struct DirFs<'a>(pub &'a Dir);

impl DirFs<'_> {
    fn open(&self, dir: &[u8], flags: c_int) -> Option<c_int> {
        let p = c_path(dir).ok()?;
        let fd = open_dir_fd(self.0.fd, &p, flags | libc::O_CLOEXEC);
        (fd >= 0).then_some(fd)
    }
}

impl BackupFs for DirFs<'_> {
    fn for_each_name(&mut self, dir: &[u8], f: &mut dyn FnMut(&[u8])) {
        let Some(fd) = self.open(dir, libc::O_RDONLY | libc::O_DIRECTORY) else {
            return;
        };
        // SAFETY: fd は開いたディレクトリの記述子。成功すれば DIR が記述子を所有する。
        let dirp = unsafe { libc::fdopendir(fd) };
        if dirp.is_null() {
            // SAFETY: fd は開いた記述子。
            unsafe { libc::close(fd) };
            return;
        }
        loop {
            // SAFETY: dirp は fdopendir が返した有効なストリーム。
            let ent = unsafe { readdir(dirp) };
            if ent.is_null() {
                break;
            }
            // SAFETY: readdir が返した項目の d_name は NUL で終わる。次の readdir まで有効。
            let name = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
            f(name.to_bytes());
        }
        // SAFETY: dirp は有効なストリーム (記述子も閉じる)。
        unsafe { libc::closedir(dirp) };
    }

    fn name_max(&mut self, dir: &[u8]) -> NameMax {
        let Some(fd) = self.open(dir, O_PATHSEARCH | libc::O_DIRECTORY) else {
            return NameMax::Error;
        };
        // SAFETY: errno の位置への書き込みと fpathconf の呼び出し。fd は開いた記述子。
        let (n, err) = unsafe {
            *errno_location() = 0;
            let n = libc::fpathconf(fd, libc::_PC_NAME_MAX);
            let err = *errno_location();
            libc::close(fd);
            (n, err)
        };
        match u64::try_from(n) {
            Ok(n) => NameMax::Limit(n),
            Err(_) if err == 0 => NameMax::Unlimited,
            Err(_) => NameMax::Error,
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
unsafe fn errno_location() -> *mut c_int {
    // SAFETY: 常に有効なスレッドごとの errno の位置を返す。
    unsafe { libc::__errno_location() }
}

#[cfg(target_vendor = "apple")]
unsafe fn errno_location() -> *mut c_int {
    // SAFETY: 常に有効なスレッドごとの errno の位置を返す。
    unsafe { libc::__error() }
}
