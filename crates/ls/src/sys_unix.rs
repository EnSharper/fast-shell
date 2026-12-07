//! Unix (Linux・macOS) のシステムの呼び出し。
//!
//! - ディレクトリは `opendir`・`readdir` (Linux は `readdir64`) で読み、項目の情報はディレクトリの
//!   記述子からの相対で取る (Linux は GNU と同じく `statx`、それ以外は `fstatat`)。GNU は
//!   `dir/name` のパスで取るが、結果は同じ。
//! - ACL の有無は gnulib の `file_has_acl` と同じく `listxattr` で、セキュリティコンテキストは
//!   libselinux の `getfilecon` と同じく拡張属性 `security.selinux` で調べる (Linux のみ)。
//! - ロケールは GNU と同じく `setlocale (LC_ALL, "")` で設定し、名前の比較 (`strcoll`) と
//!   `LC_TIME` の判定 (`hard_locale`) に使う。

use std::ffi::{CStr, CString};
use std::io;

use crate::{FileKind, Stat, TimeType, Ts};

fn c_path(name: &[u8]) -> io::Result<CString> {
    CString::new(name).map_err(|_| io::Error::from_raw_os_error(libc::ENOENT))
}

/// 開いたディレクトリ (`DIR *`)。
pub struct Dir {
    dirp: *mut libc::DIR,
}

/// ディレクトリの 1 項目。
pub struct Entry<'a> {
    pub name: &'a [u8],
    pub kind: FileKind,
}

impl Dir {
    /// `opendir`。
    pub fn open(name: &[u8]) -> io::Result<Dir> {
        let path = c_path(name)?;
        // SAFETY: path は NUL で終わる有効な文字列。
        let dirp = unsafe { libc::opendir(path.as_ptr()) };
        if dirp.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Dir { dirp })
    }

    fn fd(&self) -> libc::c_int {
        // SAFETY: dirp は開いているディレクトリ。
        unsafe { libc::dirfd(self.dirp) }
    }

    /// 次の項目 (`readdir`)。終わりなら `None`。
    pub fn read(&mut self) -> Option<io::Result<Entry<'_>>> {
        // SAFETY: errno の位置は有効。readdir の失敗と終わりを区別するために 0 にする。
        unsafe { *errno_location() = 0 };
        #[cfg(target_os = "linux")]
        // SAFETY: dirp は開いているディレクトリ。
        let ent = unsafe { libc::readdir64(self.dirp) };
        #[cfg(not(target_os = "linux"))]
        // SAFETY: dirp は開いているディレクトリ。
        let ent = unsafe { libc::readdir(self.dirp) };
        if ent.is_null() {
            let e = io::Error::last_os_error();
            return match e.raw_os_error() {
                Some(0) | None => None,
                Some(_) => Some(Err(e)),
            };
        }
        // SAFETY: ent は readdir が返した有効な項目で、次の readdir まで有効。d_name は NUL で終わる。
        let (name, d_type) = unsafe {
            (
                CStr::from_ptr((*ent).d_name.as_ptr()).to_bytes(),
                (*ent).d_type,
            )
        };
        let kind = match d_type {
            libc::DT_BLK => FileKind::BlockDev,
            libc::DT_CHR => FileKind::CharDev,
            libc::DT_DIR => FileKind::Directory,
            libc::DT_FIFO => FileKind::Fifo,
            libc::DT_LNK => FileKind::SymbolicLink,
            libc::DT_REG => FileKind::Normal,
            libc::DT_SOCK => FileKind::Sock,
            _ => FileKind::Unknown,
        };
        Some(Ok(Entry { name, kind }))
    }

    /// ディレクトリ自身の (デバイス番号, i ノード番号) (`fstat`)。
    pub fn dev_ino(&self) -> io::Result<(u64, u64)> {
        let st = stat_raw(self.fd(), None, 0, TimeType::Mtime)?;
        Ok((st.dev, st.ino))
    }

    /// `closedir`。
    pub fn close(mut self) -> io::Result<()> {
        let dirp = std::mem::replace(&mut self.dirp, std::ptr::null_mut());
        // SAFETY: dirp は開いているディレクトリで、ここで一度だけ閉じる。
        if unsafe { libc::closedir(dirp) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        if !self.dirp.is_null() {
            // SAFETY: dirp は開いているディレクトリ (close で閉じていない)。
            unsafe { libc::closedir(self.dirp) };
        }
    }
}

