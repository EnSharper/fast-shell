//! Unix (Linux・macOS) のファイル情報の取得。
//!
//! - Linux (glibc) はファイルの情報を GNU と同じく `statx` で取る (`--cached` に応じた
//!   `AT_STATX_*`、`AT_NO_AUTOMOUNT`、書式から求めたマスク)。カーネルが `statx` に対応しない場合は
//!   glibc が `fstatat64` で代わりに取る (生成時刻は無い)。i686 でも 64 ビットの値を取れる。
//! - macOS は `lstat`・`stat`・`fstat` (生成時刻は `st_birthtime`)。
//! - ファイルシステムの情報は Linux は `statfs64`、macOS は `statfs` (GNU と同じ)。

use std::ffi::{CStr, CString, OsStr};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};

use crate::args::Cached;
use crate::{FileStat, FsStat, Tm, Ts};

/// `stat` に失敗したときのメッセージの関数名 (`cannot statx 'f'`)。
#[cfg(target_os = "linux")]
pub const STAT_NAME: &str = "statx";
#[cfg(not(target_os = "linux"))]
pub const STAT_NAME: &str = "stat";

fn c_path(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| io::Error::from_raw_os_error(libc::ENOENT))
}

/// ファイル (`None` は標準入力) の情報を取る。
///
/// `mask` は statx に渡すマスク (`STATX_*`)。生成時刻は `mask` に `STATX_BTIME` があり、
/// 取れた場合だけ `Some`。
#[cfg(target_os = "linux")]
pub fn stat(name: Option<&OsStr>, follow: bool, cached: Cached, mask: u32) -> io::Result<FileStat> {
    let (fd, path, mut flags) = match name {
        None => (0, CString::default(), libc::AT_EMPTY_PATH),
        Some(name) => (
            libc::AT_FDCWD,
            c_path(name)?,
            if follow { 0 } else { libc::AT_SYMLINK_NOFOLLOW },
        ),
    };
    match cached {
        Cached::Always => flags |= libc::AT_STATX_DONT_SYNC,
        Cached::Never => flags |= libc::AT_STATX_FORCE_SYNC,
        Cached::Default => {}
    }
    if cached != Cached::Never {
        flags |= libc::AT_NO_AUTOMOUNT;
    }
    // SAFETY: statx は全フィールドが整数の構造体なので、0 で埋めた値は有効。
    let mut stx: libc::statx = unsafe { std::mem::zeroed() };
    // SAFETY: path は NUL で終わる有効な文字列、stx は書き込める statx。
    if unsafe { libc::statx(fd, path.as_ptr(), flags, mask, &mut stx) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let ts = |t: libc::statx_timestamp| Ts {
        sec: t.tv_sec,
        nsec: i64::from(t.tv_nsec),
    };
    Ok(FileStat {
        dev: makedev(stx.stx_dev_major, stx.stx_dev_minor),
        ino: stx.stx_ino,
        mode: u32::from(stx.stx_mode),
        nlink: u64::from(stx.stx_nlink),
        uid: stx.stx_uid,
        gid: stx.stx_gid,
        rdev: makedev(stx.stx_rdev_major, stx.stx_rdev_minor),
        // statx_to_stat と同じく off_t (符号付き) にする
        size: stx.stx_size as i64,
        blksize: i64::from(stx.stx_blksize),
        blocks: stx.stx_blocks,
        atime: ts(stx.stx_atime),
        mtime: ts(stx.stx_mtime),
        ctime: ts(stx.stx_ctime),
        btime: (stx.stx_mask & libc::STATX_BTIME != 0).then(|| ts(stx.stx_btime)),
    })
}

/// ファイル (`None` は標準入力) の情報を取る (macOS。`cached`・`mask` は使わない)。
#[cfg(not(target_os = "linux"))]
pub fn stat(
    name: Option<&OsStr>,
    follow: bool,
    _cached: Cached,
    _mask: u32,
) -> io::Result<FileStat> {
    // SAFETY: stat は全フィールドが整数の構造体なので、0 で埋めた値は有効。
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let r = match name {
        // SAFETY: st は書き込める stat。
        None => unsafe { libc::fstat(0, &mut st) },
        Some(name) => {
            let path = c_path(name)?;
            // SAFETY: path は NUL で終わる有効な文字列、st は書き込める stat。
            unsafe {
                if follow {
                    libc::stat(path.as_ptr(), &mut st)
                } else {
                    libc::lstat(path.as_ptr(), &mut st)
                }
            }
        }
    };
    if r != 0 {
        return Err(io::Error::last_os_error());
    }
    #[allow(
        clippy::unnecessary_cast,
        clippy::useless_conversion,
        reason = "型の幅がターゲットによって異なる"
    )]
    let fs = FileStat {
        dev: st.st_dev as u32 as u64,
        ino: st.st_ino as u64,
        mode: u32::from(st.st_mode),
        nlink: u64::from(st.st_nlink),
        uid: st.st_uid,
        gid: st.st_gid,
        rdev: st.st_rdev as u32 as u64,
        size: st.st_size as i64,
        blksize: i64::from(st.st_blksize),
        blocks: st.st_blocks as u64,
        atime: Ts {
            sec: st.st_atime as i64,
            nsec: st.st_atime_nsec as i64,
        },
        mtime: Ts {
            sec: st.st_mtime as i64,
            nsec: st.st_mtime_nsec as i64,
        },
        ctime: Ts {
            sec: st.st_ctime as i64,
            nsec: st.st_ctime_nsec as i64,
        },
        btime: None,
    };
    // gnulib の get_stat_birthtime と同じく、0 秒や範囲外のナノ秒は不明として扱う
    let (bsec, bnsec) = (st.st_birthtime as i64, st.st_birthtime_nsec as i64);
    let fs = FileStat {
        btime: (bsec != 0 && (0..1_000_000_000).contains(&bnsec)).then_some(Ts {
            sec: bsec,
            nsec: bnsec,
        }),
        ..fs
    };
    Ok(fs)
}

