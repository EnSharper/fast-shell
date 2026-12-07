//! ファイルシステムの操作 (Unix)。GNU と同じく、作る先のディレクトリを記述子で開き、その記述子
//! からの相対名で `*at` のシステムコールを呼ぶ。コピー元の名前は現在のディレクトリからの名前。
//!
//! 32bit の glibc では、libc クレートの `stat`・`lseek` 等は LFS でない版に結び付き、大きな
//! ファイル (2 GiB 以上) や 32bit に収まらない i ノード番号で `EOVERFLOW` になる。GNU と同じく
//! 64bit 版を使う (64bit の glibc では同じ関数)。

#![allow(
    clippy::useless_conversion,
    clippy::unnecessary_cast,
    reason = "libc の型はプラットフォームによって異なる"
)]

use std::ffi::{c_int, CStr, CString};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub(crate) use libc::{
    fstat as c_fstat, fstatat as c_fstatat, ftruncate as c_ftruncate, lseek as c_lseek, off_t,
    openat as c_openat, stat as stat_t,
};
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub(crate) use libc::{
    fstat64 as c_fstat, fstatat64 as c_fstatat, ftruncate64 as c_ftruncate, lseek64 as c_lseek,
    off64_t as off_t, openat64 as c_openat, stat64 as stat_t,
};

pub use libc::{
    EACCES, EBADF, EDQUOT, EEXIST, EINTR, EINVAL, EIO, EISDIR, ELOOP, EMLINK, ENODATA, ENOENT,
    ENOMEM, ENOSPC, ENOSYS, ENOTDIR, ENOTEMPTY, ENOTSUP, ENOTTY, ENXIO, EOPNOTSUPP, EPERM, ETXTBSY,
    EXDEV,
};

/// `errno` の値 (`e` が OS のエラーでなければ 0)。
pub fn errno(e: &io::Error) -> i32 {
    e.raw_os_error().unwrap_or(0)
}

/// `errno` の値からエラーを作る。
pub fn from_errno(code: i32) -> io::Error {
    io::Error::from_raw_os_error(code)
}

/// gnulib の `is_ENOTSUP`。
pub fn is_enotsup(code: i32) -> bool {
    code == ENOTSUP || code == EOPNOTSUPP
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

/// ディレクトリを検索だけのために開くフラグ (gnulib の `O_PATHSEARCH`)。
#[cfg(any(target_os = "linux", target_os = "android"))]
const O_PATHSEARCH: c_int = libc::O_PATH;
#[cfg(not(any(target_os = "linux", target_os = "android")))]
const O_PATHSEARCH: c_int = libc::O_RDONLY;

impl Dir {
    /// 現在のディレクトリ (`AT_FDCWD`)。
    pub fn cwd() -> Dir {
        Dir { fd: libc::AT_FDCWD }
    }

    /// 現在のディレクトリか。
    pub fn is_cwd(&self) -> bool {
        self.fd == libc::AT_FDCWD
    }

    /// gnulib の `target_directory_operand`: `file` をディレクトリとして開く。現在のディレクトリを
    /// 指す名前 (`.`・`./.` 等) なら開かずに現在のディレクトリとする。
    pub fn target_directory_operand(file: &[u8]) -> io::Result<Dir> {
        if must_be_working_directory(file) {
            return Ok(Dir::cwd());
        }
        let p = c_path(file)?;
        let flags = O_PATHSEARCH | libc::O_DIRECTORY | libc::O_CLOEXEC;
        // SAFETY: p は NUL で終わる有効な文字列。
        let fd = unsafe { libc::open(p.as_ptr(), flags) };
        if fd < 0 {
            let e = io::Error::last_os_error();
            // O_PATH の無いプラットフォームでは、権限の無いディレクトリ以外のファイルは
            // EACCES になりうる。ENOTDIR を優先する
            if O_PATHSEARCH == libc::O_RDONLY && errno(&e) == EACCES {
                if let Ok(st) = stat(file, true) {
                    if !fsh_common::filemode::s_isdir(st.mode) {
                        return Err(from_errno(ENOTDIR));
                    }
                }
            }
            return Err(e);
        }
        Ok(Dir { fd })
    }

    /// バックアップの名前を決めるための、このディレクトリからの相対名での操作。
    pub fn backup_fs(&self) -> fsh_common::backup::DirFs<'_> {
        let fd = (self.fd != libc::AT_FDCWD).then(|| {
            // SAFETY: self.fd はこの構造体が所有する開いた記述子で、借用の間は閉じない。
            unsafe { std::os::fd::BorrowedFd::borrow_raw(self.fd) }
        });
        fsh_common::backup::DirFs::new(fd)
    }
}