#[cfg(target_os = "linux")]
fn errno_location() -> *mut libc::c_int {
    // SAFETY: __errno_location は常にこのスレッドの errno を指す有効なポインタを返す。
    unsafe { libc::__errno_location() }
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
fn errno_location() -> *mut libc::c_int {
    // SAFETY: __error は常にこのスレッドの errno を指す有効なポインタを返す。
    unsafe { libc::__error() }
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd"
)))]
fn errno_location() -> *mut libc::c_int {
    // SAFETY: __errno は常にこのスレッドの errno を指す有効なポインタを返す。
    unsafe { libc::__errno() }
}

/// `dir` (`None` は今のディレクトリ) からの相対の `name` の情報を取る。`follow` ならシンボリック
/// リンクをたどる。時刻は `time` の種類だけを取る (生成時刻を取れなければ `None`)。
pub fn stat_at(dir: Option<&Dir>, name: &[u8], follow: bool, time: TimeType) -> io::Result<Stat> {
    let fd = dir.map_or(libc::AT_FDCWD, Dir::fd);
    let flags = if follow { 0 } else { libc::AT_SYMLINK_NOFOLLOW };
    stat_raw(fd, Some(name), flags, time)
}

#[cfg(target_os = "linux")]
fn stat_raw(
    fd: libc::c_int,
    name: Option<&[u8]>,
    flags: libc::c_int,
    time: TimeType,
) -> io::Result<Stat> {
    // `name` が無ければ記述子そのもの (`fstat`)
    let (path, flags) = match name {
        Some(name) => (c_path(name)?, flags | libc::AT_NO_AUTOMOUNT),
        None => (CString::default(), flags | libc::AT_EMPTY_PATH),
    };
    let mask = libc::STATX_BASIC_STATS
        | if time == TimeType::Btime {
            libc::STATX_BTIME
        } else {
            0
        };
    // SAFETY: statx は全フィールドが整数の構造体なので、0 で埋めた値は有効。
    let mut stx: libc::statx = unsafe { std::mem::zeroed() };
    // SAFETY: path は NUL で終わる有効な文字列、stx は書き込める statx。
    if unsafe { libc::statx(fd, path.as_ptr(), flags, mask, &mut stx) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let ts = |t: libc::statx_timestamp| Ts {
        sec: t.tv_sec,
        nsec: t.tv_nsec as i32,
    };
    let when = match time {
        TimeType::Mtime => Some(ts(stx.stx_mtime)),
        TimeType::Ctime => Some(ts(stx.stx_ctime)),
        TimeType::Atime => Some(ts(stx.stx_atime)),
        TimeType::Btime => (stx.stx_mask & libc::STATX_BTIME != 0).then(|| ts(stx.stx_btime)),
    };
    Ok(Stat {
        dev: libc::makedev(stx.stx_dev_major, stx.stx_dev_minor),
        ino: stx.stx_ino,
        mode: u32::from(stx.stx_mode),
        nlink: u64::from(stx.stx_nlink),
        uid: stx.stx_uid,
        gid: stx.stx_gid,
        rdev: libc::makedev(stx.stx_rdev_major, stx.stx_rdev_minor),
        size: stx.stx_size as i64,
        blocks: stx.stx_blocks,
        when,
    })
}

#[cfg(not(target_os = "linux"))]
#[allow(
    clippy::unnecessary_cast,
    clippy::useless_conversion,
    reason = "型の幅がターゲットによって異なる"
)]
fn stat_raw(
    fd: libc::c_int,
    name: Option<&[u8]>,
    flags: libc::c_int,
    time: TimeType,
) -> io::Result<Stat> {
    // SAFETY: stat は全フィールドが整数の構造体なので、0 で埋めた値は有効。
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let r = if let Some(name) = name {
        let path = c_path(name)?;
        // SAFETY: path は NUL で終わる有効な文字列、st は書き込める stat。
        unsafe { libc::fstatat(fd, path.as_ptr(), &mut st, flags) }
    } else {
        // SAFETY: fd は開いている記述子、st は書き込める stat。
        unsafe { libc::fstat(fd, &mut st) }
    };
    if r != 0 {
        return Err(io::Error::last_os_error());
    }
    let when = match time {
        TimeType::Mtime => Some(Ts {
            sec: st.st_mtime as i64,
            nsec: st.st_mtime_nsec as i32,
        }),
        TimeType::Ctime => Some(Ts {
            sec: st.st_ctime as i64,
            nsec: st.st_ctime_nsec as i32,
        }),
        TimeType::Atime => Some(Ts {
            sec: st.st_atime as i64,
            nsec: st.st_atime_nsec as i32,
        }),
        TimeType::Btime => birthtime(&st),
    };
    Ok(Stat {
        dev: st.st_dev as u64,
        ino: st.st_ino as u64,
        mode: u32::from(st.st_mode),
        nlink: st.st_nlink as u64,
        uid: st.st_uid,
        gid: st.st_gid,
        rdev: st.st_rdev as u64,
        size: st.st_size as i64,
        blocks: st.st_blocks as u64,
        when,
    })
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
#[allow(clippy::unnecessary_cast, reason = "型の幅がターゲットによって異なる")]
fn birthtime(st: &libc::stat) -> Option<Ts> {
    // gnulib の get_stat_birthtime と同じく、0 秒や範囲外のナノ秒は不明として扱う
    let (sec, nsec) = (st.st_birthtime as i64, st.st_birthtime_nsec as i64);
    (sec != 0 && (0..1_000_000_000).contains(&nsec)).then_some(Ts {
        sec,
        nsec: nsec as i32,
    })
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd"
)))]
fn birthtime(_st: &libc::stat) -> Option<Ts> {
    None
}

