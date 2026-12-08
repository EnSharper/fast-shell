//! Windows の実装 (GNU は Windows 向けにビルドできないため、README の「GNU との差異」の近似)。
//!
//! - マウントの一覧は論理ドライブ (`GetLogicalDriveStringsW`)。装置の名前は `C:`、マウント先は
//!   `C:\`、型は `GetVolumeInformationW` のファイルシステム名、装置番号はボリュームの
//!   シリアル番号。`GetDriveTypeW` が `DRIVE_REMOTE` ならリモート。
//! - 使用量は `GetDiskFreeSpaceExW` のバイト数 (ブロックの大きさ 1)。i ノードは不明 (`-`)。

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use fsh_common::io_error_message;
use fsh_common::osstr;
use fsh_common::quote::{shell_quote, Style};
use windows_sys::Win32::Foundation::{ERROR_NOT_READY, MAX_PATH};
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetFileInformationByHandle, GetLogicalDriveStringsW,
    GetVolumeInformationW, GetVolumePathNameW, BY_HANDLE_FILE_INFORMATION,
    FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS,
};
use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::Diagnostics::Debug::{SetErrorMode, SEM_FAILCRITICALERRORS};
use windows_sys::Win32::System::WindowsProgramming::DRIVE_REMOTE;

use super::{FsUsage, Stat};
use fsh_common::mountlist::{MountEntry, DEV_UNKNOWN};

/// NUL で終わる UTF-16 のパス。
fn wide(p: &[u8]) -> Vec<u16> {
    osstr::from_bytes(p).encode_wide().chain(Some(0)).collect()
}

fn from_wide(w: &[u16]) -> Vec<u8> {
    let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    osstr::to_bytes(&OsString::from_wide(&w[..end])).into_owned()
}

/// 媒体の入っていないドライブを調べたときに、エラーのダイアログを出さない。
fn quiet_errors() {
    // SAFETY: プロセスのエラーモードを変えるだけ
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS) };
}

/// `stat (path)` (ボリュームのシリアル番号を装置番号、ファイルの番号を i ノード番号とする)。
pub fn stat(p: &[u8]) -> io::Result<Stat> {
    quiet_errors();
    let f = OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(osstr::from_bytes(p))?;
    // SAFETY: 全フィールドが整数の構造体で、0 で埋めた値は有効
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `f` は有効なハンドルを所有し、`info` は書き込み可能
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Stat {
        dev: u64::from(info.dwVolumeSerialNumber),
        ino: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        is_dir: info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0,
        is_device: false,
    })
}

/// 引数の `stat` (Windows には自動マウントが無いので `stat` と同じ)。
pub fn automount_stat(p: &[u8], _errno: &mut Option<io::Error>) -> io::Result<Stat> {
    stat(p)
}

/// `canonicalize_file_name (path)`。`\\?\` の前置きは外す。
pub fn canonicalize(p: &[u8]) -> Option<Vec<u8>> {
    let c = std::fs::canonicalize(osstr::from_bytes(p)).ok()?;
    let b = osstr::to_bytes(c.as_os_str()).into_owned();
    Some(if let Some(rest) = b.strip_prefix(br"\\?\UNC\") {
        let mut v = br"\\".to_vec();
        v.extend_from_slice(rest);
        v
    } else if let Some(rest) = b.strip_prefix(br"\\?\") {
        rest.to_vec()
    } else {
        b
    })
}

/// `IS_ABSOLUTE_FILE_NAME`。
pub fn is_absolute(p: &[u8]) -> bool {
    Path::new(&osstr::from_bytes(p)).is_absolute()
}

/// アクセスできない (存在しない・権限が無い・媒体が無い) か。
pub fn is_inaccessible(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
    ) || e.raw_os_error() == Some(ERROR_NOT_READY as i32)
}

/// `errno` が `EIO` か (Windows では常に偽)。
pub fn is_eio(_e: &io::Error) -> bool {
    false
}

