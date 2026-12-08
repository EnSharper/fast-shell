//! ファイルの情報の取得 (Unix のみ): Linux の `statx` と、装置番号の分解。
//!
//! - [`statx`]: `statx` を呼ぶ。カーネルが対応しない (`ENOSYS`) か、古い Docker などの seccomp が
//!   `EPERM` で拒む場合は `None` を返し、呼び出し側が `fstatat` などに戻す (Linux のみ)。
//! - [`statx_or_fstatat`]: [`statx`] が使えなければ、glibc の `statx_generic` と同じく
//!   `fstatat64` の結果から `struct statx` を作る (`stx_mask` は `STATX_BASIC_STATS` で、生成時刻は
//!   無い。`AT_STATX_FORCE_SYNC`・`AT_STATX_DONT_SYNC` は `EINVAL`。Linux のみ)。
//! - [`major`]・[`minor`]・[`makedev`]: 装置番号の分解と組み立て (`major`・`minor`・`makedev`)。
//!
//! GNU は glibc の `statx` をそのまま呼ぶ。glibc は `ENOSYS` のときだけ `fstatat64` で代わりに取り、
//! seccomp の `EPERM` ではエラーにする (GNU は `Operation not permitted` を表示する)。fast-shell は
//! std と同じく、`EPERM` のときに不正な引数での `statx` が `EFAULT` になるかで seccomp に拒まれて
//! いるかを見分け、拒まれていれば `fstatat64` に戻す。
//!
//! ただし 32 ビットの glibc (2.39) では `fstatat64` も内部で `statx` を使う (`internal-stat.h` の
//! `FSTATAT_USE_STATX`。`fstatat64` のシステムコールに戻るのは `-ENOSYS` のときだけ) ため、seccomp の
//! `EPERM` では `fstatat64` も同じ `EPERM` で失敗し、GNU と同じ結果になる。`fstatat64` に戻して
//! 情報を取れるのは x86-64・aarch64 などの 64 ビットだけ。

#[cfg(target_os = "linux")]
use std::ffi::{c_int, CStr};
#[cfg(target_os = "linux")]
use std::io;

/// `statx (0, NULL, 0, STATX_ALL, NULL)` が `EFAULT` になるか (seccomp などで拒まれていないか)。
/// 結果は覚えておく (std の `try_statx` と同じ判定)。
#[cfg(target_os = "linux")]
fn statx_available() -> bool {
    use std::sync::OnceLock;
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        // SAFETY: 不正な引数で呼び、カーネルが EFAULT を返すかを見るだけ (何も書き込まれない)。
        let r = unsafe {
            libc::statx(
                0,
                std::ptr::null(),
                0,
                libc::STATX_ALL,
                std::ptr::null_mut(),
            )
        };
        r != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EFAULT)
    })
}

/// `statx (dirfd, path, flags, mask)`。
///
/// 成功すれば `Some(Ok(stx))`、失敗すれば `Some(Err(e))`。`statx` を使えない場合 (`ENOSYS`、または
/// seccomp などに `EPERM` で拒まれた場合) は `None` を返す (呼び出し側は `fstatat` などに戻す)。
#[cfg(target_os = "linux")]
pub fn statx(
    dirfd: c_int,
    path: &CStr,
    flags: c_int,
    mask: u32,
) -> Option<io::Result<libc::statx>> {
    // SAFETY: statx は全フィールドが整数の構造体なので、0 で埋めた値は有効。
    let mut stx: libc::statx = unsafe { std::mem::zeroed() };
    // SAFETY: path は NUL で終わる有効な文字列、stx は書き込める statx。
    let r = unsafe { libc::statx(dirfd, path.as_ptr(), flags, mask, &mut stx) };
    if r == 0 {
        return Some(Ok(stx));
    }
    let e = io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::ENOSYS) => None,
        // 古い Docker・seccomp は statx を EPERM で拒むことがある。std と同じく、不正な引数での
        // 呼び出しが EFAULT になるか (statx が本当に使えるか) で見分ける
        Some(libc::EPERM) if !statx_available() => None,
        _ => Some(Err(e)),
    }
}

