//! libc の関数と型のうち、ファイルの大きさ・i ノード番号・時刻が 64 ビットの版 (Unix のみ)。
//!
//! 32 ビットの glibc では、libc クレートの `stat`・`fstatat` などは 32 ビットの大きさ・i ノード番号の
//! 版 (LFS でない版) に、`stat64`・`fstatat64`・`utimensat`・`localtime_r` などは 32 ビットの `time_t`
//! の版に結び付く。前者は 2 GiB 以上のファイルなどで、後者は 2038-01-19 03:14:07 UTC より後の時刻の
//! ファイルで `EOVERFLOW` になる (中身や時刻を使わない `lstat` だけの処理も失敗する)。GNU coreutils は
//! `_FILE_OFFSET_BITS=64`・`_TIME_BITS=64` でビルドされ、どちらも起きない。
//!
//! このモジュールの名前は、32 ビットの glibc では `_TIME_BITS=64` のときに C のヘッダーが結び付ける
//! 関数 (glibc 2.34 で加わった `__fstatat64_time64`・`__utimensat64`・`__localtime64_r` など) を指す。
//! それ以外では libc クレートの関数と型そのもの (64 ビットの glibc では `stat64` など) で、呼び出す
//! 関数もシステムコールも変わらない。
//!
//! 開くときの `open`・`openat` も、32 ビットの glibc では 2 GiB 以上のファイルを開ける版 (`open64`・
//! `openat64`) にしている (x86-64 では同じ関数)。
//!
//! ファイルを開くときや、時刻・ファイルの情報を扱うときは、libc クレートの関数を直接使わず、こちらを使う。
//! `.github/scripts/check-linux-binaries.sh` が、i686 の実行ファイルに 32 ビットの版への参照が
//! 残っていないかを調べる。
//!
//! 古いカーネルに 64 ビットの時刻のシステムコール (`statx`・`utimensat_time64` など) が無ければ
//! (`ENOSYS`)、glibc が 32 ビットの版に戻す。seccomp が `statx` を `EPERM` で拒む環境では、glibc は
//! 戻さずに失敗する (32 ビットの版の `fstatat64` も同じ。GNU とも同じ)。

use std::io;

#[cfg(all(target_os = "linux", target_env = "gnu", target_pointer_width = "32"))]
pub use gnu32::{
    clock_getres, clock_gettime, clock_settime, fstat, fstatat, futimens, gmtime_r, localtime_r,
    lstat, mktime, settimeofday, stat, stat_t, time_t, timegm, timespec, timeval, utimensat,
};
#[cfg(all(
    target_os = "linux",
    target_env = "gnu",
    not(target_pointer_width = "32")
))]
pub use libc::{
    clock_getres, clock_gettime, clock_settime, fstat64 as fstat, fstatat64 as fstatat, futimens,
    gmtime_r, localtime_r, lstat64 as lstat, mktime, settimeofday, stat64 as stat,
    stat64 as stat_t, time_t, timegm, timespec, timeval, utimensat,
};
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub use libc::{
    clock_getres, clock_gettime, fstat, fstatat, futimens, gmtime_r, localtime_r, lstat, mktime,
    settimeofday, stat, stat as stat_t, time_t, timegm, timespec, timeval, utimensat,
};

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub use libc::{open, openat};
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub use libc::{open64 as open, openat64 as openat};

/// 秒とナノ秒 (`UTIME_NOW`・`UTIME_OMIT` を含む) から `struct timespec` を作る。
///
/// # Errors
///
/// `sec` が `time_t` に収まらない場合 (`time_t` が 32 ビットの環境だけ。`EOVERFLOW`)。
#[allow(
    clippy::useless_conversion,
    clippy::unnecessary_cast,
    reason = "time_t・tv_nsec の幅がターゲットによって異なる"
)]
pub fn new_timespec(sec: i64, nsec: i64) -> io::Result<timespec> {
    // SAFETY: timespec は整数だけなので、0 で埋めた値は有効 (詰め物のあるターゲットがあるため、
    // 構造体の式では作らない)。
    let mut ts: timespec = unsafe { std::mem::zeroed() };
    ts.tv_sec = sec
        .try_into()
        .map_err(|_| io::Error::from_raw_os_error(libc::EOVERFLOW))?;
    ts.tv_nsec = nsec as _;
    Ok(ts)
}

