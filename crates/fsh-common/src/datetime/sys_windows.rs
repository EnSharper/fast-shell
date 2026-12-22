//! Windows の時刻の変換 (UCRT の `_localtime64_s`・`_gmtime64_s`・`_mktime64`・`_mkgmtime64`・
//! `_tzset`・`_get_tzname`)。
//!
//! UCRT の `struct tm` には `tm_gmtoff`・`tm_zone` が無いため、gnulib の `HAVE_TM_GMTOFF` が
//! 無い場合と同じく、UTC からの差は地方時と UTC の差 (`tm_diff`) で、略称は `_get_tzname` で求める。
//! TZ 環境変数は UCRT の環境 (`_putenv_s`) にも書く (UCRT は自分の環境の写しから読むため)。
//! UCRT の地方時の変換は 1970 年以降 (3000 年まで) だけで、TZ は `PST8PDT` の形 (米国の規則) だけを
//! 解釈する。

use std::ffi::{c_char, c_int, CString};

use super::tm::{Tm, Zone};

/// `time_t` の範囲 (UCRT の `__time64_t`)。
pub const TIME_T_MIN: i64 = i64::MIN;
/// `time_t` の範囲。
pub const TIME_T_MAX: i64 = i64::MAX;

/// UCRT の `struct tm`。
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CTm {
    tm_sec: c_int,
    tm_min: c_int,
    tm_hour: c_int,
    tm_mday: c_int,
    tm_mon: c_int,
    tm_year: c_int,
    tm_wday: c_int,
    tm_yday: c_int,
    tm_isdst: c_int,
}

extern "C" {
    fn _localtime64_s(tm: *mut CTm, t: *const i64) -> c_int;
    fn _gmtime64_s(tm: *mut CTm, t: *const i64) -> c_int;
    fn _mktime64(tm: *mut CTm) -> i64;
    fn _mkgmtime64(tm: *mut CTm) -> i64;
    fn _tzset();
    fn _get_tzname(len: *mut usize, buf: *mut c_char, size: usize, index: c_int) -> c_int;
    fn _putenv_s(name: *const c_char, value: *const c_char) -> c_int;
}

fn plain(tm: &CTm) -> Tm {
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
        gmtoff: 0,
        zone: Zone::default(),
    }
}

/// タイムゾーンの略称 (`_get_tzname`)。
fn tzname(isdst: bool) -> Zone {
    let mut buf = [0u8; 64];
    let mut len = 0usize;
    // SAFETY: buf は書き込める 64 バイトの領域。
    let r = unsafe {
        _get_tzname(
            &mut len,
            buf.as_mut_ptr().cast(),
            buf.len(),
            c_int::from(isdst),
        )
    };
    if r != 0 {
        return Zone::default();
    }
    let n = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    buf[..n].into()
}

/// `a - b` (秒。gnulib の `tm_diff`)。
fn tm_diff(a: &CTm, b: &CTm) -> i64 {
    let (ay, by) = (i64::from(a.tm_year), i64::from(b.tm_year));
    let a4 = (ay >> 2) + (1900 >> 2) - i64::from(ay & 3 == 0);
    let b4 = (by >> 2) + (1900 >> 2) - i64::from(by & 3 == 0);
    let a100 = a4.div_euclid(25);
    let b100 = b4.div_euclid(25);
    let a400 = a100 >> 2;
    let b400 = b100 >> 2;
    let leap = (a4 - b4) - (a100 - b100) + (a400 - b400);
    let days = 365 * (ay - by) + leap + i64::from(a.tm_yday - b.tm_yday);
    60 * (60 * (24 * days + i64::from(a.tm_hour - b.tm_hour)) + i64::from(a.tm_min - b.tm_min))
        + i64::from(a.tm_sec - b.tm_sec)
}

/// 地方時の [`Tm`] に UTC からの差と略称を加える。
fn local_from_c(t: i64, c: &CTm) -> Option<Tm> {
    let mut g = CTm::default();
    // SAFETY: g と t は有効な領域を指す。
    if unsafe { _gmtime64_s(&mut g, &t) } != 0 {
        return None;
    }
    let mut tm = plain(c);
    tm.gmtoff = tm_diff(c, &g);
    tm.zone = tzname(c.tm_isdst > 0);
    Some(tm)
}

/// 地方時に変換する。
pub fn localtime(t: i64) -> Option<Tm> {
    let mut c = CTm::default();
    // SAFETY: c と t は有効な領域を指す。
    if unsafe { _localtime64_s(&mut c, &t) } != 0 {
        return None;
    }
    local_from_c(t, &c)
}