/// glibc の `makedev`。
#[cfg(target_os = "linux")]
fn makedev(major: u32, minor: u32) -> u64 {
    libc::makedev(major, minor)
}

/// デバイス番号の major (`major (dev)`)。
#[allow(
    clippy::unnecessary_cast,
    clippy::useless_conversion,
    reason = "dev_t の幅がターゲットによって異なる"
)]
pub fn major(dev: u64) -> u64 {
    #[cfg(target_os = "linux")]
    return u64::from(libc::major(dev as libc::dev_t));
    #[cfg(not(target_os = "linux"))]
    return u64::from(libc::major(dev as libc::dev_t) as u32);
}

/// デバイス番号の minor (`minor (dev)`)。
#[allow(
    clippy::unnecessary_cast,
    clippy::useless_conversion,
    reason = "dev_t の幅がターゲットによって異なる"
)]
pub fn minor(dev: u64) -> u64 {
    #[cfg(target_os = "linux")]
    return u64::from(libc::minor(dev as libc::dev_t));
    #[cfg(not(target_os = "linux"))]
    return u64::from(libc::minor(dev as libc::dev_t) as u32);
}

/// `fsid_t` (`int` 2 つ) を GNU と同じく 1 つの整数にする (`val[0]` が上位)。
fn fsid_value(words: [i32; 2]) -> u64 {
    (u64::from(words[0] as u32) << 32) | u64::from(words[1] as u32)
}