/// シンボリックリンクの内容 (`areadlink_with_size`)。
pub fn read_link_at(dir: Option<&Dir>, name: &[u8]) -> io::Result<Vec<u8>> {
    let fd = dir.map_or(libc::AT_FDCWD, Dir::fd);
    let path = c_path(name)?;
    let mut buf = vec![0u8; 256];
    loop {
        // SAFETY: path は NUL で終わる有効な文字列、buf は buf.len() バイト書き込める。
        let n = unsafe { libc::readlinkat(fd, path.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        let n = n as usize;
        if n < buf.len() {
            buf.truncate(n);
            return Ok(buf);
        }
        buf.resize(buf.len() * 2, 0);
    }
}

/// `errno_unsupported`: 対応していないことを表すエラーか。
pub fn errno_unsupported(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)
    ) || e.raw_os_error() == Some(libc::EOPNOTSUPP)
}

/// SELinux のセキュリティコンテキスト (`getfilecon`・`lgetfilecon`)。
#[cfg(target_os = "linux")]
pub fn getfilecon(name: &[u8], deref: bool) -> io::Result<Vec<u8>> {
    let path = c_path(name)?;
    let attr = c"security.selinux";
    let get = |buf: &mut [u8]| {
        let (p, n) = (buf.as_mut_ptr().cast(), buf.len());
        // SAFETY: path・attr は NUL で終わる有効な文字列、buf は n バイト書き込める。
        unsafe {
            if deref {
                libc::getxattr(path.as_ptr(), attr.as_ptr(), p, n)
            } else {
                libc::lgetxattr(path.as_ptr(), attr.as_ptr(), p, n)
            }
        }
    };
    let mut buf = vec![0u8; 255];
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
        return Err(io::Error::from_raw_os_error(libc::ENOTSUP));
    }
    buf.truncate(n as usize);
    if let Some(end) = buf.iter().position(|&b| b == 0) {
        buf.truncate(end);
    }
    Ok(buf)
}

/// SELinux に対応しない (GNU の代替と同じく `ENOTSUP`)。
#[cfg(not(target_os = "linux"))]
pub fn getfilecon(_name: &[u8], _deref: bool) -> io::Result<Vec<u8>> {
    Err(io::Error::from_raw_os_error(libc::ENOTSUP))
}

/// `getfilecon` が無いことを表すエラーか (`ENODATA`)。
pub fn is_enodata(e: &io::Error) -> bool {
    #[cfg(target_os = "linux")]
    return e.raw_os_error() == Some(libc::ENODATA);
    #[cfg(not(target_os = "linux"))]
    return e.raw_os_error() == Some(libc::ENOATTR);
}