/// [`statx`] と同じ。`statx` を使えなければ `fstatat64` で取り、glibc の `statx_generic` と同じく
/// `struct statx` に詰める (`stx_mask` は `STATX_BASIC_STATS`。`mask` は使わず、生成時刻は無い)。
///
/// 戻した場合、`flags` に `AT_SYMLINK_NOFOLLOW`・`AT_NO_AUTOMOUNT`・`AT_EMPTY_PATH` 以外のフラグ
/// (`AT_STATX_FORCE_SYNC`・`AT_STATX_DONT_SYNC` を含む) があれば `EINVAL` (glibc 2.39 の
/// `statx_generic` と同じ。GNU の `stat --cached=never` も、カーネルが `statx` に対応しなければ
/// `Invalid argument` で失敗する)。
///
/// glibc の `statx` はカーネルの `ENOSYS` を自分で `statx_generic` に戻すので、glibc では
/// `fstatat64` に戻すのは seccomp の `EPERM` のときだけになる。32 ビットの glibc では `fstatat64` も
/// 内部で `statx` を使うため、戻しても同じ `EPERM` で失敗する (GNU と同じ。64 ビットでは取れる)。
///
/// # Errors
///
/// `statx` (戻した場合は `fstatat64`) が失敗した場合。
#[cfg(target_os = "linux")]
pub fn statx_or_fstatat(
    dirfd: c_int,
    path: &CStr,
    flags: c_int,
    mask: u32,
) -> io::Result<libc::statx> {
    match statx(dirfd, path, flags, mask) {
        Some(r) => r,
        None => statx_generic(dirfd, path, flags),
    }
}

/// glibc の `statx_generic` (`fstatat64` の結果を `struct statx` に詰める)。
///
/// 32 ビットの glibc の `fstatat64` は内部で `statx` を呼ぶので、seccomp が `statx` を `EPERM` で
/// 拒む環境ではここも `EPERM` で失敗する。
#[cfg(target_os = "linux")]
#[allow(
    clippy::unnecessary_cast,
    clippy::useless_conversion,
    reason = "stat64 のフィールドの幅がターゲットによって異なる"
)]
fn statx_generic(dirfd: c_int, path: &CStr, flags: c_int) -> io::Result<libc::statx> {
    #[cfg(not(target_env = "gnu"))]
    use libc::{fstatat as fstatat64, stat as stat64};
    #[cfg(target_env = "gnu")]
    use libc::{fstatat64, stat64};

    // glibc の supported_flags (AT_STATX_SYNC_AS_STAT は 0)
    const SUPPORTED: c_int = libc::AT_SYMLINK_NOFOLLOW
        | libc::AT_NO_AUTOMOUNT
        | libc::AT_EMPTY_PATH
        | libc::AT_STATX_SYNC_AS_STAT;
    if flags & !SUPPORTED != 0 {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    // SAFETY: stat64 は全フィールドが整数の構造体なので、0 で埋めた値は有効。
    let mut st: stat64 = unsafe { std::mem::zeroed() };
    // SAFETY: path は NUL で終わる有効な文字列、st は書き込める stat64。
    if unsafe { fstatat64(dirfd, path.as_ptr(), &mut st, flags) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let ts = |sec: i64, nsec: i64| {
        // SAFETY: statx_timestamp は全フィールドが整数の構造体なので、0 で埋めた値は有効
        // (予約のフィールドは非公開なので、0 で埋めてから公開のフィールドを書く)。
        let mut t: libc::statx_timestamp = unsafe { std::mem::zeroed() };
        t.tv_sec = sec;
        t.tv_nsec = nsec as u32;
        t
    };
    // SAFETY: statx は全フィールドが整数の構造体なので、0 で埋めた値は有効。
    let mut stx: libc::statx = unsafe { std::mem::zeroed() };
    stx.stx_mask = libc::STATX_BASIC_STATS;
    stx.stx_blksize = st.st_blksize as u32;
    stx.stx_nlink = st.st_nlink as u32;
    stx.stx_uid = st.st_uid;
    stx.stx_gid = st.st_gid;
    stx.stx_mode = st.st_mode as u16;
    stx.stx_ino = st.st_ino as u64;
    stx.stx_size = st.st_size as u64;
    stx.stx_blocks = st.st_blocks as u64;
    stx.stx_atime = ts(st.st_atime as i64, st.st_atime_nsec as i64);
    stx.stx_mtime = ts(st.st_mtime as i64, st.st_mtime_nsec as i64);
    stx.stx_ctime = ts(st.st_ctime as i64, st.st_ctime_nsec as i64);
    let rdev = st.st_rdev as u64;
    let dev = st.st_dev as u64;
    stx.stx_rdev_major = major(rdev) as u32;
    stx.stx_rdev_minor = minor(rdev) as u32;
    stx.stx_dev_major = major(dev) as u32;
    stx.stx_dev_minor = minor(dev) as u32;
    Ok(stx)
}

/// 装置番号の major (`major (dev)`)。
#[allow(
    clippy::unnecessary_cast,
    clippy::useless_conversion,
    reason = "dev_t と major の戻り値の幅がターゲットによって異なる"
)]
#[must_use]
pub fn major(dev: u64) -> u64 {
    u64::from(libc::major(dev as libc::dev_t) as u32)
}