/// `O_PATH` が無く、`target_directory_operand` が `EACCES` でディレクトリを開けない場合がある
/// (gnulib の `O_PATHSEARCH == O_SEARCH`)。
pub const OPEN_DIR_MAY_EACCES: bool = O_PATHSEARCH == libc::O_RDONLY;

/// gnulib の `must_be_working_directory`。
fn must_be_working_directory(f: &[u8]) -> bool {
    let mut i = 0;
    while f.get(i) == Some(&b'.') {
        i += 1;
        match f.get(i) {
            None => return true,
            Some(b'/') => {}
            Some(_) => return false,
        }
        while f.get(i) == Some(&b'/') {
            i += 1;
        }
        if i == f.len() {
            return true;
        }
    }
    false
}

/// 時刻 (秒とナノ秒)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Timespec {
    pub sec: i64,
    pub nsec: i64,
}

/// `stat` の結果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stat {
    pub dev: u64,
    pub ino: u64,
    pub mode: u32,
    pub nlink: u64,
    pub uid: u32,
    pub gid: u32,
    pub rdev: u64,
    pub size: i64,
    pub blocks: i64,
    pub blksize: i64,
    pub atime: Timespec,
    pub mtime: Timespec,
}

impl Stat {
    /// 同じファイルか (`SAME_INODE`)。
    pub fn same_inode(&self, other: &Stat) -> bool {
        self.dev == other.dev && self.ino == other.ino
    }
}

fn to_stat(st: &stat_t) -> Stat {
    #[cfg(target_vendor = "apple")]
    let (atime, mtime) = (
        Timespec {
            sec: st.st_atime as i64,
            nsec: st.st_atime_nsec as i64,
        },
        Timespec {
            sec: st.st_mtime as i64,
            nsec: st.st_mtime_nsec as i64,
        },
    );
    #[cfg(not(target_vendor = "apple"))]
    let (atime, mtime) = (
        Timespec {
            sec: st.st_atime as i64,
            nsec: st.st_atime_nsec as i64,
        },
        Timespec {
            sec: st.st_mtime as i64,
            nsec: st.st_mtime_nsec as i64,
        },
    );
    Stat {
        dev: st.st_dev as u64,
        ino: st.st_ino as u64,
        mode: st.st_mode as u32,
        nlink: st.st_nlink as u64,
        uid: st.st_uid as u32,
        gid: st.st_gid as u32,
        rdev: st.st_rdev as u64,
        size: st.st_size as i64,
        blocks: st.st_blocks as i64,
        blksize: st.st_blksize as i64,
        atime,
        mtime,
    }
}

fn fstatat_raw(dirfd: c_int, name: &[u8], flags: c_int) -> io::Result<Stat> {
    let mut st = std::mem::MaybeUninit::<stat_t>::uninit();
    with_c(name, |p| {
        // SAFETY: p は NUL で終わる有効な文字列、st は書き込み可能な領域。
        check(unsafe { c_fstatat(dirfd, p.as_ptr(), st.as_mut_ptr(), flags) })
    })??;
    // SAFETY: fstatat が成功したので st は初期化されている。
    Ok(to_stat(unsafe { &st.assume_init() }))
}

