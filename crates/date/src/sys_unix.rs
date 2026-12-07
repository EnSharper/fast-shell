//! Unix (Linux・macOS) の時刻の取得・設定と変換 (libc の `localtime_r`・`gmtime_r`・`mktime`・
//! `timegm`・`tzset`・`clock_settime`)。

use std::ffi::CStr;
use std::io;

use crate::tm::Tm;

/// `time_t` の範囲。
#[allow(
    clippy::unnecessary_cast,
    reason = "time_t の幅がターゲットによって異なる"
)]
pub const TIME_T_MIN: i64 = libc::time_t::MIN as i64;
/// `time_t` の範囲。
#[allow(
    clippy::unnecessary_cast,
    reason = "time_t の幅がターゲットによって異なる"
)]
pub const TIME_T_MAX: i64 = libc::time_t::MAX as i64;

/// libc の `struct tm` を [`Tm`] にする。
fn from_c(tm: &libc::tm) -> Tm {
    let zone = if tm.tm_zone.is_null() {
        Vec::new()
    } else {
        // SAFETY: tm_zone は libc が返した NUL で終わる文字列 (libc の静的な領域) を指し、次の tzset
        // より前のここでコピーする。
        unsafe { CStr::from_ptr(tm.tm_zone) }.to_bytes().to_vec()
    };
    Tm {
        sec: tm.tm_sec,
        min: tm.tm_min,
        hour: tm.tm_hour,
        mday: tm.tm_mday,
        mon: tm.tm_mon,
        year: tm.tm_year,
        wday: tm.tm_wday,
        yday: tm.tm_yday,
        isdst: tm.tm_isdst,
        #[allow(
            clippy::useless_conversion,
            reason = "tm_gmtoff の型がターゲットによって異なる"
        )]
        gmtoff: i64::from(tm.tm_gmtoff),
        zone,
    }
}

/// [`Tm`] を `mktime` に渡す `struct tm` にする (`tm_yday` は失敗の判定のため -1)。
fn to_c(tm: &Tm) -> libc::tm {
    // SAFETY: struct tm は整数とポインタだけなので、0 で埋めた値は有効。
    let mut c: libc::tm = unsafe { std::mem::zeroed() };
    c.tm_sec = tm.sec;
    c.tm_min = tm.min;
    c.tm_hour = tm.hour;
    c.tm_mday = tm.mday;
    c.tm_mon = tm.mon;
    c.tm_year = tm.year;
    c.tm_wday = tm.wday;
    c.tm_yday = -1;
    c.tm_isdst = tm.isdst;
    c
}

/// 地方時に変換する (`localtime_r`)。`time_t` に収まらないか変換できなければ `None`。
#[allow(
    clippy::useless_conversion,
    reason = "time_t の幅がターゲットによって異なる"
)]
pub fn localtime(t: i64) -> Option<Tm> {
    let t: libc::time_t = t.try_into().ok()?;
    // SAFETY: struct tm は整数とポインタだけなので、0 で埋めた値は有効。
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: t と tm は有効な領域を指す。
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return None;
    }
    Some(from_c(&tm))
}

/// UTC に変換する (`gmtime_r`)。
#[allow(
    clippy::useless_conversion,
    reason = "time_t の幅がターゲットによって異なる"
)]
pub fn gmtime(t: i64) -> Option<Tm> {
    let t: libc::time_t = t.try_into().ok()?;
    // SAFETY: struct tm は整数とポインタだけなので、0 で埋めた値は有効。
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: t と tm は有効な領域を指す。
    if unsafe { libc::gmtime_r(&t, &mut tm) }.is_null() {
        return None;
    }
    Some(from_c(&tm))
}

/// 地方時から時刻を求める (`mktime`)。失敗 (`tm_yday` が負のまま) なら `None`。
pub fn mktime(tm: &Tm) -> Option<(i64, Tm)> {
    let mut c = to_c(tm);
    // SAFETY: c は有効な struct tm。
    let t = unsafe { libc::mktime(&mut c) };
    #[allow(
        clippy::useless_conversion,
        reason = "time_t の幅がターゲットによって異なる"
    )]
    (c.tm_yday >= 0).then(|| (i64::from(t), from_c(&c)))
}