/// 装置番号の minor (`minor (dev)`)。
#[allow(
    clippy::unnecessary_cast,
    clippy::useless_conversion,
    reason = "dev_t と minor の戻り値の幅がターゲットによって異なる"
)]
#[must_use]
pub fn minor(dev: u64) -> u64 {
    u64::from(libc::minor(dev as libc::dev_t) as u32)
}

/// major と minor から装置番号を組み立てる (glibc の `makedev`。`statx` の `stx_dev_*` などに使う)。
#[cfg(target_os = "linux")]
#[allow(
    clippy::useless_conversion,
    reason = "dev_t の幅がターゲットによって異なる"
)]
#[must_use]
pub fn makedev(major: u32, minor: u32) -> u64 {
    u64::from(libc::makedev(major, minor))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn major_minor() {
        #[cfg(target_os = "linux")]
        {
            let dev = makedev(259, 0x12345);
            assert_eq!(major(dev), 259);
            assert_eq!(minor(dev), 0x12345);
            assert_eq!(makedev(8, 1), 0x801);
            assert_eq!((major(0x801), minor(0x801)), (8, 1));
        }
        assert_eq!((major(0), minor(0)), (0, 0));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn statx_matches_fallback() {
        use std::os::unix::fs::MetadataExt;
        let dir = std::ffi::CString::new(env!("CARGO_MANIFEST_DIR")).unwrap();
        let meta = std::fs::metadata(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mask = libc::STATX_BASIC_STATS;
        let stx = statx_or_fstatat(libc::AT_FDCWD, &dir, 0, mask).unwrap();
        let generic = statx_generic(libc::AT_FDCWD, &dir, libc::AT_NO_AUTOMOUNT).unwrap();
        for s in [&stx, &generic] {
            assert_eq!(s.stx_ino, meta.ino());
            assert_eq!(makedev(s.stx_dev_major, s.stx_dev_minor), meta.dev());
            assert_eq!(u32::from(s.stx_mode), meta.mode());
            assert_eq!(s.stx_mtime.tv_sec, meta.mtime());
            assert_eq!(i64::from(s.stx_mtime.tv_nsec), meta.mtime_nsec());
            assert_eq!(s.stx_mask & mask, mask);
        }
        assert_eq!(generic.stx_mask, mask);
        // 存在しない名前はエラー
        let e = statx_or_fstatat(libc::AT_FDCWD, c"/nonexistent-fsh-statx", 0, mask).unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::ENOENT));
        let e = statx_generic(libc::AT_FDCWD, c"/nonexistent-fsh-statx", 0).unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::ENOENT));
        // statx だけのフラグは EINVAL (glibc の statx_generic と同じ)
        for flags in [
            libc::AT_STATX_FORCE_SYNC,
            libc::AT_STATX_DONT_SYNC,
            libc::AT_SYMLINK_FOLLOW,
        ] {
            let e = statx_generic(libc::AT_FDCWD, &dir, flags).unwrap_err();
            assert_eq!(e.raw_os_error(), Some(libc::EINVAL));
        }
        // AT_EMPTY_PATH で記述子そのもの
        let f = std::fs::File::open(env!("CARGO_MANIFEST_DIR")).unwrap();
        let fd = std::os::fd::AsRawFd::as_raw_fd(&f);
        let s = statx_or_fstatat(fd, c"", libc::AT_EMPTY_PATH, mask).unwrap();
        assert_eq!(s.stx_ino, meta.ino());
        let s = statx_generic(fd, c"", libc::AT_EMPTY_PATH).unwrap();
        assert_eq!(s.stx_ino, meta.ino());
    }
}