/// 拡張属性の名前の一覧 (`listxattr`・`llistxattr`。NUL で区切った並び)。
#[cfg(target_os = "linux")]
pub fn list_xattr(name: &[u8], follow: bool) -> io::Result<Vec<u8>> {
    let path = c_path(name)?;
    let list = |buf: &mut [u8]| {
        let (p, n) = (buf.as_mut_ptr().cast(), buf.len());
        // SAFETY: path は NUL で終わる有効な文字列、buf は n バイト書き込める (n が 0 なら大きさだけを問い合わせる)。
        unsafe {
            if follow {
                libc::listxattr(path.as_ptr(), p, n)
            } else {
                libc::llistxattr(path.as_ptr(), p, n)
            }
        }
    };
    let mut buf = vec![0u8; 152];
    loop {
        let n = list(&mut buf);
        if n >= 0 {
            buf.truncate(n as usize);
            return Ok(buf);
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::ERANGE) {
            return Err(e);
        }
        let size = list(&mut []);
        if size < 0 {
            return Err(io::Error::last_os_error());
        }
        buf.resize((buf.len() + buf.len() / 2).max(size as usize), 0);
    }
}

/// 拡張属性の一覧は取らない (Linux 以外)。
#[cfg(not(target_os = "linux"))]
pub fn list_xattr(_name: &[u8], _follow: bool) -> io::Result<Vec<u8>> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

/// 拡張属性の一覧 `list` に `attr` があるか。
pub fn xattr_listed(list: &[u8], attr: &[u8]) -> bool {
    list.split(|&c| c == 0).any(|a| a == attr)
}

/// `getfilecon` の「属性が無い」エラー。
pub fn enodata() -> io::Error {
    #[cfg(target_os = "linux")]
    return io::Error::from_raw_os_error(libc::ENODATA);
    #[cfg(not(target_os = "linux"))]
    return io::Error::from_raw_os_error(libc::ENOATTR);
}

/// gnulib の `file_has_acl` の結果 (`n` は 1・0・-1、`errno` は呼び出し後の `errno`)。
pub struct Acl {
    pub n: i8,
    pub errno: Option<io::Error>,
}

impl Acl {
    fn yes(b: bool) -> Acl {
        Acl {
            n: i8::from(b),
            errno: None,
        }
    }

    /// `- acl_errno_valid (errno)`: 対応しないことを表すエラーなら 0、それ以外は -1。
    #[cfg(target_os = "linux")]
    fn from_err(e: io::Error) -> Acl {
        let valid = !matches!(
            e.raw_os_error(),
            Some(libc::EBUSY | libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)
        ) && e.raw_os_error() != Some(libc::EOPNOTSUPP);
        Acl {
            n: if valid { -1 } else { 0 },
            errno: Some(e),
        }
    }
}

/// 拡張属性の一覧から自明でない ACL があるか (gnulib の `file_has_acl` の後半)。
#[cfg(target_os = "linux")]
pub fn acl_from_list(list: &[u8], name: &[u8], is_dir: bool) -> Acl {
    if xattr_listed(list, b"system.nfs4_acl") {
        return match c_path(name) {
            Ok(p) => nfs4_acl_nontrivial(&p),
            Err(e) => Acl::from_err(e),
        };
    }
    Acl::yes(
        xattr_listed(list, b"system.posix_acl_access")
            || (is_dir && xattr_listed(list, b"system.posix_acl_default")),
    )
}

/// ACL を調べない (Linux 以外)。
#[cfg(not(target_os = "linux"))]
pub fn acl_from_list(_list: &[u8], _name: &[u8], _is_dir: bool) -> Acl {
    Acl::yes(false)
}

/// 自明でない ACL があるか (gnulib の `file_has_acl` の Linux の `listxattr` による判定)。
#[cfg(target_os = "linux")]
pub fn file_has_acl(name: &[u8], is_dir: bool) -> Acl {
    match list_xattr(name, true) {
        Ok(list) => acl_from_list(&list, name, is_dir),
        Err(e) => Acl::from_err(e),
    }
}