/// ファイルシステムの情報を取る (Linux は `statfs64`)。
#[cfg(target_os = "linux")]
#[allow(
    clippy::unnecessary_cast,
    clippy::useless_conversion,
    reason = "statfs64 のフィールドの幅がターゲットによって異なる"
)]
pub fn statfs(name: &OsStr) -> io::Result<FsStat> {
    let path = c_path(name)?;
    // SAFETY: statfs64 は全フィールドが整数の構造体なので、0 で埋めた値は有効。
    let mut sb: libc::statfs64 = unsafe { std::mem::zeroed() };
    // SAFETY: path は NUL で終わる有効な文字列、sb は書き込める statfs64。
    if unsafe { libc::statfs64(path.as_ptr(), &mut sb) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fsid_t は int 2 つだけの構造体 (フィールドが非公開のため読み替える)。
    let fsid: [i32; 2] = unsafe { std::mem::transmute_copy(&sb.f_fsid) };
    // f_type は long (`__fsword_t`)。GNU は uintmax_t に (符号拡張して) 変換して表示し、
    // 種類名の表は int の範囲で比べる
    let f_type = sb.f_type as i64;
    let type_name = match crate::fstype::name(f_type as u32) {
        Some(n) if f_type as i32 as i64 == f_type || f_type >> 32 == 0 => n.as_bytes().to_vec(),
        _ => format!("UNKNOWN (0x{:x})", sb.f_type as libc::c_ulong).into_bytes(),
    };
    Ok(FsStat {
        fsid: fsid_value(fsid),
        namelen: Some(sb.f_namelen as u64),
        ftype: Some(f_type as u64),
        type_name,
        blocks: sb.f_blocks as i64,
        bfree: sb.f_bfree as i64,
        bavail: sb.f_bavail as i64,
        bsize: sb.f_bsize as i64 as u64,
        frsize: sb.f_frsize as i64 as u64,
        files: sb.f_files as u64,
        ffree: sb.f_ffree as i64,
    })
}

/// ファイルシステムの情報を取る (macOS は `statfs`。種類名は `f_fstypename`、名前の長さは無い)。
#[cfg(not(target_os = "linux"))]
#[allow(
    clippy::unnecessary_cast,
    clippy::useless_conversion,
    reason = "statfs のフィールドの幅がターゲットによって異なる"
)]
pub fn statfs(name: &OsStr) -> io::Result<FsStat> {
    let path = c_path(name)?;
    // SAFETY: statfs は整数と文字の配列だけの構造体なので、0 で埋めた値は有効。
    let mut sb: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: path は NUL で終わる有効な文字列、sb は書き込める statfs。
    if unsafe { libc::statfs(path.as_ptr(), &mut sb) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fsid_t は int 2 つだけの構造体 (フィールドが非公開のため読み替える)。
    let fsid: [i32; 2] = unsafe { std::mem::transmute_copy(&sb.f_fsid) };
    let type_name: Vec<u8> = sb
        .f_fstypename
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    Ok(FsStat {
        fsid: fsid_value(fsid),
        namelen: None,
        ftype: Some(u64::from(sb.f_type as u32)),
        type_name,
        blocks: sb.f_blocks as i64,
        bfree: sb.f_bfree as i64,
        bavail: sb.f_bavail as i64,
        bsize: u64::from(sb.f_bsize as u32),
        frsize: 0,
        files: sb.f_files as u64,
        ffree: sb.f_ffree as i64,
    })
}

/// `uid` のユーザー名 (`getpwuid`)。
pub fn user_name(uid: u32) -> Option<Vec<u8>> {
    // SAFETY: getpwuid は静的な領域へのポインタか NULL を返す。次の呼び出しまでに複製する。
    unsafe {
        let pw = libc::getpwuid(uid as libc::uid_t);
        (!pw.is_null()).then(|| CStr::from_ptr((*pw).pw_name).to_bytes().to_vec())
    }
}

/// `gid` のグループ名 (`getgrgid`)。
pub fn group_name(gid: u32) -> Option<Vec<u8>> {
    // SAFETY: getgrgid は静的な領域へのポインタか NULL を返す。次の呼び出しまでに複製する。
    unsafe {
        let gr = libc::getgrgid(gid as libc::gid_t);
        (!gr.is_null()).then(|| CStr::from_ptr((*gr).gr_name).to_bytes().to_vec())
    }
}

/// `sec` を地方時に変換する (`localtime_r`)。変換できなければ `None`。
///
/// 32 ビットの `time_t` のターゲット (i686) では、範囲外の時刻は変換できない。
#[allow(
    clippy::unnecessary_cast,
    clippy::useless_conversion,
    reason = "time_t・tm_gmtoff の幅がターゲットによって異なる"
)]
pub fn localtime(sec: i64) -> Option<Tm> {
    extern "C" {
        fn tzset();
    }
    // localtime_r は tzset を呼ぶとは限らないため、最初の変換の前に一度だけ呼ぶ
    // (起動時ではなく時刻を表示するときに TZ を読む。GNU の human_time と同じ)
    static TZSET: std::sync::Once = std::sync::Once::new();
    // SAFETY: tzset は引数を取らず、環境変数 TZ を読むだけ。
    TZSET.call_once(|| unsafe { tzset() });
    let t = libc::time_t::try_from(sec).ok()?;
    // SAFETY: tm は整数とポインタだけの構造体なので、0 で埋めた値は有効。
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: t と tm は有効な領域。
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return None;
    }
    Some(Tm {
        year: i64::from(tm.tm_year) + 1900,
        mon: tm.tm_mon as u32 + 1,
        mday: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        min: tm.tm_min as u32,
        sec: tm.tm_sec as u32,
        gmtoff: tm.tm_gmtoff as i64,
        // SAFETY: tm_zone は NULL か、localtime_r が設定した NUL で終わる文字列。
        zone_minus: !tm.tm_zone.is_null() && unsafe { *tm.tm_zone } == b'-' as libc::c_char,
    })
}