/// `dir` からの `name` の `stat` (`follow` が偽なら `lstat`)。
pub fn fstatat(dir: &Dir, name: &[u8], follow: bool) -> io::Result<Stat> {
    let flags = if follow { 0 } else { libc::AT_SYMLINK_NOFOLLOW };
    fstatat_raw(dir.fd, name, flags)
}

/// 現在のディレクトリからの `name` の `stat` (`follow` が偽なら `lstat`)。
pub fn stat(name: &[u8], follow: bool) -> io::Result<Stat> {
    fstatat(&Dir::cwd(), name, follow)
}

/// 開いたファイルの `fstat`。
pub fn fstat(f: &File) -> io::Result<Stat> {
    let mut st = std::mem::MaybeUninit::<stat_t>::uninit();
    // SAFETY: f は開いた記述子、st は書き込み可能な領域。
    check(unsafe { c_fstat(f.as_raw_fd(), st.as_mut_ptr()) })?;
    // SAFETY: fstat が成功したので st は初期化されている。
    Ok(to_stat(unsafe { &st.assume_init() }))
}

pub fn mkdirat(dir: &Dir, name: &[u8], mode: u32) -> io::Result<()> {
    with_c(name, |p| {
        // SAFETY: p は NUL で終わる有効な文字列。
        check(unsafe { libc::mkdirat(dir.fd, p.as_ptr(), mode as libc::mode_t) })
    })?
}

pub fn mknodat(dir: &Dir, name: &[u8], mode: u32, rdev: u64) -> io::Result<()> {
    with_c(name, |p| {
        // SAFETY: p は NUL で終わる有効な文字列。
        check(unsafe {
            libc::mknodat(
                dir.fd,
                p.as_ptr(),
                mode as libc::mode_t,
                rdev as libc::dev_t,
            )
        })
    })?
}

pub fn mkfifoat(dir: &Dir, name: &[u8], mode: u32) -> io::Result<()> {
    with_c(name, |p| {
        // SAFETY: p は NUL で終わる有効な文字列。
        check(unsafe { libc::mkfifoat(dir.fd, p.as_ptr(), mode as libc::mode_t) })
    })?
}

pub fn symlinkat(target: &[u8], dir: &Dir, name: &[u8]) -> io::Result<()> {
    with_c(target, |t| {
        with_c(name, |n| {
            // SAFETY: どちらも NUL で終わる有効な文字列。
            check(unsafe { libc::symlinkat(t.as_ptr(), dir.fd, n.as_ptr()) })
        })
    })??
}

/// `linkat (sdir, sname, ddir, dname, follow ? AT_SYMLINK_FOLLOW : 0)`。
pub fn linkat(sdir: &Dir, sname: &[u8], ddir: &Dir, dname: &[u8], follow: bool) -> io::Result<()> {
    let flags = if follow { libc::AT_SYMLINK_FOLLOW } else { 0 };
    with_c(sname, |s| {
        with_c(dname, |d| {
            // SAFETY: どちらも NUL で終わる有効な文字列。
            check(unsafe { libc::linkat(sdir.fd, s.as_ptr(), ddir.fd, d.as_ptr(), flags) })
        })
    })??
}

/// `unlinkat` (`rmdir` なら `AT_REMOVEDIR`)。
pub fn unlinkat(dir: &Dir, name: &[u8], rmdir: bool) -> io::Result<()> {
    let flags = if rmdir { libc::AT_REMOVEDIR } else { 0 };
    with_c(name, |p| {
        // SAFETY: p は NUL で終わる有効な文字列。
        check(unsafe { libc::unlinkat(dir.fd, p.as_ptr(), flags) })
    })?
}

pub fn renameat(sdir: &Dir, sname: &[u8], ddir: &Dir, dname: &[u8]) -> io::Result<()> {
    with_c(sname, |s| {
        with_c(dname, |d| {
            // SAFETY: どちらも NUL で終わる有効な文字列。
            check(unsafe { libc::renameat(sdir.fd, s.as_ptr(), ddir.fd, d.as_ptr()) })
        })
    })??
}

