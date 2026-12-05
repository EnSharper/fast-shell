//! 時刻の取得と地方時への変換 (gnulib の `gettime`・`localtime_rz` に相当)。
//!
//! Unix では libc の `localtime_r` で変換する (`TZ` の解釈は libc に任せる。GNU と同じ)。
//! Windows では `TZ` を見ず、OS のタイムゾーンの設定 (`SystemTimeToTzSpecificLocalTime`) で
//! 変換する。

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 分解した時刻 (C の `struct tm` に `tm_gmtoff`・`tm_zone` を加えたもの)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tm {
    pub sec: i32,
    pub min: i32,
    pub hour: i32,
    pub mday: i32,
    /// 0〜11
    pub mon: i32,
    /// 1900 年からの年数
    pub year: i32,
    /// 0 (日曜) 〜 6
    pub wday: i32,
    /// 0〜365
    pub yday: i32,
    pub isdst: i32,
    /// UTC からのずれ (秒)
    pub gmtoff: i64,
    /// タイムゾーンの略称
    pub zone: Vec<u8>,
}

/// 秒とナノ秒の時刻 (`struct timespec`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timespec {
    pub sec: i64,
    pub nsec: i32,
}

/// `SystemTime` を UNIX 時刻にする (1970 年より前は負の秒と正のナノ秒)。
pub fn timespec_from(t: SystemTime) -> Timespec {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => from_duration(d, false),
        Err(e) => from_duration(e.duration(), true),
    }
}

fn from_duration(d: Duration, negative: bool) -> Timespec {
    let secs = i64::try_from(d.as_secs()).unwrap_or(i64::MAX);
    let nanos = d.subsec_nanos() as i32;
    if !negative {
        Timespec {
            sec: secs,
            nsec: nanos,
        }
    } else if nanos == 0 {
        Timespec {
            sec: -secs,
            nsec: 0,
        }
    } else {
        Timespec {
            sec: -secs - 1,
            nsec: 1_000_000_000 - nanos,
        }
    }
}

/// 現在時刻 (`gettime`)。
pub fn now() -> Timespec {
    timespec_from(SystemTime::now())
}

/// ファイルの最終更新時刻。
pub fn mtime(meta: &std::fs::Metadata) -> Option<Timespec> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(Timespec {
            sec: meta.mtime(),
            nsec: meta.mtime_nsec() as i32,
        })
    }
    #[cfg(not(unix))]
    {
        meta.modified().ok().map(timespec_from)
    }
}

/// 地方時を初期化する (`TZ` を読み込む)。最初の変換の前に 1 回呼ぶ。
pub fn init() {
    #[cfg(unix)]
    {
        extern "C" {
            fn tzset();
        }
        // SAFETY: 引数を取らず、他のスレッドが時刻の関数を呼んでいない起動時に呼ぶ。
        unsafe { tzset() };
    }
}

/// UNIX 時刻 `t` を地方時に分解する。変換できなければ `None`。
#[cfg(unix)]
pub fn localtime(t: i64) -> Option<Tm> {
    let tt = libc::time_t::try_from(t).ok()?;
    // SAFETY: `libc::tm` は整数とポインタだけの構造体で、0 埋めは有効な値。
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `tt` と `tm` は有効な領域を指し、`localtime_r` はスレッド安全。
    let r = unsafe { libc::localtime_r(&tt, &mut tm) };
    if r.is_null() {
        return None;
    }
    let zone = if tm.tm_zone.is_null() {
        Vec::new()
    } else {
        // SAFETY: `tm_zone` は libc が持つ NUL 終端の文字列を指す (静的な領域)。
        unsafe { std::ffi::CStr::from_ptr(tm.tm_zone) }
            .to_bytes()
            .to_vec()
    };
    // 32 ビットのターゲットでは `c_long` が `i32` なので変換が必要
    #[allow(clippy::useless_conversion, reason = "c_long の幅はターゲットで異なる")]
    let gmtoff = i64::from(tm.tm_gmtoff);
    Some(Tm {
        sec: tm.tm_sec,
        min: tm.tm_min,
        hour: tm.tm_hour,
        mday: tm.tm_mday,
        mon: tm.tm_mon,
        year: tm.tm_year,
        wday: tm.tm_wday,
        yday: tm.tm_yday,
        isdst: tm.tm_isdst,
        gmtoff,
        zone,
    })
}

/// UNIX 時刻 `t` を地方時に分解する。変換できなければ `None`。
#[cfg(windows)]
pub fn localtime(t: i64) -> Option<Tm> {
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
    // SAFETY: SYSTEMTIME・TIME_ZONE_INFORMATION は整数だけの構造体で、0 埋めは有効な値。
    let mut utc: SYSTEMTIME = unsafe { std::mem::zeroed() };
    let mut local: SYSTEMTIME = unsafe { std::mem::zeroed() };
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
    let local_secs = days_from_civil(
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
    Some(tm_from_local_secs(local_secs, gmtoff, isdst, zone))
}

/// 地方時の通算秒 (1970-01-01 00:00:00 からの秒) から `Tm` を作る。
#[cfg(any(windows, test))]
fn tm_from_local_secs(local_secs: i64, gmtoff: i64, isdst: i32, zone: Vec<u8>) -> Tm {
    let days = local_secs.div_euclid(86_400);
    let rem = local_secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let yday = days - days_from_civil(y, 1, 1);
    Tm {
        sec: (rem % 60) as i32,
        min: (rem / 60 % 60) as i32,
        hour: (rem / 3600) as i32,
        mday: d as i32,
        mon: (m - 1) as i32,
        year: (y - 1900) as i32,
        // 1970-01-01 は木曜日
        wday: (days + 4).rem_euclid(7) as i32,
        yday: yday as i32,
        isdst,
        gmtoff,
        zone,
    }
}

/// 年月日から 1970-01-01 からの日数を求める (先発グレゴリオ暦)。
#[cfg(any(windows, test))]
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 1970-01-01 からの日数から年月日を求める。
#[cfg(any(windows, test))]
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip() {
        for days in [-800_000, -1, 0, 1, 59, 365, 11_016, 20_000, 2_932_896] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
    }

    #[test]
    fn tm_fields() {
        // 2024-02-29 12:34:56 (木曜)
        let t = days_from_civil(2024, 2, 29) * 86_400 + 12 * 3600 + 34 * 60 + 56;
        let tm = tm_from_local_secs(t, 0, 0, b"UTC".to_vec());
        assert_eq!(
            (tm.year, tm.mon, tm.mday, tm.hour, tm.min, tm.sec, tm.wday, tm.yday),
            (124, 1, 29, 12, 34, 56, 4, 59)
        );
    }

    #[test]
    fn negative_timespec() {
        let t = UNIX_EPOCH - Duration::new(1, 250_000_000);
        assert_eq!(
            timespec_from(t),
            Timespec {
                sec: -2,
                nsec: 750_000_000
            }
        );
    }
}
