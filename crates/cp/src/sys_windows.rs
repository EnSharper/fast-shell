//! ファイルシステムの操作 (Windows)。作る先のディレクトリは名前で持ち、`std::fs` で操作する。
//!
//! GNU の Unix の操作の近似:
//!
//! - モードは読み取り専用の属性だけを扱う (書き込みのビットがすべて無ければ読み取り専用)。
//!   所有者・FIFO・デバイス・拡張属性・ACL は扱わない (所有者の変更は何もせずに成功とし、
//!   FIFO・デバイスの作成は `ENOTSUP` で失敗する)。
//! - デバイスと i ノード番号はボリュームのシリアル番号とファイルのインデックス
//!   (`GetFileInformationByHandle`) で代用する。
//! - シンボリックリンクは、値をリンクの親ディレクトリから解決した先がディレクトリなら
//!   ディレクトリのシンボリックリンク、そうでなければファイルのシンボリックリンクにする。
//! - エラーは C の実行時ライブラリの `errno` の値に対応付け、GNU と同じ判定ができるようにする。

use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT,
};

// C の実行時ライブラリ (MSVC) の errno の値 (無いものは重ならない値を当てる)
pub const EPERM: i32 = 1;
pub const ENOENT: i32 = 2;
pub const EINTR: i32 = 4;
pub const EIO: i32 = 5;
pub const ENXIO: i32 = 6;
pub const EBADF: i32 = 9;
pub const ENOMEM: i32 = 12;
pub const EACCES: i32 = 13;
pub const EEXIST: i32 = 17;
pub const EXDEV: i32 = 18;
pub const ENOTDIR: i32 = 20;
pub const EISDIR: i32 = 21;
pub const EINVAL: i32 = 22;
pub const ENOTTY: i32 = 25;
pub const ENOSPC: i32 = 28;
pub const EMLINK: i32 = 31;
pub const ENOSYS: i32 = 40;
pub const ENOTEMPTY: i32 = 41;
pub const ELOOP: i32 = 114;
pub const ENODATA: i32 = 120;
pub const ENOTSUP: i32 = 129;
pub const EOPNOTSUPP: i32 = 130;
pub const ETXTBSY: i32 = 139;
pub const EDQUOT: i32 = 10069;

/// `from_errno` で作ったエラー。
#[derive(Debug)]
struct Errno(i32);

impl std::fmt::Display for Errno {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self.0 {
            EPERM => "Operation not permitted",
            ENOENT => "No such file or directory",
            EEXIST => "File exists",
            ENOTDIR => "Not a directory",
            EISDIR => "Is a directory",
            EINVAL => "Invalid argument",
            ENOSPC => "No space left on device",
            ENOSYS => "Function not implemented",
            ENOTSUP | EOPNOTSUPP => "Operation not supported",
            EACCES => "Permission denied",
            EXDEV => "Invalid cross-device link",
            EIO => "Input/output error",
            _ => "Unknown error",
        };
        f.write_str(s)
    }
}

impl std::error::Error for Errno {}

/// `errno` の値からエラーを作る。
pub fn from_errno(code: i32) -> io::Error {
    let kind = match code {
        ENOENT => io::ErrorKind::NotFound,
        EEXIST => io::ErrorKind::AlreadyExists,
        EACCES | EPERM => io::ErrorKind::PermissionDenied,
        ENOTSUP | EOPNOTSUPP | ENOSYS => io::ErrorKind::Unsupported,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, Errno(code))
}

/// エラーの `errno` の値 (Win32 のエラーを対応付ける)。
pub fn errno(e: &io::Error) -> i32 {
    if let Some(Errno(code)) = e.get_ref().and_then(|r| r.downcast_ref::<Errno>()) {
        return *code;
    }
    match e.raw_os_error() {
        Some(2 | 3 | 123 | 161) => ENOENT,
        Some(5 | 32 | 33) => EACCES,
        Some(17) => EXDEV,
        Some(80 | 183) => EEXIST,
        Some(112) => ENOSPC,
        Some(145) => ENOTEMPTY,
        Some(267) => ENOTDIR,
        Some(1 | 50) => ENOTSUP,
        Some(87 | 4390) => EINVAL,
        Some(1314) => EPERM,
        Some(_) => EIO,
        None => match e.kind() {
            io::ErrorKind::NotFound => ENOENT,
            io::ErrorKind::AlreadyExists => EEXIST,
            io::ErrorKind::PermissionDenied => EACCES,
            io::ErrorKind::Unsupported => ENOTSUP,
            io::ErrorKind::Interrupted => EINTR,
            io::ErrorKind::InvalidInput => EINVAL,
            _ => EIO,
        },
    }
}