/// UTC に変換する。
pub fn gmtime(t: i64) -> Option<Tm> {
    let mut c = CTm::default();
    // SAFETY: c と t は有効な領域を指す。
    if unsafe { _gmtime64_s(&mut c, &t) } != 0 {
        return None;
    }
    let mut tm = plain(&c);
    tm.zone = b"GMT"[..].into();
    Some(tm)
}

fn to_c(tm: &Tm) -> CTm {
    CTm {
        tm_sec: tm.sec,
        tm_min: tm.min,
        tm_hour: tm.hour,
        tm_mday: tm.mday,
        tm_mon: tm.mon,
        tm_year: tm.year,
        tm_wday: tm.wday,
        tm_yday: -1,
        tm_isdst: tm.isdst,
    }
}

/// 地方時から時刻を求める (`_mktime64`)。
pub fn mktime(tm: &Tm) -> Option<(i64, Tm)> {
    let mut c = to_c(tm);
    // SAFETY: c は有効な struct tm。
    let t = unsafe { _mktime64(&mut c) };
    if t == -1 || c.tm_yday < 0 {
        return None;
    }
    Some((t, local_from_c(t, &c)?))
}

/// UTC から時刻を求める (`_mkgmtime64`)。
pub fn timegm(tm: &Tm) -> Option<(i64, Tm)> {
    let mut c = to_c(tm);
    // SAFETY: c は有効な struct tm。
    let t = unsafe { _mkgmtime64(&mut c) };
    if t == -1 || c.tm_yday < 0 {
        return None;
    }
    let mut out = plain(&c);
    out.zone = b"GMT"[..].into();
    Some((t, out))
}

/// TZ 環境変数を設定する (`None` なら削除する)。
pub fn set_tz_env(value: Option<&[u8]>) {
    match value {
        Some(v) => std::env::set_var("TZ", String::from_utf8_lossy(v).as_ref()),
        None => std::env::remove_var("TZ"),
    }
    // UCRT の環境は空の値で削除されてしまうため、glibc と同じく空の TZ は UTC (`UTC0`) にする
    // (None は削除)
    let v = match value {
        Some([]) => CString::from(c"UTC0"),
        Some(v) => CString::new(v).unwrap_or_default(),
        None => CString::default(),
    };
    // SAFETY: どちらも NUL で終わる有効な文字列。
    unsafe { _putenv_s(c"TZ".as_ptr(), v.as_ptr()) };
}

/// `_tzset`。
pub fn tzset() {
    // SAFETY: 引数の無い UCRT の関数。
    unsafe { _tzset() };
}

/// OS のタイムゾーンの設定で地方時に変換する ([`super::localtime_os`])。
pub fn localtime_os(t: i64) -> Option<Tm> {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{
        FileTimeToSystemTime, GetTimeZoneInformation, SystemTimeToTzSpecificLocalTime,
        TIME_ZONE_INFORMATION,
    };

    // 1601-01-01 からの 100 ナノ秒単位
    let ticks = u64::try_from(t.checked_add(11_644_473_600)?)
        .ok()?
        .checked_mul(10_000_000)?;
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    // SAFETY: SYSTEMTIME は整数だけの構造体で、0 埋めは有効な値。
    let mut utc: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: SYSTEMTIME は整数だけの構造体で、0 埋めは有効な値。
    let mut local: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: TIME_ZONE_INFORMATION は整数と u16 の配列だけの構造体で、0 埋めは有効な値。
    let mut tzi: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: 引数はすべて有効な領域を指す。
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc) == 0 {
            return None;
        }
        if SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0 {
            return None;
        }
        GetTimeZoneInformation(&mut tzi);
    }
    let local_secs = super::civil::days_from_civil(
        i64::from(local.wYear),
        i64::from(local.wMonth),
        i64::from(local.wDay),
    ) * 86_400
        + i64::from(local.wHour) * 3600
        + i64::from(local.wMinute) * 60
        + i64::from(local.wSecond);
    let gmtoff = local_secs - t;
    let standard = -i64::from(tzi.Bias + tzi.StandardBias) * 60;
    let isdst = i32::from(gmtoff != standard);
    let name = if isdst != 0 {
        &tzi.DaylightName[..]
    } else {
        &tzi.StandardName[..]
    };
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    let zone = String::from_utf16_lossy(&name[..len]).into_bytes();
    Some(super::civil::tm_from_local_secs(
        local_secs,
        gmtoff,
        isdst,
        zone[..].into(),
    ))
}
