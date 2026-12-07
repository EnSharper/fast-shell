//! Unix (Linux・macOS) の実装。

use std::ffi::{CString, OsStr};
use std::fs::OpenOptions;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

use fsh_common::io_error_message;
use fsh_common::quote::{shell_quote, Style};

use super::{FsUsage, Stat};
use crate::mounts::MountEntry;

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
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn read_mount_list(errno: &mut Option<io::Error>) -> io::Result<Vec<MountEntry>> {
    use std::io::Read;
    let makedev = |maj: u32, min: u32| libc::makedev(maj, min);
    // mountinfo を開けなければ /etc/mtab (glibc の MOUNTED)。読み込みの誤りは失敗とする
    match std::fs::File::open("/proc/self/mountinfo") {
        Ok(mut f) => {
            // /proc のファイルは大きさが 0 と報告されるため、read_to_end の大きさの推定
            // (statx・lseek と小さな読み込みの繰り返し) を避けて大きな単位で読む
            let mut data = vec![0; 16 * 1024];
            let mut len = 0;
            loop {
                if len == data.len() {
                    data.resize(len * 2, 0);
                }
                match f.read(&mut data[len..]) {
                    Ok(0) => break,
                    Ok(n) => len += n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(crate::mounts::parse_mountinfo(&data[..len], makedev))
        }
        Err(e) => {
            *errno = Some(e);
            std::fs::read("/etc/mtab").map(|data| crate::mounts::parse_mtab(&data))
        }
    }
}

/// マウントされたファイルシステムの一覧 (`getmntinfo (MNT_NOWAIT)`)。
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub fn read_mount_list(_errno: &mut Option<io::Error>) -> io::Result<Vec<MountEntry>> {
    use std::ffi::CStr;
    let mut buf: *mut libc::statfs = std::ptr::null_mut();
    // SAFETY: getmntinfo は内部の領域へのポインタを `buf` に書く
    let n = unsafe { libc::getmntinfo(&mut buf, libc::MNT_NOWAIT) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut list = Vec::with_capacity(n as usize);
    for i in 0..n as usize {
        // SAFETY: getmntinfo が返した `n` 個の要素の範囲内
        let fs = unsafe { &*buf.add(i) };
        let s = |a: &[libc::c_char]| {
            // SAFETY: 各名前は NUL で終わる固定長の配列
            unsafe { CStr::from_ptr(a.as_ptr()) }.to_bytes().to_vec()
        };
        list.push(MountEntry::new(
            s(&fs.f_mntfromname),
            s(&fs.f_mntonname),
            None,
            s(&fs.f_fstypename),
            false,
            crate::mounts::DEV_UNKNOWN,
        ));
    }
    Ok(list)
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

/// gnulib の `dir_name`。
fn dir_name(file: &[u8]) -> Vec<u8> {
    let prefix = usize::from(file.first() == Some(&b'/'));
    // last_component: 先頭の `/` を飛ばし、最後の要素の先頭 (末尾の `/` は無視)
    let mut base = 0;
    let mut saw_slash = false;
    for (i, &c) in file.iter().enumerate() {
        if c == b'/' {
            saw_slash = true;
        } else if saw_slash || i == 0 {
            base = i;
            saw_slash = false;
        }
    }
    if file.iter().all(|&c| c == b'/') {
        base = file.len();
    }
    let mut len = base;
    while prefix < len && file[len - 1] == b'/' {
        len -= 1;
    }
    if len == 0 {
        b".".to_vec()
    } else {
        file[..len].to_vec()
    }
}

/// 作業ディレクトリを保存し、終わったら戻す (gnulib の `save_cwd`・`restore_cwd`)。
///
/// gnulib と同じく、まず `.` を検索用に開き (Linux は `O_PATH`。読めないディレクトリでも開ける)、
/// 開けなければ `getcwd` の名前を覚えて `chdir` で戻る。
enum SavedCwd {
    Fd(std::os::fd::OwnedFd),
    Name(std::path::PathBuf),
}

impl SavedCwd {
    fn save() -> io::Result<SavedCwd> {
        use std::os::fd::FromRawFd;
        #[cfg(target_os = "linux")]
        let flags = libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC;
        #[cfg(not(target_os = "linux"))]
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC;
        // SAFETY: パスは NUL で終わる有効な文字列
        let fd = unsafe { libc::open(c".".as_ptr(), flags) };
        if fd >= 0 {
            // SAFETY: fd は今開いた、ほかに所有者のいない記述子
            return Ok(SavedCwd::Fd(unsafe {
                std::os::fd::OwnedFd::from_raw_fd(fd)
            }));
        }
        std::env::current_dir().map(SavedCwd::Name)
    }

    fn restore(&self) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        match self {
            SavedCwd::Fd(fd) => {
                // SAFETY: fd は開いているディレクトリの記述子
                if unsafe { libc::fchdir(fd.as_raw_fd()) } < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            }
            SavedCwd::Name(name) => std::env::set_current_dir(name),
        }
    }
}

/// `find_mount_point (file, file_stat)`。見つからなければ `report` でメッセージを出して `None`。
///
/// GNU と同じく、親ディレクトリへ `chdir` しながら装置番号が変わる位置を探し、最後に元の
/// ディレクトリへ戻る (戻れなければ終了コード 1 で終了する)。
pub fn find_mount_point(
    file: &[u8],
    file_stat: &Stat,
    utf8: bool,
    report: &mut dyn FnMut(String),
) -> Option<Vec<u8>> {
    let q = |s: &[u8]| shell_quote(s, Style::Always, utf8);
    let msg = |e: &io::Error| io_error_message(e);
    let cwd = match SavedCwd::save() {
        Ok(c) => c,
        Err(e) => {
            report(format!("cannot get current directory: {}", msg(&e)));
            return None;
        }
    };
    let chdir = |p: &[u8]| std::env::set_current_dir(path(p));
    let mut last = *file_stat;
    let mut mp = None;
    'walk: {
        if file_stat.is_dir {
            if let Err(e) = chdir(file) {
                report(format!(
                    "cannot change to directory {}: {}",
                    q(file),
                    msg(&e)
                ));
                return None;
            }
        } else {
            let dir = dir_name(file);
            if let Err(e) = chdir(&dir) {
                report(format!(
                    "cannot change to directory {}: {}",
                    q(&dir),
                    msg(&e)
                ));
                return None;
            }
            match stat(b".") {
                Ok(st) => last = st,
                Err(e) => {
                    report(format!(
                        "cannot stat current directory (now {}): {}",
                        q(&dir),
                        msg(&e)
                    ));
                    break 'walk;
                }
            }
        }
        loop {
            let st = match stat(b"..") {
                Ok(st) => st,
                Err(e) => {
                    report(format!("cannot stat {}: {}", q(b".."), msg(&e)));
                    break 'walk;
                }
            };
            if st.dev != last.dev || st.ino == last.ino {
                break;
            }
            if let Err(e) = chdir(b"..") {
                report(format!(
                    "cannot change to directory {}: {}",
                    q(b".."),
                    msg(&e)
                ));
                break 'walk;
            }
            last = st;
        }
        mp = std::env::current_dir()
            .ok()
            .map(|p| p.into_os_string().into_vec_bytes());
    }
    if let Err(e) = cwd.restore() {
        report(format!(
            "failed to return to initial working directory: {}",
            msg(&e)
        ));
        std::process::exit(1);
    }
    mp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_names() {
        assert_eq!(dir_name(b"a/b"), b"a");
        assert_eq!(dir_name(b"a/b/"), b"a");
        assert_eq!(dir_name(b"a"), b".");
        assert_eq!(dir_name(b"/a"), b"/");
        assert_eq!(dir_name(b"/"), b"/");
        assert_eq!(dir_name(b"//a//b//"), b"//a");
        assert_eq!(dir_name(b"a//b"), b"a");
    }
}