/// gnulib の `is_ENOTSUP`。
pub fn is_enotsup(code: i32) -> bool {
    code == ENOTSUP || code == EOPNOTSUPP
}

fn os(name: &[u8]) -> std::ffi::OsString {
    fsh_common::osstr::from_bytes(name)
}

/// 作る先のディレクトリ (`None` は現在のディレクトリ)。
#[derive(Debug)]
pub struct Dir {
    path: Option<PathBuf>,
}

/// gnulib の `must_be_working_directory`。
fn must_be_working_directory(f: &[u8]) -> bool {
    let sep = |b: Option<&u8>| matches!(b, Some(b'/' | b'\\'));
    let mut i = 0;
    while f.get(i) == Some(&b'.') {
        i += 1;
        if i == f.len() {
            return true;
        }
        if !sep(f.get(i)) {
            return false;
        }
        while sep(f.get(i)) {
            i += 1;
        }
        if i == f.len() {
            return true;
        }
    }
    false
}

impl Dir {
    pub fn cwd() -> Dir {
        Dir { path: None }
    }

    pub fn is_cwd(&self) -> bool {
        self.path.is_none()
    }

    /// gnulib の `target_directory_operand`。
    pub fn target_directory_operand(file: &[u8]) -> io::Result<Dir> {
        if must_be_working_directory(file) {
            return Ok(Dir::cwd());
        }
        let p = PathBuf::from(os(file));
        let m = std::fs::metadata(&p)?;
        if !m.is_dir() {
            return Err(from_errno(ENOTDIR));
        }
        Ok(Dir { path: Some(p) })
    }

    pub fn backup_fs(&self) -> fsh_common::backup::DirFs<'_> {
        fsh_common::backup::DirFs::new(self.path.as_deref())
    }

    fn join(&self, name: &[u8]) -> PathBuf {
        match &self.path {
            Some(d) if !name.is_empty() => d.join(os(name)),
            Some(d) => d.clone(),
            None => PathBuf::from(os(name)),
        }
    }
}

pub const OPEN_DIR_MAY_EACCES: bool = false;

/// 時刻 (秒とナノ秒)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Timespec {
    pub sec: i64,
    pub nsec: i64,
}

impl Timespec {
    fn from_system(t: io::Result<SystemTime>) -> Timespec {
        match t {
            Ok(t) => match t.duration_since(UNIX_EPOCH) {
                Ok(d) => Timespec {
                    sec: d.as_secs() as i64,
                    nsec: i64::from(d.subsec_nanos()),
                },
                Err(e) => {
                    let d = e.duration();
                    let mut sec = -(d.as_secs() as i64);
                    let mut nsec = -i64::from(d.subsec_nanos());
                    if nsec < 0 {
                        nsec += 1_000_000_000;
                        sec -= 1;
                    }
                    Timespec { sec, nsec }
                }
            },
            Err(_) => Timespec::default(),
        }
    }

    fn to_system(self) -> SystemTime {
        if self.sec >= 0 {
            UNIX_EPOCH + Duration::new(self.sec as u64, self.nsec as u32)
        } else {
            UNIX_EPOCH - Duration::from_secs(self.sec.unsigned_abs())
                + Duration::from_nanos(self.nsec as u64)
        }
    }
}

/// `stat` の結果 (Unix の形に近似する)。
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
    pub fn same_inode(&self, other: &Stat) -> bool {
        self.dev == other.dev && self.ino == other.ino
    }
}

fn info(f: &File) -> Option<BY_HANDLE_FILE_INFORMATION> {
    // SAFETY: BY_HANDLE_FILE_INFORMATION はすべてのビットが 0 でも有効な構造体。
    let mut i: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: f は開いたハンドル、i は書き込み可能な構造体。
    let ok = unsafe { GetFileInformationByHandle(f.as_raw_handle() as _, &mut i) };
    (ok != 0).then_some(i)
}

/// i ノード番号が分からないファイルのデバイス番号 (実際のボリュームのシリアル番号は 32 ビット)。
const UNKNOWN_DEV: u64 = u64::MAX;