/// gnulib の `renameatu (..., RENAME_NOREPLACE)`。
pub fn renameat_noreplace(sdir: &Dir, sname: &[u8], ddir: &Dir, dname: &[u8]) -> io::Result<()> {
    let borrow = |d: &Dir| {
        // SAFETY: d.fd は Dir が所有する開いた記述子で、呼び出しの間は閉じない。
        (d.fd != libc::AT_FDCWD).then(|| unsafe { std::os::fd::BorrowedFd::borrow_raw(d.fd) })
    };
    let s = c_path(sname)?;
    let d = c_path(dname)?;
    fsh_common::rename::renameatu(borrow(sdir), &s, borrow(ddir), &d, true)
}

/// シンボリックリンクの値を読む (gnulib の `areadlinkat_with_size`)。
pub fn readlinkat(dir: &Dir, name: &[u8], size_hint: i64) -> io::Result<Vec<u8>> {
    let mut size = usize::try_from(size_hint)
        .ok()
        .filter(|&s| s > 0 && s < 1 << 20)
        .map_or(128, |s| s + 1);
    loop {
        let mut buf = vec![0u8; size];
        let n = with_c(name, |p| {
            // SAFETY: p は NUL で終わる有効な文字列、buf は size バイトの書き込み可能な領域。
            unsafe { libc::readlinkat(dir.fd, p.as_ptr(), buf.as_mut_ptr().cast(), size) }
        })?;
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        let n = n as usize;
        if n < size {
            buf.truncate(n);
            return Ok(buf);
        }
        size *= 2;
    }
}

/// `dir` からの `name` がシンボリックリンクか (GNU の `readlinkat (..., dummy, 1)` の成功)。
pub fn is_symlink_at(dir: &Dir, name: &[u8]) -> bool {
    let mut dummy = [0u8; 1];
    with_c(name, |p| {
        // SAFETY: p は NUL で終わる有効な文字列、dummy は 1 バイトの書き込み可能な領域。
        unsafe { libc::readlinkat(dir.fd, p.as_ptr(), dummy.as_mut_ptr().cast(), 1) >= 0 }
    })
    .unwrap_or(false)
}

/// 変えない ID (C の `(uid_t) -1`)。
pub const NO_ID: u32 = u32::MAX;