/// NFSv4 の ACL が自明でないか (gnulib の `acl_nfs4_nontrivial`)。壊れていれば -1 (`EINVAL`)。
#[cfg(target_os = "linux")]
fn nfs4_acl_nontrivial(path: &CStr) -> Acl {
    let mut buf = [0u8; 4 * 2 * (6 + 6 + 7)];
    // SAFETY: path・名前は NUL で終わる有効な文字列、buf は buf.len() バイト書き込める。
    let r = unsafe {
        libc::getxattr(
            path.as_ptr(),
            c"system.nfs4_acl".as_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    if r < 0 {
        let e = io::Error::last_os_error();
        return match e.raw_os_error() {
            Some(libc::ENODATA) => Acl::yes(false),
            Some(libc::ERANGE) => Acl::yes(true),
            _ => Acl::from_err(e),
        };
    }
    match nfs4_parse(&buf[..r as usize]) {
        Some(b) => Acl::yes(b),
        None => Acl {
            n: -1,
            errno: Some(io::Error::from_raw_os_error(libc::EINVAL)),
        },
    }
}

/// NFSv4 の ACL (XDR) が自明でないか。壊れていれば `None`。
#[cfg(target_os = "linux")]
fn nfs4_parse(data: &[u8]) -> Option<bool> {
    let word = |i: usize| -> Option<u32> {
        let b = data.get(i.checked_mul(4)?..i.checked_mul(4)?.checked_add(4)?)?;
        Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    let num_aces = word(0)?;
    if num_aces > 6 {
        return Some(true);
    }
    let mut pos: usize = 1;
    let mut found = 0u32;
    for _ in 0..num_aces {
        let (ty, flag, wholen) = (word(pos)?, word(pos + 1)?, word(pos + 3)?);
        pos += 4;
        if ty > 1 || flag & !0x40 != 0 {
            return Some(true);
        }
        let start = pos.checked_mul(4)?;
        let wholen = wholen as usize;
        let words = wholen.div_ceil(4);
        let who = data.get(start..start.checked_add(wholen)?)?;
        if data.len() < start.checked_add(words.checked_mul(4)?)? {
            return None;
        }
        let who2 = match who {
            b"OWNER@" => 0,
            b"GROUP@" => 2,
            b"EVERYONE@" => 4,
            _ => return Some(true),
        };
        let bit = 1u32 << (who2 | ty);
        if found & bit != 0 {
            return Some(true);
        }
        found |= bit;
        pos += words;
    }
    Some(false)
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
    #[allow(
        clippy::unnecessary_cast,
        reason = "f_type の幅がターゲットによって異なる"
    )]
    let ty = sb.f_type as u32;
    r == 0 && ty == SELINUX_MAGIC
}

/// SELinux に対応しない。
#[cfg(not(target_os = "linux"))]
pub fn selinux_enabled() -> bool {
    false
}

/// ACL を調べない (macOS 等。GNU も ACL の支援が無ければ 0)。
#[cfg(not(target_os = "linux"))]
pub fn file_has_acl(_name: &[u8], _is_dir: bool) -> Acl {
    Acl::yes(false)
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

/// デバイス番号の major。
#[allow(
    clippy::unnecessary_cast,
    clippy::useless_conversion,
    reason = "dev_t の幅がターゲットによって異なる"
)]
pub fn major(dev: u64) -> u64 {
    u64::from(libc::major(dev as libc::dev_t) as u32)
}

/// デバイス番号の minor。
#[allow(
    clippy::unnecessary_cast,
    clippy::useless_conversion,
    reason = "dev_t の幅がターゲットによって異なる"
)]
pub fn minor(dev: u64) -> u64 {
    u64::from(libc::minor(dev as libc::dev_t) as u32)
}

/// 標準出力の端末の幅 (`TIOCGWINSZ`)。端末でないか取れなければ `None`。
pub fn terminal_width() -> Option<u64> {
    // SAFETY: winsize は整数だけの構造体なので 0 で埋めた値は有効。
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    // SAFETY: ws は書き込める winsize。
    let r = unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &mut ws) };
    (r >= 0 && ws.ws_col > 0).then_some(u64::from(ws.ws_col))
}

/// 標準出力が端末か (`isatty`)。
pub fn stdout_isatty() -> bool {
    // SAFETY: isatty は記述子を調べるだけ。
    unsafe { libc::isatty(1) == 1 }
}

