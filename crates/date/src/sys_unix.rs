//! Unix (Linux・macOS) の時刻の分解能と時計の設定 (libc の `clock_getres`・`clock_settime`)。
//! 時刻の変換は [`fsh_common::datetime`] にある。

use std::io;

use fsh_common::time64;

/// 時刻の分解能 (ナノ秒。`clock_getres (CLOCK_REALTIME)`)。
pub fn clock_res() -> i64 {
    // SAFETY: timespec は整数だけなので、0 で埋めた値は有効。
    let mut ts: time64::timespec = unsafe { std::mem::zeroed() };
    // SAFETY: ts は書き込める timespec。
    if unsafe { time64::clock_getres(libc::CLOCK_REALTIME, &mut ts) } != 0 {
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
    let tv_sec: time64::time_t = sec
        .try_into()
        .map_err(|_| io::Error::from_raw_os_error(libc::EOVERFLOW))?;
    #[cfg(target_os = "linux")]
    {
        // SAFETY: timespec は整数だけなので、0 で埋めた値は有効。
        let mut ts: time64::timespec = unsafe { std::mem::zeroed() };
        ts.tv_sec = tv_sec;
        ts.tv_nsec = nsec.into();
        // SAFETY: ts は有効な timespec。
        if unsafe { time64::clock_settime(libc::CLOCK_REALTIME, &ts) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EPERM) {
            return Err(e);
        }
    }
    // SAFETY: timeval は整数だけなので、0 で埋めた値は有効。
    let mut tv: time64::timeval = unsafe { std::mem::zeroed() };
    tv.tv_sec = tv_sec;
    tv.tv_usec = (nsec / 1000).into();
    // SAFETY: tv は有効な timeval、タイムゾーンは渡さない。
    if unsafe { time64::settimeofday(&tv, std::ptr::null()) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