/// UTC から時刻を求める (`timegm`)。
pub fn timegm(tm: &Tm) -> Option<(i64, Tm)> {
    let mut c = to_c(tm);
    // SAFETY: c は有効な struct tm。
    let t = unsafe { libc::timegm(&mut c) };
    #[allow(
        clippy::useless_conversion,
        reason = "time_t の幅がターゲットによって異なる"
    )]
    (c.tm_yday >= 0).then(|| (i64::from(t), from_c(&c)))
}

/// TZ 環境変数を設定する (`None` なら削除する)。
pub fn set_tz_env(value: Option<&[u8]>) {
    use std::os::unix::ffi::OsStrExt;
    match value {
        Some(v) => std::env::set_var("TZ", std::ffi::OsStr::from_bytes(v)),
        None => std::env::remove_var("TZ"),
    }
}

/// `tzset`。
pub fn tzset() {
    extern "C" {
        fn tzset();
    }
    // SAFETY: 引数の無い libc の関数。
    unsafe { tzset() };
}

/// 時刻の分解能 (ナノ秒。`clock_getres (CLOCK_REALTIME)`)。
pub fn clock_res() -> i64 {
    // SAFETY: timespec は整数だけなので、0 で埋めた値は有効。
    let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
    // SAFETY: ts は書き込める timespec。
    if unsafe { libc::clock_getres(libc::CLOCK_REALTIME, &mut ts) } != 0 {
        return 0;
    }
    #[allow(
        clippy::useless_conversion,
        reason = "tv_nsec の幅がターゲットによって異なる"
    )]
    i64::from(ts.tv_nsec)
}

/// システムの時計を設定する (gnulib の `settime`)。
#[allow(
    clippy::useless_conversion,
    reason = "time_t の幅がターゲットによって異なる"
)]
pub fn settime(sec: i64, nsec: i32) -> io::Result<()> {
    let tv_sec: libc::time_t = sec
        .try_into()
        .map_err(|_| io::Error::from_raw_os_error(libc::EOVERFLOW))?;
    #[cfg(target_os = "linux")]
    {
        // SAFETY: timespec は整数だけなので、0 で埋めた値は有効。
        let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
        ts.tv_sec = tv_sec;
        ts.tv_nsec = nsec.into();
        // SAFETY: ts は有効な timespec。
        if unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &ts) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EPERM) {
            return Err(e);
        }
    }
    // SAFETY: timeval は整数だけなので、0 で埋めた値は有効。
    let mut tv: libc::timeval = unsafe { std::mem::zeroed() };
    tv.tv_sec = tv_sec;
    tv.tv_usec = (nsec / 1000).into();
    // SAFETY: tv は有効な timeval、タイムゾーンは渡さない。
    if unsafe { libc::settimeofday(&tv, std::ptr::null()) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// libc の `strftime` で `format` (1 つの指定) を書式化する (結果は先頭の 1 バイトを除く。
/// 結果が空なら空)。
pub fn strftime(format: &[u8], tm: &Tm) -> Vec<u8> {
    let Ok(fmt) = std::ffi::CString::new(format) else {
        return Vec::new();
    };
    let zone = std::ffi::CString::new(tm.zone.clone()).unwrap_or_default();
    let mut c = to_c(tm);
    c.tm_yday = tm.yday;
    #[allow(
        clippy::useless_conversion,
        reason = "tm_gmtoff の型がターゲットによって異なる"
    )]
    {
        c.tm_gmtoff = tm.gmtoff.try_into().unwrap_or_default();
    }
    c.tm_zone = zone.as_ptr().cast_mut();
    let mut buf = [0u8; 1024];
    // SAFETY: buf は 1024 バイト書ける。fmt と c (と c.tm_zone の指す zone) は有効。
    let n = unsafe { libc::strftime(buf.as_mut_ptr().cast(), buf.len(), fmt.as_ptr(), &c) };
    if n == 0 {
        return Vec::new();
    }
    buf[1..n].to_vec()
}