/// 32 ビットの glibc の `_TIME_BITS=64` の関数と型。
#[cfg(all(target_os = "linux", target_env = "gnu", target_pointer_width = "32"))]
#[expect(non_camel_case_types, reason = "libc クレートの型と同じ名前にする")]
mod gnu32 {
    use std::ffi::{c_char, c_int, c_void};

    // 下の構造体の詰め物の位置はリトルエンディアンのもの (対象の 32 ビットの Linux は i686 だけ)
    #[cfg(target_endian = "big")]
    compile_error!("time64 の構造体はリトルエンディアンだけに対応している");

    pub type time_t = i64;

    /// glibc の `struct __timespec64`。
    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    pub struct timespec {
        pub tv_sec: time_t,
        pub tv_nsec: i32,
        _pad: i32,
    }

    /// glibc の `struct __timeval64`。
    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    pub struct timeval {
        pub tv_sec: time_t,
        pub tv_usec: i64,
    }

    /// glibc の `struct __stat64_t64` (`bits/struct_stat_time64_helper.h`)。
    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    pub struct stat_t {
        pub st_dev: u64,
        pub st_ino: u64,
        pub st_mode: libc::mode_t,
        pub st_nlink: u32,
        pub st_uid: libc::uid_t,
        pub st_gid: libc::gid_t,
        pub st_rdev: u64,
        pub st_size: i64,
        pub st_blksize: i32,
        pub st_blocks: i64,
        pub st_atime: time_t,
        pub st_atime_nsec: i32,
        _pad_atime: i32,
        pub st_mtime: time_t,
        pub st_mtime_nsec: i32,
        _pad_mtime: i32,
        pub st_ctime: time_t,
        pub st_ctime_nsec: i32,
        _pad_ctime: i32,
    }