/// gnulib の `lchownat` (`fchownat (..., AT_SYMLINK_NOFOLLOW)`)。
pub fn lchownat(dir: &Dir, name: &[u8], uid: u32, gid: u32) -> io::Result<()> {
    with_c(name, |p| {
        // SAFETY: p は NUL で終わる有効な文字列。
        check(unsafe {
            libc::fchownat(
                dir.fd,
                p.as_ptr(),
                uid as libc::uid_t,
                gid as libc::gid_t,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        })
    })?
}

pub fn fchown(f: &File, uid: u32, gid: u32) -> io::Result<()> {
    // SAFETY: f は開いた記述子。
    check(unsafe { libc::fchown(f.as_raw_fd(), uid as libc::uid_t, gid as libc::gid_t) })
}

/// gnulib の `lchmodat` (シンボリックリンクなら変えずに失敗する)。
pub fn lchmodat(dir: &Dir, name: &[u8], mode: u32) -> io::Result<()> {
    let p = c_path(name)?;
    fsh_common::perm::fchmodat_nofollow(dir.fd, &p, mode & 0o7777)
}

pub fn fchmod(f: &File, mode: u32) -> io::Result<()> {
    // SAFETY: f は開いた記述子。
    check(unsafe { libc::fchmod(f.as_raw_fd(), (mode & 0o7777) as libc::mode_t) })
}

/// 名前で `chmod` する (gnulib の `chmod_or_fchmod` の名前の場合。シンボリックリンクは辿る)。
pub fn chmod_name(name: &[u8], mode: u32) -> io::Result<()> {
    with_c(name, |p| {
        // SAFETY: p は NUL で終わる有効な文字列。
        check(unsafe { libc::chmod(p.as_ptr(), (mode & 0o7777) as libc::mode_t) })
    })?
}

fn timespecs(times: Option<[Timespec; 2]>) -> [libc::timespec; 2] {
    match times {
        Some(t) => t.map(|t| libc::timespec {
            tv_sec: t.sec as libc::time_t,
            tv_nsec: t.nsec as _,
        }),
        None => {
            [libc::timespec {
                tv_sec: 0,
                tv_nsec: libc::UTIME_NOW as _,
            }; 2]
        }
    }
}

/// `utimensat` (`times` が `None` なら現在時刻)。
pub fn utimensat(
    dir: &Dir,
    name: &[u8],
    times: Option<[Timespec; 2]>,
    nofollow: bool,
) -> io::Result<()> {
    let ts = timespecs(times);
    let flags = if nofollow {
        libc::AT_SYMLINK_NOFOLLOW
    } else {
        0
    };
    with_c(name, |p| {
        // SAFETY: p は NUL で終わる有効な文字列、ts は 2 要素の配列。
        check(unsafe { libc::utimensat(dir.fd, p.as_ptr(), ts.as_ptr(), flags) })
    })?
}

pub fn futimens(f: &File, times: [Timespec; 2]) -> io::Result<()> {
    let ts = timespecs(Some(times));
    // SAFETY: f は開いた記述子、ts は 2 要素の配列。
    check(unsafe { libc::futimens(f.as_raw_fd(), ts.as_ptr()) })
}

/// `faccessat (dir, name, W_OK, AT_EACCESS) == 0`。
pub fn writable(dir: &Dir, name: &[u8]) -> bool {
    with_c(name, |p| {
        // SAFETY: p は NUL で終わる有効な文字列。
        unsafe { libc::faccessat(dir.fd, p.as_ptr(), libc::W_OK, libc::AT_EACCESS) == 0 }
    })
    .unwrap_or(false)
}

/// gnulib の `can_write_any_file` (root なら真)。
pub fn can_write_any_file() -> bool {
    privileged()
}

/// 所有者を変える権限があるか (GNU の `geteuid () == ROOT_UID`)。
pub fn privileged() -> bool {
    // SAFETY: geteuid は常に成功する。
    unsafe { libc::geteuid() == 0 }
}

/// gnulib の `savedir (name, SAVEDIR_SORT_FASTREAD)`: `.`・`..` を除く項目の名前を i ノード番号の
/// 順に並べて返す。
pub fn savedir(name: &[u8]) -> io::Result<Vec<Vec<u8>>> {
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    use libc::readdir;
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    use libc::readdir64 as readdir;

    let p = c_path(name)?;
    // SAFETY: p は NUL で終わる有効な文字列。
    let dirp = unsafe { libc::opendir(p.as_ptr()) };
    if dirp.is_null() {
        return Err(io::Error::last_os_error());
    }
    let mut entries: Vec<(u64, Vec<u8>)> = Vec::new();
    let result = loop {
        fsh_common::errno::set_errno(0);
        // SAFETY: dirp は opendir が返した有効なストリーム。
        let dp = unsafe { readdir(dirp) };
        if dp.is_null() {
            let e = fsh_common::errno::errno();
            break if e == 0 { Ok(()) } else { Err(from_errno(e)) };
        }
        // SAFETY: dp は readdir が返した有効な項目で、d_name は NUL で終わる。
        let (ino, nm) = unsafe {
            (
                (*dp).d_ino as u64,
                CStr::from_ptr((*dp).d_name.as_ptr()).to_bytes(),
            )
        };
        if nm.is_empty() || nm == b"." || nm == b".." {
            continue;
        }
        entries.push((ino, nm.to_vec()));
    };
    // SAFETY: dirp は opendir が返し、まだ閉じていないストリーム。
    let closed = unsafe { libc::closedir(dirp) };
    result?;
    if closed != 0 {
        return Err(io::Error::last_os_error());
    }
    entries.sort_by_key(|e| e.0);
    Ok(entries.into_iter().map(|e| e.1).collect())
}

/// コピー元を読むために開く (`nofollow` なら `O_NOFOLLOW`)。
pub fn open_read(name: &[u8], nofollow: bool) -> io::Result<File> {
    let flags = libc::O_RDONLY | libc::O_CLOEXEC | if nofollow { libc::O_NOFOLLOW } else { 0 };
    open_at(&Dir::cwd(), name, flags, 0)
}

/// 書き込みの `open` の指定。
#[derive(Clone, Copy, Debug)]
pub struct WriteOpen {
    pub truncate: bool,
    pub create: bool,
    pub exclusive: bool,
}

/// 作る先を書き込むために開く。
pub fn open_write(dir: &Dir, name: &[u8], how: WriteOpen, mode: u32) -> io::Result<File> {
    let mut flags = libc::O_WRONLY | libc::O_CLOEXEC;
    if how.truncate {
        flags |= libc::O_TRUNC;
    }
    if how.create {
        flags |= libc::O_CREAT;
    }
    if how.exclusive {
        flags |= libc::O_EXCL;
    }
    open_at(dir, name, flags, mode)
}

fn open_at(dir: &Dir, name: &[u8], flags: c_int, mode: u32) -> io::Result<File> {
    let fd = with_c(name, |p| {
        // SAFETY: p は NUL で終わる有効な文字列。
        unsafe { c_openat(dir.fd, p.as_ptr(), flags, mode as libc::c_uint) }
    })?;
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: fd は openat が返した、他に所有者のいない記述子。
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

/// 記述子を閉じ、`close` のエラーを返す。
pub fn close(f: File) -> io::Result<()> {
    use std::os::fd::IntoRawFd;
    let fd = f.into_raw_fd();
    // SAFETY: fd はこの関数が所有を引き継いだ開いた記述子で、ここで一度だけ閉じる。
    check(unsafe { libc::close(fd) })
}

/// `FICLONE` (Linux) でコピー元の内容を共有する。対応していなければ `ENOTSUP`。
pub fn clone_file(dst: &File, src: &File) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        /// `_IOW (0x94, 9, int)`。
        const FICLONE: libc::c_ulong = 0x4004_9409;
        // SAFETY: どちらも開いた記述子。FICLONE は引数の記述子を読むだけ。
        let r = unsafe { libc::ioctl(dst.as_raw_fd(), FICLONE as _, src.as_raw_fd()) };
        check(r)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let _ = (dst, src);
        Err(from_errno(ENOTSUP))
    }
}