fn unique_ino() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn meta_to_stat(m: &std::fs::Metadata, f: Option<&File>) -> Stat {
    let ft = m.file_type();
    let ro = m.permissions().readonly();
    let mode = if ft.is_symlink() {
        0o120777
    } else if ft.is_dir() {
        0o040000 | if ro { 0o555 } else { 0o777 }
    } else {
        0o100000 | if ro { 0o444 } else { 0o666 }
    };
    let (dev, ino, nlink) = match f.and_then(info) {
        Some(i) => (
            u64::from(i.dwVolumeSerialNumber),
            (u64::from(i.nFileIndexHigh) << 32) | u64::from(i.nFileIndexLow),
            u64::from(i.nNumberOfLinks),
        ),
        // i ノード番号が分からなければ、プロセスの中で一意な値にする (別のファイルを同じファイルと
        // みなしたり、`-a` で無関係なファイルどうしをハードリンクにしたりしない)
        None => (UNKNOWN_DEV, unique_ino(), 1),
    };
    let size = m.len() as i64;
    Stat {
        dev,
        ino,
        mode,
        nlink,
        uid: 0,
        gid: 0,
        rdev: 0,
        size,
        blocks: (size + 511) / 512,
        blksize: 4096,
        atime: Timespec::from_system(m.accessed()),
        mtime: Timespec::from_system(m.modified()),
    }
}

fn open_meta(path: &Path, follow: bool) -> io::Result<File> {
    let flags = FILE_FLAG_BACKUP_SEMANTICS
        | if follow {
            0
        } else {
            FILE_FLAG_OPEN_REPARSE_POINT
        };
    OpenOptions::new()
        .access_mode(0)
        .custom_flags(flags)
        .open(path)
}

fn stat_path(path: &Path, follow: bool) -> io::Result<Stat> {
    let m = if follow {
        std::fs::metadata(path)?
    } else {
        std::fs::symlink_metadata(path)?
    };
    let f = open_meta(path, follow).ok();
    Ok(meta_to_stat(&m, f.as_ref()))
}

pub fn fstatat(dir: &Dir, name: &[u8], follow: bool) -> io::Result<Stat> {
    stat_path(&dir.join(name), follow)
}

pub fn stat(name: &[u8], follow: bool) -> io::Result<Stat> {
    stat_path(Path::new(&os(name)), follow)
}

pub fn fstat(f: &File) -> io::Result<Stat> {
    Ok(meta_to_stat(&f.metadata()?, Some(f)))
}

pub fn mkdirat(dir: &Dir, name: &[u8], _mode: u32) -> io::Result<()> {
    std::fs::create_dir(dir.join(name))
}

pub fn mknodat(_dir: &Dir, _name: &[u8], _mode: u32, _rdev: u64) -> io::Result<()> {
    Err(from_errno(ENOTSUP))
}

pub fn mkfifoat(_dir: &Dir, _name: &[u8], _mode: u32) -> io::Result<()> {
    Err(from_errno(ENOTSUP))
}

pub fn symlinkat(target: &[u8], dir: &Dir, name: &[u8]) -> io::Result<()> {
    let link = dir.join(name);
    let t = PathBuf::from(os(target));
    let resolved = match link.parent() {
        Some(p) if t.is_relative() => p.join(&t),
        _ => t.clone(),
    };
    if resolved.is_dir() {
        std::os::windows::fs::symlink_dir(&t, &link)
    } else {
        std::os::windows::fs::symlink_file(&t, &link)
    }
}

pub fn linkat(sdir: &Dir, sname: &[u8], ddir: &Dir, dname: &[u8], follow: bool) -> io::Result<()> {
    let mut src = sdir.join(sname);
    if follow {
        if let Ok(p) = std::fs::canonicalize(&src) {
            src = p;
        }
    }
    std::fs::hard_link(src, ddir.join(dname))
}

pub fn unlinkat(dir: &Dir, name: &[u8], rmdir: bool) -> io::Result<()> {
    let p = dir.join(name);
    if rmdir {
        return std::fs::remove_dir(p);
    }
    match std::fs::remove_file(&p) {
        Ok(()) => Ok(()),
        // ディレクトリのシンボリックリンクは remove_dir で消す
        Err(e) => match std::fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_symlink() => std::fs::remove_dir(&p),
            Ok(m) if m.is_dir() => Err(from_errno(EISDIR)),
            _ => Err(e),
        },
    }
}

pub fn renameat(sdir: &Dir, sname: &[u8], ddir: &Dir, dname: &[u8]) -> io::Result<()> {
    let (src, dst) = (sdir.join(sname), ddir.join(dname));
    std::fs::rename(&src, &dst).map_err(|e| rename_error(&src, &dst, e))
}