/// ホスト名 (`xgethostname`)。取れなければ空。
pub fn hostname() -> Vec<u8> {
    let mut buf = vec![0u8; 256];
    // SAFETY: buf は buf.len() バイト書き込める。
    if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
        return Vec::new();
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    buf.truncate(n);
    buf
}

/// ロケールの状態。
pub struct Locale {
    /// 文字コードが UTF-8 か (`MB_CUR_MAX > 1`)。
    pub utf8: bool,
    /// 名前の比較に `strcoll` が要るか (`LC_COLLATE` が C・POSIX・C.UTF-8 ならバイトの比較と同じ)。
    pub use_strcoll: bool,
    /// `hard_locale (LC_TIME)`。
    pub time_hard: bool,
}

/// `setlocale (LC_ALL, "")` をしてロケールの状態を返す。
pub fn init_locale() -> Locale {
    // SAFETY: 起動直後の単一スレッドで呼ぶ。引数は NUL で終わる有効な文字列。
    unsafe { libc::setlocale(libc::LC_ALL, c"".as_ptr()) };
    let name = |cat| {
        // SAFETY: setlocale (cat, NULL) は今のロケール名 (NUL で終わる) か NULL を返す。
        unsafe {
            let p = libc::setlocale(cat, std::ptr::null());
            if p.is_null() {
                b"C".to_vec()
            } else {
                CStr::from_ptr(p).to_bytes().to_vec()
            }
        }
    };
    let is_c = |n: &[u8]| n == b"C" || n == b"POSIX";
    let collate = name(libc::LC_COLLATE);
    // SAFETY: nl_langinfo は NUL で終わる文字列を返す。
    let codeset = unsafe { CStr::from_ptr(libc::nl_langinfo(libc::CODESET)) };
    let codeset = codeset.to_bytes();
    Locale {
        utf8: codeset.eq_ignore_ascii_case(b"UTF-8") || codeset.eq_ignore_ascii_case(b"utf8"),
        use_strcoll: !(is_c(&collate) || collate == b"C.UTF-8" || collate == b"C.utf8"),
        time_hard: !is_c(&name(libc::LC_TIME)),
    }
}

/// `strcoll`。失敗 (`errno` が設定される) すれば `Err`。
pub fn strcoll(a: &[u8], b: &[u8]) -> Result<std::cmp::Ordering, io::Error> {
    let (Ok(a), Ok(b)) = (CString::new(a), CString::new(b)) else {
        return Ok(a.cmp(b));
    };
    // SAFETY: errno の位置は有効。
    unsafe { *errno_location() = 0 };
    // SAFETY: a・b は NUL で終わる有効な文字列。
    let r = unsafe { libc::strcoll(a.as_ptr(), b.as_ptr()) };
    // SAFETY: errno の位置は有効。
    let e = unsafe { *errno_location() };
    if e != 0 {
        return Err(io::Error::from_raw_os_error(e));
    }
    Ok(r.cmp(&0))
}

/// `fnmatch (pattern, name, period ? FNM_PERIOD : 0) == 0`。
pub fn fnmatch(pattern: &[u8], name: &[u8], period: bool) -> bool {
    let (Ok(p), Ok(n)) = (CString::new(pattern), CString::new(name)) else {
        return false;
    };
    let flags = if period { libc::FNM_PERIOD } else { 0 };
    // SAFETY: p・n は NUL で終わる有効な文字列。
    unsafe { libc::fnmatch(p.as_ptr(), n.as_ptr(), flags) == 0 }
}

/// `EOVERFLOW` か (`readdir` の失敗で読み続けるか)。
pub fn is_eoverflow(e: &io::Error) -> bool {
    e.raw_os_error() == Some(libc::EOVERFLOW)
}

/// `ENOENT` か `ELOOP` か。
pub fn is_enoent_or_eloop(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ELOOP))
}