/// シンボリックリンクの内容 (`areadlink_with_size`)。
pub fn read_link(name: &OsStr) -> io::Result<Vec<u8>> {
    Ok(std::fs::read_link(name)?.into_os_string().into_vec())
}

/// SELinux のセキュリティコンテキスト (`getfilecon`・`lgetfilecon`)。
#[cfg(target_os = "linux")]
pub fn security_context(name: &OsStr, follow: bool) -> io::Result<Vec<u8>> {
    let path = c_path(name)?;
    let attr = c"security.selinux";
    let get = |buf: &mut [u8]| {
        let (p, n) = (buf.as_mut_ptr().cast(), buf.len());
        // SAFETY: path・attr は NUL で終わる有効な文字列、buf は n バイト書き込める。
        unsafe {
            if follow {
                libc::getxattr(path.as_ptr(), attr.as_ptr(), p, n)
            } else {
                libc::lgetxattr(path.as_ptr(), attr.as_ptr(), p, n)
            }
        }
    };
    let mut buf = vec![0u8; 256];
    let mut n = get(&mut buf);
    if n < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ERANGE) {
        let size = get(&mut []);
        if size < 0 {
            return Err(io::Error::last_os_error());
        }
        buf = vec![0u8; size as usize + 1];
        n = get(&mut buf);
    }
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    if n == 0 {
        return Err(io::Error::from_raw_os_error(libc::EOPNOTSUPP));
    }
    buf.truncate(n as usize);
    if let Some(end) = buf.iter().position(|&b| b == 0) {
        buf.truncate(end);
    }
    Ok(buf)
}

/// SELinux に対応しないため常に失敗する (GNU の SELinux の代替と同じく `ENOTSUP`)。
#[cfg(not(target_os = "linux"))]
pub fn security_context(_name: &OsStr, _follow: bool) -> io::Result<Vec<u8>> {
    Err(io::Error::from_raw_os_error(libc::ENOTSUP))
}

/// SELinux が有効か (libselinux の `is_selinux_enabled` と同じく、selinuxfs が
/// `/sys/fs/selinux` にマウントされているかで判断する)。
#[cfg(target_os = "linux")]
pub fn selinux_enabled() -> bool {
    const SELINUX_MAGIC: u32 = 0xf97c_ff8c;
    // SAFETY: statfs64 は全フィールドが整数の構造体なので、0 で埋めた値は有効。
    let mut sb: libc::statfs64 = unsafe { std::mem::zeroed() };
    // SAFETY: パスは NUL で終わる有効な文字列、sb は書き込める statfs64。
    let r = unsafe { libc::statfs64(c"/sys/fs/selinux".as_ptr(), &mut sb) };
    // i686 では f_type が int のため、下位 32 ビットで比べる
    r == 0 && sb.f_type as u32 == SELINUX_MAGIC
}

/// SELinux に対応しない。
#[cfg(not(target_os = "linux"))]
pub fn selinux_enabled() -> bool {
    false
}

/// マウントの一覧の 1 項目 (gnulib の `struct mount_entry` の必要な部分)。
pub struct MountEntry {
    pub devname: Vec<u8>,
    pub mountdir: Vec<u8>,
    pub dummy: bool,
}