/// `lseek (fd, 0, SEEK_END)`。
pub fn seek_end(f: &File) -> io::Result<i64> {
    // SAFETY: f は開いた記述子。
    let r = unsafe { c_lseek(f.as_raw_fd(), 0, libc::SEEK_END) };
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r as i64)
    }
}

/// `posix_fadvise (fd, 0, 0, POSIX_FADV_SEQUENTIAL)` (gnulib の `fdadvise`。結果は無視する)。
pub fn fadvise_sequential(f: &File) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: f は開いた記述子。posix_fadvise は助言だけで、失敗しても影響しない。
    unsafe {
        libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_SEQUENTIAL);
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let _ = f;
}

/// 現在の umask (GNU の `cached_umask`)。
pub fn umask() -> u32 {
    fsh_common::perm::umask()
}

/// `linkat` でシンボリックリンク自体へのハードリンクを作れる (GNU の `CAN_HARDLINK_SYMLINKS`)。
pub const CAN_HARDLINK_SYMLINKS: bool = true;
/// シンボリックリンクの所有者を変えられる (`HAVE_LCHOWN`)。
pub const HAVE_LCHOWN: bool = true;
/// ACL に対応している (GNU の `USE_ACL`。Linux だけ)。
pub const USE_ACL: bool = cfg!(target_os = "linux");
/// 拡張属性に対応している (GNU の `USE_XATTR`。Linux だけ)。
pub const HAVE_XATTR: bool = cfg!(target_os = "linux");