/// gnulib の `canonicalize_filename_mode (name, CAN_MISSING)`: シンボリックリンクをたどった絶対パス
/// (存在しない部分はそのまま。20 個を超えるリンクの循環は、同じ所に戻ったところでたどるのをやめる)。
/// 失敗すれば `None`。
pub fn canonicalize(name: &[u8]) -> Option<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    let mut rname: Vec<u8> = Vec::new();
    if name.first() != Some(&b'/') {
        let cwd = std::env::current_dir().ok()?;
        rname = cwd.as_os_str().as_bytes().to_vec();
    }
    let mut rest: Vec<u8> = name.to_vec();
    let mut num_links = 0;
    let mut seen: std::collections::HashSet<(Vec<u8>, Vec<u8>)> = std::collections::HashSet::new();
    let mut start = 0;
    loop {
        while start < rest.len() && rest[start] == b'/' {
            start += 1;
        }
        if start >= rest.len() {
            break;
        }
        let end = rest[start..]
            .iter()
            .position(|&c| c == b'/')
            .map_or(rest.len(), |p| start + p);
        let comp = &rest[start..end];
        if comp == b"." {
            start = end;
            continue;
        }
        if comp == b".." {
            if let Some(p) = rname.iter().rposition(|&c| c == b'/') {
                rname.truncate(p);
            }
            start = end;
            continue;
        }
        let parent_len = rname.len();
        rname.push(b'/');
        rname.extend_from_slice(comp);
        let path = std::path::Path::new(std::ffi::OsStr::from_bytes(&rname));
        let Ok(target) = std::fs::read_link(path) else {
            start = end;
            continue;
        };
        if num_links < 20 {
            num_links += 1;
        } else if !seen.insert((rname[..parent_len].to_vec(), rest[start..].to_vec())) {
            start = end;
            continue;
        }
        let target = target.as_os_str().as_bytes();
        let mut new_rest = target.to_vec();
        new_rest.extend_from_slice(&rest[end..]);
        rest = new_rest;
        start = 0;
        if target.first() == Some(&b'/') {
            rname.clear();
        } else {
            rname.truncate(parent_len);
        }
    }
    if rname.is_empty() {
        rname.push(b'/');
    }
    Some(rname)
}

/// `t` を地方時に変換して `tm` に書く (`localtime_r`)。変換できなければ偽。
///
/// タイムゾーンの略称は前と同じなら書き換えない (ファイルごとに確保しない)。
#[allow(
    clippy::useless_conversion,
    reason = "time_t・tm_gmtoff の幅がターゲットによって異なる"
)]
pub fn localtime_into(t: i64, tm: &mut fsh_common::datetime::tm::Tm) -> bool {
    let Some(t): Option<libc::time_t> = t.try_into().ok() else {
        return false;
    };
    // SAFETY: struct tm は整数とポインタだけなので、0 で埋めた値は有効。
    let mut c: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: t と c は有効な領域を指す。
    if unsafe { libc::localtime_r(&t, &mut c) }.is_null() {
        return false;
    }
    tm.sec = c.tm_sec;
    tm.min = c.tm_min;
    tm.hour = c.tm_hour;
    tm.mday = c.tm_mday;
    tm.mon = c.tm_mon;
    tm.year = c.tm_year;
    tm.wday = c.tm_wday;
    tm.yday = c.tm_yday;
    tm.isdst = c.tm_isdst;
    tm.gmtoff = i64::from(c.tm_gmtoff);
    let zone: &[u8] = if c.tm_zone.is_null() {
        b""
    } else {
        // SAFETY: tm_zone は localtime_r が設定した NUL で終わる文字列。
        unsafe { CStr::from_ptr(c.tm_zone) }.to_bytes()
    };
    if tm.zone != zone {
        tm.zone.clear();
        tm.zone.extend_from_slice(zone);
    }
    true
}

/// ロケールの月の略称 (`nl_langinfo (ABMON_1 + i)`)。
pub fn abmon() -> Option<[Vec<u8>; 12]> {
    const ITEMS: [libc::nl_item; 12] = [
        libc::ABMON_1,
        libc::ABMON_2,
        libc::ABMON_3,
        libc::ABMON_4,
        libc::ABMON_5,
        libc::ABMON_6,
        libc::ABMON_7,
        libc::ABMON_8,
        libc::ABMON_9,
        libc::ABMON_10,
        libc::ABMON_11,
        libc::ABMON_12,
    ];
    Some(ITEMS.map(|item| {
        // SAFETY: nl_langinfo は NUL で終わる文字列を返す (次の呼び出しまでに複製する)。
        unsafe { CStr::from_ptr(libc::nl_langinfo(item)) }
            .to_bytes()
            .to_vec()
    }))
}