    extern "C" {
        #[link_name = "__stat64_time64"]
        pub fn stat(path: *const c_char, buf: *mut stat_t) -> c_int;
        #[link_name = "__lstat64_time64"]
        pub fn lstat(path: *const c_char, buf: *mut stat_t) -> c_int;
        #[link_name = "__fstat64_time64"]
        pub fn fstat(fd: c_int, buf: *mut stat_t) -> c_int;
        #[link_name = "__fstatat64_time64"]
        pub fn fstatat(dirfd: c_int, path: *const c_char, buf: *mut stat_t, flags: c_int) -> c_int;
        #[link_name = "__utimensat64"]
        pub fn utimensat(
            dirfd: c_int,
            path: *const c_char,
            times: *const timespec,
            flags: c_int,
        ) -> c_int;
        #[link_name = "__futimens64"]
        pub fn futimens(fd: c_int, times: *const timespec) -> c_int;
        #[link_name = "__localtime64_r"]
        pub fn localtime_r(t: *const time_t, tm: *mut libc::tm) -> *mut libc::tm;
        #[link_name = "__gmtime64_r"]
        pub fn gmtime_r(t: *const time_t, tm: *mut libc::tm) -> *mut libc::tm;
        #[link_name = "__mktime64"]
        pub fn mktime(tm: *mut libc::tm) -> time_t;
        #[link_name = "__timegm64"]
        pub fn timegm(tm: *mut libc::tm) -> time_t;
        #[link_name = "__clock_gettime64"]
        pub fn clock_gettime(clock: libc::clockid_t, ts: *mut timespec) -> c_int;
        #[link_name = "__clock_getres64"]
        pub fn clock_getres(clock: libc::clockid_t, ts: *mut timespec) -> c_int;
        #[link_name = "__clock_settime64"]
        pub fn clock_settime(clock: libc::clockid_t, ts: *const timespec) -> c_int;
        #[link_name = "__settimeofday64"]
        pub fn settimeofday(tv: *const timeval, tz: *const c_void) -> c_int;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    /// 構造体のメンバーの位置が合っているか (std の `metadata` と比べる)、2038 年より後の時刻を
    /// 読み書きできるか。
    #[test]
    #[allow(
        clippy::unnecessary_cast,
        clippy::useless_conversion,
        reason = "stat のフィールドの幅がターゲットによって異なる"
    )]
    fn stat_and_utimens() {
        let path = std::env::temp_dir().join(format!("fsh-time64-{}", std::process::id()));
        let f = std::fs::File::create(&path).unwrap();
        f.set_len(3 << 30).unwrap();
        let name = CString::new(path.as_os_str().as_bytes()).unwrap();

        let times = [
            new_timespec(2_300_000_001, 123_456_789).unwrap(),
            new_timespec(2_300_000_002, 987_654_321).unwrap(),
        ];
        // SAFETY: name は NUL で終わる有効な文字列、times は 2 要素の配列。
        assert_eq!(0, unsafe {
            utimensat(libc::AT_FDCWD, name.as_ptr(), times.as_ptr(), 0)
        });
        let check = |st: &stat_t| {
            let m = std::fs::metadata(&path).unwrap();
            assert_eq!(st.st_dev as u64, m.dev());
            assert_eq!(st.st_ino as u64, m.ino());
            assert_eq!(st.st_mode as u32, m.mode());
            assert_eq!(st.st_nlink as u64, m.nlink());
            assert_eq!(st.st_uid as u32, m.uid());
            assert_eq!(st.st_gid as u32, m.gid());
            assert_eq!(st.st_size as u64, 3 << 30);
            assert_eq!(st.st_blksize as u64, m.blksize());
            assert_eq!(st.st_blocks as u64, m.blocks());
            assert_eq!(
                (st.st_atime as i64, st.st_atime_nsec as i64),
                (m.atime(), m.atime_nsec())
            );
            assert_eq!(
                (st.st_mtime as i64, st.st_mtime_nsec as i64),
                (m.mtime(), m.mtime_nsec())
            );
            assert_eq!(
                (st.st_ctime as i64, st.st_ctime_nsec as i64),
                (m.ctime(), m.ctime_nsec())
            );
        };
        // SAFETY: stat_t は整数だけの構造体なので、0 で埋めた値は有効。
        let mut st: stat_t = unsafe { std::mem::zeroed() };
        // SAFETY: name は NUL で終わる有効な文字列、st は書き込める領域。
        assert_eq!(0, unsafe { stat(name.as_ptr(), &mut st) });
        check(&st);
        assert_eq!(st.st_mtime as i64, 2_300_000_002);
        // ナノ秒の精度はファイルシステムによる
        // SAFETY: 同上。
        assert_eq!(0, unsafe { lstat(name.as_ptr(), &mut st) });
        check(&st);
        // SAFETY: 同上。
        assert_eq!(0, unsafe {
            fstatat(libc::AT_FDCWD, name.as_ptr(), &mut st, 0)
        });
        check(&st);

        let times = [
            new_timespec(2_400_000_000, 0).unwrap(),
            new_timespec(2_400_000_001, 0).unwrap(),
        ];
        // SAFETY: f は開いた記述子、times は 2 要素の配列。
        assert_eq!(0, unsafe { futimens(f.as_raw_fd(), times.as_ptr()) });
        // SAFETY: f は開いた記述子、st は書き込める領域。
        assert_eq!(0, unsafe { fstat(f.as_raw_fd(), &mut st) });
        check(&st);
        assert_eq!(st.st_mtime as i64, 2_400_000_001);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    #[allow(
        clippy::unnecessary_cast,
        reason = "time_t・tv_nsec の幅がターゲットによって異なる"
    )]
    fn clocks() {
        let mut ts = new_timespec(0, -1).unwrap();
        // SAFETY: ts は書き込める timespec。
        assert_eq!(0, unsafe { clock_gettime(libc::CLOCK_REALTIME, &mut ts) });
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        assert!((now - ts.tv_sec as i64).abs() <= 60);
        assert!((0..1_000_000_000).contains(&(ts.tv_nsec as i64)));
        ts = new_timespec(-1, -1).unwrap();
        // SAFETY: 同上。
        assert_eq!(0, unsafe { clock_getres(libc::CLOCK_REALTIME, &mut ts) });
        assert_eq!(ts.tv_sec as i64, 0);
        assert!((1..1_000_000_000).contains(&(ts.tv_nsec as i64)));
    }
}