/// gnulib の `canonicalize_file_name`。
pub fn canonicalize(name: &[u8]) -> Option<Vec<u8>> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    std::fs::canonicalize(std::ffi::OsStr::from_bytes(name))
        .ok()
        .map(|p| p.into_os_string().into_vec())
}

/// gnulib の `chmod_or_fchmod`。
fn chmod_or_fchmod(name: &[u8], f: Option<&File>, mode: u32) -> io::Result<()> {
    match f {
        Some(f) => fchmod(f, mode),
        None => chmod_name(name, mode),
    }
}

/// gnulib の `qset_acl`: モードを `mode` にし、拡張された ACL を外す。
pub fn qset_acl(name: &[u8], f: Option<&File>, mode: u32) -> io::Result<()> {
    chmod_or_fchmod(name, f, mode)?;
    #[cfg(target_os = "linux")]
    {
        use crate::xattr_linux::{remove_access_acl, Target};
        match f {
            Some(f) => remove_access_acl(Target::Fd(f))?,
            None => {
                let c = c_path(name)?;
                remove_access_acl(Target::Name(&c))?;
            }
        }
    }
    Ok(())
}

/// gnulib の `qcopy_acl` (xattr を使う版): モードを `mode` にしてから ACL の属性をコピーする。
/// 失敗すれば作る先についてのエラー。
pub fn qcopy_acl(
    src_name: &[u8],
    src: Option<&File>,
    dst_name: &[u8],
    dst: Option<&File>,
    mode: u32,
) -> io::Result<()> {
    chmod_or_fchmod(dst_name, dst, mode)?;
    #[cfg(target_os = "linux")]
    {
        use crate::xattr_linux::{copy, Filter, Target};
        let mut last = None;
        let ok = match (src, dst) {
            (Some(s), Some(d)) => copy(
                Target::Fd(s),
                Target::Fd(d),
                Filter::Permissions,
                &mut |e| last = Some(e),
            ),
            _ => {
                let s = c_path(src_name)?;
                let d = c_path(dst_name)?;
                copy(
                    Target::Name(&s),
                    Target::Name(&d),
                    Filter::Permissions,
                    &mut |e| last = Some(e),
                )
            }
        };
        if !ok {
            return Err(match last {
                Some(
                    crate::copy::AttrError::List(e)
                    | crate::copy::AttrError::Get(_, e)
                    | crate::copy::AttrError::Set(_, e)
                    | crate::copy::AttrError::SetAll(e),
                ) => e,
                None => from_errno(EIO),
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (src_name, src);
    Ok(())
}

/// libattr の `attr_copy_fd`・`attr_copy_file` (ACL 等を除く拡張属性をコピーする)。
pub fn copy_xattrs(
    src_name: &[u8],
    src: Option<&File>,
    dst_name: &[u8],
    dst: Option<&File>,
    report: &mut dyn FnMut(crate::copy::AttrError),
) -> bool {
    #[cfg(target_os = "linux")]
    {
        use crate::xattr_linux::{copy, Filter, Target};
        match (src, dst) {
            (Some(s), Some(d)) => {
                copy(Target::Fd(s), Target::Fd(d), Filter::NonPermissions, report)
            }
            _ => {
                let (Ok(s), Ok(d)) = (c_path(src_name), c_path(dst_name)) else {
                    return false;
                };
                copy(
                    Target::Name(&s),
                    Target::Name(&d),
                    Filter::NonPermissions,
                    report,
                )
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (src_name, src, dst_name, dst, report);
        true
    }
}