pub fn renameat_noreplace(sdir: &Dir, sname: &[u8], ddir: &Dir, dname: &[u8]) -> io::Result<()> {
    let (src, dst) = (sdir.join(sname), ddir.join(dname));
    // Linux の `RENAME_NOREPLACE` と同じく、元があって作る先も既にあれば (同じファイルでも)
    // `EEXIST` にする (`MoveFileExW` は同じ名前への変更などで別の結果になりうるため)。ただし、
    // 自分の下への移動は Linux と同じく `EINVAL` を優先し、大文字小文字だけが違う同じファイルの
    // 名前への変更 (`mv readme README`) は Windows の普通の操作なので `MoveFileExW` に任せる
    if let (Ok(s), Ok(d)) = (stat_path(&src, false), stat_path(&dst, false)) {
        if moves_into_itself(&src, &dst) {
            return Err(from_errno(EINVAL));
        }
        if !(s.dev != UNKNOWN_DEV && s.same_inode(&d) && differs_only_in_case(&src, &dst)) {
            return Err(from_errno(EEXIST));
        }
    }
    fsh_common::rename::rename(&src, &dst, true).map_err(|e| rename_error(&src, &dst, e))
}

/// 名前の変更の失敗のエラー。ディレクトリを自分の下へ移そうとした場合は、Linux の `rename` と
/// 同じく `EINVAL` にする (`MoveFileExW` は `ERROR_ACCESS_DENIED`・`ERROR_SHARING_VIOLATION` など
/// で失敗するため。mv はこれで `cannot move 'A' to a subdirectory of itself, 'B'` を表示する)。
fn rename_error(src: &Path, dst: &Path, e: io::Error) -> io::Error {
    if moves_into_itself(src, dst) {
        from_errno(EINVAL)
    } else {
        e
    }
}

/// 最後の要素が大文字小文字だけ違うか。
fn differs_only_in_case(src: &Path, dst: &Path) -> bool {
    match (src.file_name(), dst.file_name()) {
        (Some(a), Some(b)) if a != b => {
            a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
        }
        _ => false,
    }
}

/// `src` がディレクトリ (シンボリックリンクは辿らない) で、`dst` の親が `src` 自身かその下にあるか。
fn moves_into_itself(src: &Path, dst: &Path) -> bool {
    if !std::fs::symlink_metadata(src).is_ok_and(|m| m.is_dir()) {
        return false;
    }
    let Ok(src) = std::fs::canonicalize(src) else {
        return false;
    };
    // 作る先はまだ無いことがあるので、親を正規化する (親が無ければ判定しない)
    let parent = match dst.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    std::fs::canonicalize(parent).is_ok_and(|p| p.starts_with(&src))
}

pub fn readlinkat(dir: &Dir, name: &[u8], _size_hint: i64) -> io::Result<Vec<u8>> {
    let t = std::fs::read_link(dir.join(name))?;
    Ok(fsh_common::osstr::to_bytes(t.as_os_str()).into_owned())
}

pub(crate) fn is_symlink_at(dir: &Dir, name: &[u8]) -> bool {
    std::fs::symlink_metadata(dir.join(name)).is_ok_and(|m| m.file_type().is_symlink())
}

pub const NO_ID: u32 = u32::MAX;

/// 所有者は扱わない (何もせずに成功とする)。
pub fn lchownat(_dir: &Dir, _name: &[u8], _uid: u32, _gid: u32) -> io::Result<()> {
    Ok(())
}

pub fn fchown(_f: &File, _uid: u32, _gid: u32) -> io::Result<()> {
    Ok(())
}

fn set_readonly(path: &Path, mode: u32) -> io::Result<()> {
    let mut p = std::fs::metadata(path)?.permissions();
    p.set_readonly(mode & 0o222 == 0);
    std::fs::set_permissions(path, p)
}

pub fn lchmodat(dir: &Dir, name: &[u8], mode: u32) -> io::Result<()> {
    let p = dir.join(name);
    if std::fs::symlink_metadata(&p)?.file_type().is_symlink() {
        return Err(from_errno(EOPNOTSUPP));
    }
    set_readonly(&p, mode)
}

pub fn fchmod(f: &File, mode: u32) -> io::Result<()> {
    let mut p = f.metadata()?.permissions();
    p.set_readonly(mode & 0o222 == 0);
    f.set_permissions(p)
}

pub(crate) fn chmod_name(name: &[u8], mode: u32) -> io::Result<()> {
    set_readonly(Path::new(&os(name)), mode)
}

