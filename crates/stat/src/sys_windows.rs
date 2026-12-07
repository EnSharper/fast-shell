//! Windows のファイル情報の取得 (合理的な近似)。
//!
//! - ファイルの情報は `GetFileInformationByHandle` で取る。デバイス番号はボリュームの
//!   シリアル番号、i ノード番号はファイルインデックス、モードは gnulib の Windows 用の `stat` と
//!   同じ規則で属性から作る (読み取り専用なら書き込みの権限を落とす。`.exe` 等は実行可能)。
//! - 生成時刻は作成日時。ブロック数はサイズを 512 バイト単位に切り上げた値。
//! - 所有者・グループの ID は 0 (名前は見つからない扱い)。
//! - ファイルシステムの情報は `GetDiskFreeSpaceW`・`GetVolumeInformationW` で取る。
//! - 地方時は Windows のタイムゾーンの設定で変換する (環境変数 `TZ` は見ない)。

use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;

use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDiskFreeSpaceW, GetFileInformationByHandle, GetFullPathNameW,
    GetVolumeInformationW, GetVolumePathNameW, BY_HANDLE_FILE_INFORMATION,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
};
use windows_sys::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
};

use crate::args::Cached;
use crate::{FileStat, FsStat, Tm, Ts};

pub const STAT_NAME: &str = "stat";

/// 1601-01-01 から 1970-01-01 までの 100 ナノ秒単位の数。
const EPOCH_DIFF: i64 = 116_444_736_000_000_000;

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn filetime_to_ticks(ft: FILETIME) -> i64 {
    ((u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)) as i64
}

fn ticks_to_ts(ticks: i64) -> Ts {
    let t = ticks - EPOCH_DIFF;
    Ts {
        sec: t.div_euclid(10_000_000),
        nsec: t.rem_euclid(10_000_000) * 100,
    }
}

fn is_exec_name(name: &OsStr) -> bool {
    let s = name.to_string_lossy().to_ascii_lowercase();
    [".bat", ".cmd", ".com", ".exe"]
        .iter()
        .any(|e| s.ends_with(e))
}

/// ファイル (`None` は標準入力) の情報を取る。
pub fn stat(
    name: Option<&OsStr>,
    follow: bool,
    _cached: Cached,
    _mask: u32,
) -> io::Result<FileStat> {
    let file;
    let handle = match name {
        None => {
            file = fsh_common::stdin_file()?;
            file.as_raw_handle()
        }
        Some(name) => {
            let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
            if !follow {
                flags |= FILE_FLAG_OPEN_REPARSE_POINT;
            }
            file = OpenOptions::new()
                .access_mode(0)
                .custom_flags(flags)
                .open(name)?;
            file.as_raw_handle()
        }
    };
    // SAFETY: 構造体は整数だけなので 0 で埋めた値は有効。
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: handle は開いているファイル、info は書き込める構造体。
    if unsafe { GetFileInformationByHandle(handle as _, &mut info) } == 0 {
        // パイプ等は情報を取れないため FIFO として扱う
        return Ok(FileStat {
            mode: fsh_common::filemode::S_IFIFO | 0o600,
            nlink: 1,
            blksize: 4096,
            ..FileStat::default()
        });
    }
    let attr = info.dwFileAttributes;
    let size = ((u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow)) as i64;
    let mode = if attr & FILE_ATTRIBUTE_REPARSE_POINT != 0 && !follow {
        fsh_common::filemode::S_IFLNK | 0o777
    } else if attr & FILE_ATTRIBUTE_DIRECTORY != 0 {
        let mut m = fsh_common::filemode::S_IFDIR | 0o555;
        if attr & FILE_ATTRIBUTE_READONLY == 0 {
            m |= 0o222;
        }
        m
    } else {
        let mut m = fsh_common::filemode::S_IFREG | 0o444;
        if attr & FILE_ATTRIBUTE_READONLY == 0 {
            m |= 0o222;
        }
        if name.is_some_and(is_exec_name) {
            m |= 0o111;
        }
        m
    };
    Ok(FileStat {
        dev: u64::from(info.dwVolumeSerialNumber),
        ino: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        mode,
        nlink: u64::from(info.nNumberOfLinks),
        uid: 0,
        gid: 0,
        rdev: 0,
        size,
        blksize: 4096,
        blocks: (size.max(0) as u64).div_ceil(512),
        atime: ticks_to_ts(filetime_to_ticks(info.ftLastAccessTime)),
        mtime: ticks_to_ts(filetime_to_ticks(info.ftLastWriteTime)),
        ctime: ticks_to_ts(filetime_to_ticks(info.ftLastWriteTime)),
        btime: Some(ticks_to_ts(filetime_to_ticks(info.ftCreationTime))),
    })
}

/// Windows にはデバイス番号の major・minor が無いため 0。
pub fn major(_dev: u64) -> u64 {
    0
}

/// Windows にはデバイス番号の major・minor が無いため、値そのもの。
pub fn minor(dev: u64) -> u64 {
    dev
}