/// 標準出力がコンソールか。
pub fn stdout_is_tty() -> bool {
    let mut mode = 0;
    // SAFETY: 標準出力のハンドルを調べるだけ
    unsafe { GetConsoleMode(GetStdHandle(STD_OUTPUT_HANDLE), &mut mode) != 0 }
}

/// `sync ()` (Windows では何もしない)。
pub fn sync() {}

/// 論理ドライブの一覧。
pub fn read_mount_list(_errno: &mut Option<io::Error>) -> io::Result<Vec<MountEntry>> {
    quiet_errors();
    let mut buf = vec![0u16; 512];
    loop {
        // SAFETY: `buf` は書き込み可能で、長さを渡している
        let n = unsafe { GetLogicalDriveStringsW(buf.len() as u32, buf.as_mut_ptr()) } as usize;
        if n == 0 {
            return Err(io::Error::last_os_error());
        }
        if n < buf.len() {
            buf.truncate(n);
            break;
        }
        buf.resize(n + 1, 0);
    }
    let mut list = Vec::new();
    for root in buf.split(|&c| c == 0).filter(|r| !r.is_empty()) {
        let root_z: Vec<u16> = root.iter().copied().chain(Some(0)).collect();
        // SAFETY: `root_z` は NUL で終わる
        let drive_type = unsafe { GetDriveTypeW(root_z.as_ptr()) };
        let mut serial = 0u32;
        let mut fsname = [0u16; MAX_PATH as usize + 1];
        // SAFETY: 各バッファは書き込み可能で、長さを渡している
        let ok = unsafe {
            GetVolumeInformationW(
                root_z.as_ptr(),
                std::ptr::null_mut(),
                0,
                &mut serial,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fsname.as_mut_ptr(),
                fsname.len() as u32,
            )
        } != 0;
        let (fstype, dev) = if ok {
            (from_wide(&fsname), u64::from(serial))
        } else {
            (b"-".to_vec(), DEV_UNKNOWN)
        };
        let mountdir = from_wide(root);
        let devname = mountdir.strip_suffix(b"\\").unwrap_or(&mountdir).to_vec();
        let mut me = MountEntry::new(devname, mountdir, None, fstype, false, dev);
        me.remote = drive_type == DRIVE_REMOTE;
        list.push(me);
    }
    Ok(list)
}

/// `GetVolumePathNameW`: `p` を含むボリュームの根 (`C:\` 等)。
fn volume_path(p: &[u8]) -> io::Result<Vec<u8>> {
    let w = wide(p);
    let mut buf = vec![0u16; w.len().max(MAX_PATH as usize) + 1];
    // SAFETY: `w` は NUL で終わり、`buf` は書き込み可能
    if unsafe { GetVolumePathNameW(w.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(from_wide(&buf))
}

/// `get_fs_usage (file, ...)`。
pub fn fs_usage(p: &[u8]) -> io::Result<FsUsage> {
    quiet_errors();
    // ファイルの存在を先に調べる (GetVolumePathNameW は存在しないパスでも成功する)
    std::fs::metadata(osstr::from_bytes(p))?;
    let root = wide(&volume_path(p)?);
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    // SAFETY: `root` は NUL で終わり、各出力は書き込み可能
    if unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut avail, &mut total, &mut free) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(FsUsage {
        blocksize: 1,
        blocks: total,
        bfree: free,
        bavail: avail,
        bavail_top_bit_set: false,
        files: u64::MAX,
        ffree: u64::MAX,
    })
}

/// `find_mount_point (file, file_stat)` (`GetVolumePathNameW`)。
pub fn find_mount_point(file: &[u8], _file_stat: &Stat, utf8: bool) -> Option<Vec<u8>> {
    match volume_path(file) {
        Ok(p) => Some(p),
        Err(e) => {
            fsh_common::report_error(
                "df",
                format!(
                    "cannot find mount point for {}: {}",
                    shell_quote(file, Style::Always, utf8),
                    io_error_message(&e)
                ),
            );
            None
        }
    }
}