fn file_times(times: Option<[Timespec; 2]>) -> std::fs::FileTimes {
    let (a, m) = match times {
        Some([a, m]) => (a.to_system(), m.to_system()),
        None => (SystemTime::now(), SystemTime::now()),
    };
    std::fs::FileTimes::new().set_accessed(a).set_modified(m)
}

/// `FILE_WRITE_ATTRIBUTES`。
const FILE_WRITE_ATTRIBUTES: u32 = 0x100;

pub fn utimensat(
    dir: &Dir,
    name: &[u8],
    times: Option<[Timespec; 2]>,
    nofollow: bool,
) -> io::Result<()> {
    let flags = FILE_FLAG_BACKUP_SEMANTICS
        | if nofollow {
            FILE_FLAG_OPEN_REPARSE_POINT
        } else {
            0
        };
    let f = OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(flags)
        .open(dir.join(name))?;
    f.set_times(file_times(times))
}

pub fn futimens(f: &File, times: [Timespec; 2]) -> io::Result<()> {
    f.set_times(file_times(Some(times)))
}

pub(crate) fn writable(dir: &Dir, name: &[u8]) -> bool {
    std::fs::metadata(dir.join(name)).is_ok_and(|m| !m.permissions().readonly())
}

pub(crate) fn can_write_any_file() -> bool {
    false
}

pub fn privileged() -> bool {
    false
}

/// ディレクトリの項目の名前 (読んだ順。GNU の `d_ino` の無い環境と同じ)。
pub(crate) fn savedir(name: &[u8]) -> io::Result<Vec<Vec<u8>>> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(PathBuf::from(os(name)))? {
        let e = e?;
        v.push(fsh_common::osstr::to_bytes(&e.file_name()).into_owned());
    }
    Ok(v)
}

pub(crate) fn open_read(name: &[u8], _nofollow: bool) -> io::Result<File> {
    File::open(PathBuf::from(os(name)))
}

/// 書き込みの `open` の指定。
#[derive(Clone, Copy, Debug)]
pub(crate) struct WriteOpen {
    pub truncate: bool,
    pub create: bool,
    pub exclusive: bool,
}

pub(crate) fn open_write(dir: &Dir, name: &[u8], how: WriteOpen, mode: u32) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.write(true).truncate(how.truncate);
    if how.exclusive {
        o.create_new(true);
    } else if how.create {
        o.create(true);
    }
    let f = o.open(dir.join(name))?;
    if how.create && mode & 0o222 == 0 {
        // 書き込みのビットが無ければ読み取り専用にする (開いたハンドルでは書ける)
        let _ = fchmod(&f, mode);
    }
    Ok(f)
}

pub(crate) fn close(f: File) -> io::Result<()> {
    drop(f);
    Ok(())
}

pub(crate) fn clone_file(_dst: &File, _src: &File) -> io::Result<()> {
    Err(from_errno(ENOTSUP))
}

pub(crate) fn seek_end(mut f: &File) -> io::Result<i64> {
    f.seek(SeekFrom::End(0)).map(|p| p as i64)
}

pub fn umask() -> u32 {
    0
}

pub const CAN_HARDLINK_SYMLINKS: bool = false;
pub const HAVE_LCHOWN: bool = false;
pub const USE_ACL: bool = false;
pub const HAVE_XATTR: bool = false;

pub(crate) fn canonicalize(name: &[u8]) -> Option<Vec<u8>> {
    std::fs::canonicalize(PathBuf::from(os(name)))
        .ok()
        .map(|p| fsh_common::osstr::to_bytes(p.as_os_str()).into_owned())
}

fn chmod_or_fchmod(name: &[u8], f: Option<&File>, mode: u32) -> io::Result<()> {
    match f {
        Some(f) => fchmod(f, mode),
        None => chmod_name(name, mode),
    }
}

pub(crate) fn qset_acl(name: &[u8], f: Option<&File>, mode: u32) -> io::Result<()> {
    chmod_or_fchmod(name, f, mode)
}

pub(crate) fn qcopy_acl(
    _src_name: &[u8],
    _src: Option<&File>,
    dst_name: &[u8],
    dst: Option<&File>,
    mode: u32,
) -> io::Result<()> {
    chmod_or_fchmod(dst_name, dst, mode)
}

pub(crate) fn copy_xattrs(
    _src_name: &[u8],
    _src: Option<&File>,
    _dst_name: &[u8],
    _dst: Option<&File>,
    _report: &mut dyn FnMut(crate::copy::AttrError),
) -> bool {
    true
}