/// gnulib の `ME_DUMMY` (Linux)。
#[cfg(target_os = "linux")]
fn me_dummy(fstype: &[u8]) -> bool {
    matches!(
        fstype,
        b"autofs"
            | b"proc"
            | b"subfs"
            | b"debugfs"
            | b"devpts"
            | b"fusectl"
            | b"fuse.portal"
            | b"mqueue"
            | b"rpc_pipefs"
            | b"sysfs"
            | b"devfs"
            | b"kernfs"
            | b"ignore"
            | b"none"
    )
}

/// gnulib の `unescape_tab` (`\ooo` を 1 バイトに戻す)。
#[cfg(target_os = "linux")]
fn unescape(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\'
            && i + 3 < s.len()
            && (b'0'..=b'3').contains(&s[i + 1])
            && (b'0'..=b'7').contains(&s[i + 2])
            && (b'0'..=b'7').contains(&s[i + 3])
        {
            out.push(((s[i + 1] - b'0') << 6) | ((s[i + 2] - b'0') << 3) | (s[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    out
}

/// マウントの一覧を読む (gnulib の `read_file_system_list`。Linux は `/proc/self/mountinfo`、
/// 読めなければ `/proc/mounts`)。macOS では bind マウントが無いため空にする。
#[cfg(target_os = "linux")]
pub fn mount_list() -> io::Result<Vec<MountEntry>> {
    if let Ok(data) = std::fs::read("/proc/self/mountinfo") {
        let mut list = Vec::new();
        for line in data.split(|&b| b == b'\n') {
            let fields: Vec<&[u8]> = line.split(|&b| b == b' ').collect();
            let Some(dash) = fields.iter().position(|f| *f == b"-") else {
                continue;
            };
            if fields.len() < 5 || fields.len() < dash + 3 {
                continue;
            }
            list.push(MountEntry {
                devname: unescape(fields[dash + 2]),
                mountdir: unescape(fields[4]),
                dummy: me_dummy(&unescape(fields[dash + 1])),
            });
        }
        return Ok(list);
    }
    let data = std::fs::read("/proc/mounts")?;
    let mut list = Vec::new();
    for line in data.split(|&b| b == b'\n') {
        let fields: Vec<&[u8]> = line.split(|&b| b == b' ' || b == b'\t').collect();
        if fields.len() < 4 {
            continue;
        }
        let bind = fields[3].split(|&b| b == b',').any(|o| o == b"bind");
        let fstype = unescape(fields[2]);
        list.push(MountEntry {
            devname: unescape(fields[0]),
            mountdir: unescape(fields[1]),
            dummy: me_dummy(&fstype) && !(fstype == b"none" && bind),
        });
    }
    Ok(list)
}

/// macOS には bind マウントが無いため空の一覧を返す。
#[cfg(not(target_os = "linux"))]
pub fn mount_list() -> io::Result<Vec<MountEntry>> {
    Ok(Vec::new())
}

/// 作業ディレクトリを保存する (gnulib の `save_cwd`)。
///
/// gnulib と同じく、まず `.` を検索用に開き (Linux は `O_PATH`。読めないディレクトリでも開ける)、
/// 開けなければ `getcwd` の名前を覚える。
pub enum SavedCwd {
    Fd(std::os::fd::OwnedFd),
    Name(std::path::PathBuf),
}

impl SavedCwd {
    pub fn save() -> io::Result<SavedCwd> {
        use std::os::fd::FromRawFd;
        #[cfg(target_os = "linux")]
        let flags = libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC;
        #[cfg(not(target_os = "linux"))]
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC;
        // SAFETY: パスは NUL で終わる有効な文字列。
        let fd = unsafe { libc::open(c".".as_ptr(), flags) };
        if fd >= 0 {
            // SAFETY: fd は今開いた、ほかに所有者のいない記述子。
            return Ok(SavedCwd::Fd(unsafe {
                std::os::fd::OwnedFd::from_raw_fd(fd)
            }));
        }
        std::env::current_dir().map(SavedCwd::Name)
    }

    /// 保存した作業ディレクトリに戻る (`restore_cwd`)。
    pub fn restore(&self) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        match self {
            SavedCwd::Fd(fd) => {
                // SAFETY: fd は開いているディレクトリ。
                if unsafe { libc::fchdir(fd.as_raw_fd()) } == 0 {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                }
            }
            SavedCwd::Name(name) => std::env::set_current_dir(name),
        }
    }
}
