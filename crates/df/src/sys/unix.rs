//! Unix (Linux・macOS) の実装。

use std::ffi::{CString, OsStr};
use std::fs::OpenOptions;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

use super::{FsUsage, Stat};
use fsh_common::mountlist::MountEntry;

fn path(p: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(p))
}

fn to_stat(m: &std::fs::Metadata) -> Stat {
    let ft = m.file_type();
    Stat {
        dev: m.dev(),
        ino: m.ino(),
        is_dir: ft.is_dir(),
        is_device: ft.is_block_device() || ft.is_char_device(),
    }
}

/// `stat (path)`。
pub fn stat(p: &[u8]) -> io::Result<Stat> {
    std::fs::metadata(path(p)).map(|m| to_stat(&m))
}

/// df の `automount_stat_err`: 自動マウントを起こすため、開いてから `fstat` する。
///
/// 開けずに `stat` で調べた場合、開いたときの誤りを `errno` に残す (GNU の `errno` は
/// その後も残り、マウントの一覧が空のときのメッセージに付く)。
pub fn automount_stat(p: &[u8], errno: &mut Option<io::Error>) -> io::Result<Stat> {
    match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
        .open(path(p))
    {
        Ok(f) => f.metadata().map(|m| to_stat(&m)),
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ENOTDIR)) => Err(e),
        Err(e) => {
            *errno = Some(e);
            stat(p)
        }
    }
}

/// `canonicalize_file_name (path)` (`realpath`)。
pub fn canonicalize(p: &[u8]) -> Option<Vec<u8>> {
    std::fs::canonicalize(path(p))
        .ok()
        .map(|p| p.into_os_string().into_vec_bytes())
}

trait IntoVecBytes {
    fn into_vec_bytes(self) -> Vec<u8>;
}

impl IntoVecBytes for std::ffi::OsString {
    fn into_vec_bytes(self) -> Vec<u8> {
        use std::os::unix::ffi::OsStringExt;
        self.into_vec()
    }
}

/// `IS_ABSOLUTE_FILE_NAME`。
pub fn is_absolute(p: &[u8]) -> bool {
    p.first() == Some(&b'/')
}

/// `errno` が `EACCES` か `ENOENT` か (アクセスできない項目は値を `-` にして表示する)。
pub fn is_inaccessible(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::EACCES | libc::ENOENT))
}

/// `errno` が `EIO` か。
pub fn is_eio(e: &io::Error) -> bool {
    e.raw_os_error() == Some(libc::EIO)
}

/// 標準出力が端末か。
pub fn stdout_is_tty() -> bool {
    // SAFETY: isatty は記述子を調べるだけ
    unsafe { libc::isatty(1) == 1 }
}

/// `sync ()`。
pub fn sync() {
    // SAFETY: 引数の無いシステムコール
    unsafe { libc::sync() };
}

/// マウントされたファイルシステムの一覧 (`read_file_system_list`)。
///
/// `/proc/self/mountinfo` を開けなかったときはその誤りを `errno` に残す (`/etc/mtab` が
/// 空のとき GNU はこの `errno` を表示する)。
pub fn read_mount_list(errno: &mut Option<io::Error>) -> io::Result<Vec<MountEntry>> {
    fsh_common::mountlist::read_file_system_list(errno)
}

/// `get_fs_usage (file, ...)` (Linux の glibc では `statvfs64`)。
#[cfg(not(target_vendor = "apple"))]
pub fn fs_usage(p: &[u8]) -> io::Result<FsUsage> {
    use super::{propagate_all_ones, propagate_top_bit};
    let c = CString::new(p).map_err(|_| io::Error::from_raw_os_error(libc::ENOENT))?;
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    let (vfs, rc) = {
        // SAFETY: statvfs64 は全フィールドが整数の構造体で、0 で埋めた値は有効
        let mut vfs: libc::statvfs64 = unsafe { std::mem::zeroed() };
        // SAFETY: `c` は NUL で終わり、`vfs` は書き込み可能
        let rc = unsafe { libc::statvfs64(c.as_ptr(), &mut vfs) };
        (vfs, rc)
    };
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    let (vfs, rc) = {
        // SAFETY: statvfs は全フィールドが整数の構造体で、0 で埋めた値は有効
        let mut vfs: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: `c` は NUL で終わり、`vfs` は書き込み可能
        let rc = unsafe { libc::statvfs(c.as_ptr(), &mut vfs) };
        (vfs, rc)
    };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    // フィールドの型は環境によって 32 ビットか 64 ビット
    macro_rules! bits {
        ($x:expr) => {
            (u64::from($x), (std::mem::size_of_val(&$x) * 8) as u32)
        };
    }
    macro_rules! all_ones {
        ($x:expr) => {{
            let (v, b) = bits!($x);
            propagate_all_ones(v, b)
        }};
    }
    let (bavail, top) = {
        let (v, b) = bits!(vfs.f_bavail);
        propagate_top_bit(v, b)
    };
    Ok(FsUsage {
        blocksize: if vfs.f_frsize != 0 {
            all_ones!(vfs.f_frsize)
        } else {
            all_ones!(vfs.f_bsize)
        },
        blocks: all_ones!(vfs.f_blocks),
        bfree: all_ones!(vfs.f_bfree),
        bavail,
        bavail_top_bit_set: top,
        files: all_ones!(vfs.f_files),
        ffree: all_ones!(vfs.f_ffree),
    })
}

/// `get_fs_usage (file, ...)` (macOS では gnulib と同じく `statfs`)。
#[cfg(target_vendor = "apple")]
pub fn fs_usage(p: &[u8]) -> io::Result<FsUsage> {
    use super::{propagate_all_ones, propagate_top_bit};
    let c = CString::new(p).map_err(|_| io::Error::from_raw_os_error(libc::ENOENT))?;
    // SAFETY: statfs は整数と文字の配列だけの構造体で、0 で埋めた値は有効
    let mut fs: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` は NUL で終わり、`fs` は書き込み可能
    if unsafe { libc::statfs(c.as_ptr(), &mut fs) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let (bavail, top) = propagate_top_bit(fs.f_bavail, 64);
    Ok(FsUsage {
        blocksize: propagate_all_ones(u64::from(fs.f_bsize), 32),
        blocks: fs.f_blocks,
        bfree: fs.f_bfree,
        bavail,
        bavail_top_bit_set: top,
        files: fs.f_files,
        ffree: fs.f_ffree,
    })
}

/// `find_mount_point (file, file_stat)`。見つからなければメッセージを出して `None`。
///
/// 元の作業ディレクトリへ戻れなければ、GNU と同じく終了コード 1 で終了する。
pub fn find_mount_point(file: &[u8], file_stat: &Stat, utf8: bool) -> Option<Vec<u8>> {
    use fsh_common::mountlist::FindMountPointError;
    let mut report = |m: String| -> Result<(), std::convert::Infallible> {
        fsh_common::report_error("df", m);
        Ok(())
    };
    match fsh_common::mountlist::find_mount_point(
        file,
        file_stat.dev,
        file_stat.ino,
        file_stat.is_dir,
        utf8,
        &mut report,
    ) {
        Ok(mp) => mp,
        Err(FindMountPointError::Report(never)) => match never {},
        Err(FindMountPointError::Restore(m)) => {
            fsh_common::report_error("df", m);
            fsh_common::closeout::exit(1);
        }
    }
}