/// `name` を含むボリュームのルート (`C:\` 等)。
pub fn volume_root(name: &OsStr) -> io::Result<Vec<u16>> {
    let w = wide(name);
    // ボリュームのルートは完全なパスより長くならないため、その長さで確保する
    // SAFETY: w は NUL で終わる文字列。バッファを渡さずに必要な長さだけを求める。
    let full =
        unsafe { GetFullPathNameW(w.as_ptr(), 0, std::ptr::null_mut(), std::ptr::null_mut()) };
    if full == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buf = vec![0u16; full as usize + 1];
    // SAFETY: w は NUL で終わる文字列、buf は buf.len() 文字書き込める。
    if unsafe { GetVolumePathNameW(w.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    buf.truncate(end + 1);
    Ok(buf)
}

/// ファイルシステムの情報を取る。
pub fn statfs(name: &OsStr) -> io::Result<FsStat> {
    std::fs::metadata(name)?;
    let root = volume_root(name)?;
    let (mut spc, mut bps, mut free_clusters, mut total_clusters) = (0u32, 0u32, 0u32, 0u32);
    // SAFETY: root は NUL で終わる文字列、各引数は書き込める u32。
    if unsafe {
        GetDiskFreeSpaceW(
            root.as_ptr(),
            &mut spc,
            &mut bps,
            &mut free_clusters,
            &mut total_clusters,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // GetDiskFreeSpaceW のクラスタ数は 32 ビットで頭打ちになるため、容量はバイト数で取って
    // クラスタのサイズで割る (呼び出し元が使える量はクォータを反映する)
    let (mut avail_bytes, mut total_bytes, mut free_bytes) = (0u64, 0u64, 0u64);
    // SAFETY: root は NUL で終わる文字列、各引数は書き込める u64。
    if unsafe {
        GetDiskFreeSpaceExW(
            root.as_ptr(),
            &mut avail_bytes,
            &mut total_bytes,
            &mut free_bytes,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let (mut serial, mut maxlen, mut flags) = (0u32, 0u32, 0u32);
    let mut fsname = [0u16; 64];
    // SAFETY: root は NUL で終わる文字列、各バッファは指定した長さだけ書き込める。
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            std::ptr::null_mut(),
            0,
            &mut serial,
            &mut maxlen,
            &mut flags,
            fsname.as_mut_ptr(),
            fsname.len() as u32,
        )
    };
    let type_name = if ok != 0 {
        let end = fsname.iter().position(|&c| c == 0).unwrap_or(fsname.len());
        String::from_utf16_lossy(&fsname[..end]).into_bytes()
    } else {
        b"?".to_vec()
    };
    let cluster = (u64::from(spc) * u64::from(bps)).max(1);
    let blocks = |bytes: u64| (bytes / cluster) as i64;
    Ok(FsStat {
        fsid: u64::from(serial),
        namelen: Some(u64::from(maxlen)),
        ftype: None,
        type_name,
        blocks: blocks(total_bytes),
        bfree: blocks(free_bytes),
        bavail: blocks(avail_bytes),
        bsize: cluster,
        frsize: cluster,
        files: 0,
        ffree: 0,
    })
}

/// Windows にはユーザー ID が無いため常に `None`。
pub fn user_name(_uid: u32) -> Option<Vec<u8>> {
    None
}

/// Windows にはグループ ID が無いため常に `None`。
pub fn group_name(_gid: u32) -> Option<Vec<u8>> {
    None
}

/// `sec` を地方時に変換する (Windows のタイムゾーンの設定。夏時間はその日付の規則による)。
pub fn localtime(sec: i64) -> Option<Tm> {
    let ticks = sec.checked_mul(10_000_000)?.checked_add(EPOCH_DIFF)?;
    if ticks < 0 {
        return None;
    }
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    // SAFETY: 構造体は整数だけなので 0 で埋めた値は有効。
    let mut utc: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: 構造体は整数だけなので 0 で埋めた値は有効。
    let mut local: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: 構造体は整数だけなので 0 で埋めた値は有効。
    let mut lft: FILETIME = unsafe { std::mem::zeroed() };
    // SAFETY: 各ポインタは有効な構造体を指す。
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
            || SystemTimeToFileTime(&local, &mut lft) == 0
        {
            return None;
        }
    }
    let gmtoff = (filetime_to_ticks(lft) - ticks) / 10_000_000;
    Some(Tm {
        year: i64::from(local.wYear),
        mon: u32::from(local.wMonth),
        mday: u32::from(local.wDay),
        hour: u32::from(local.wHour),
        min: u32::from(local.wMinute),
        sec: u32::from(local.wSecond),
        gmtoff,
        zone_minus: false,
    })
}

/// シンボリックリンクの内容。
pub fn read_link(name: &OsStr) -> io::Result<Vec<u8>> {
    let target = std::fs::read_link(name)?;
    Ok(fsh_common::osstr::to_bytes(target.as_os_str()).into_owned())
}

/// SELinux に対応しないため常に失敗する (`Operation not supported`)。
pub fn security_context(_name: &OsStr, _follow: bool) -> io::Result<Vec<u8>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Operation not supported",
    ))
}

/// SELinux に対応しない。
pub fn selinux_enabled() -> bool {
    false
}
