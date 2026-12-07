//! 日時の処理 (gnulib の `parse-datetime.y`・`time_rz.c`・`posixtm.c` の移植と、libc・UCRT の
//! 時刻の変換)。date・touch などで共有する。
//!
//! - [`parse_datetime`]: `date -d`・`touch -d` の日時の文字列の解釈。
//! - [`posixtm`]: `date MMDDhhmm[[CC]YY][.ss]`・`touch -t [[CC]YY]MMDDhhmm[.ss]` の解釈。
//! - [`tm`]: 分解した時刻 ([`tm::Tm`]) と、タイムゾーンを指定した変換 (`localtime_rz`・`mktime_z`)。
//! - [`sys`]: libc (Windows は UCRT) の `localtime_r`・`gmtime_r`・`mktime`・`timegm`・`tzset`。
//! - 書式化 (`nstrftime`・`fprintftime`) は [`crate::strftime`]。
//!
//! **シングルスレッド専用。** 地方時の変換は TZ 環境変数を書き換えて `tzset` し、libc の
//! 静的な状態 (`tzname` 等) を使う。状態はスレッドローカルに持つが、環境変数はプロセス全体で
//! 共有されるため、他のスレッドが同時に環境変数を読み書きしたり時刻を変換したりしてはならない。

#[cfg(any(windows, test))]
mod civil;
pub mod parse_datetime;
pub mod posixtm;
#[cfg(unix)]
#[path = "sys_unix.rs"]
pub mod sys;
#[cfg(windows)]
#[path = "sys_windows.rs"]
pub mod sys;
pub mod tm;

/// 秒とナノ秒 (`struct timespec`。`nsec` は 0〜999999999)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timespec {
    pub sec: i64,
    pub nsec: i32,
}

/// 地方時に変換する (pr・du・stat の時刻の表示)。変換できなければ `None`。
///
/// Unix では [`sys::localtime`] と同じ (libc の `localtime_r`。TZ 環境変数は libc が解釈する)。
/// Windows では TZ 環境変数を見ず、OS のタイムゾーンの設定 (`SystemTimeToTzSpecificLocalTime`) で
/// 変換する (UCRT の変換と違い 1970 年より前も扱える)。略称 (`zone`) は OS のタイムゾーンの名前。
pub fn localtime_os(t: i64) -> Option<tm::Tm> {
    #[cfg(unix)]
    {
        sys::localtime(t)
    }
    #[cfg(windows)]
    {
        sys::localtime_os(t)
    }
}

/// 今の時刻 (gnulib の `gettime`)。
pub fn gettime() -> Timespec {
    Timespec::from_system_time(std::time::SystemTime::now())
}

impl Timespec {
    /// [`SystemTime`](std::time::SystemTime) を、エポックからの秒とナノ秒にする (エポックより前は
    /// 負の秒。`nsec` は常に 0〜999999999)。
    pub fn from_system_time(t: std::time::SystemTime) -> Timespec {
        match t.duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => Timespec {
                sec: d.as_secs() as i64,
                nsec: d.subsec_nanos() as i32,
            },
            // エポックより前
            Err(e) => negative(e.duration()),
        }
    }
}

/// エポックより `d` だけ前の時刻。
fn negative(d: std::time::Duration) -> Timespec {
    let mut sec = -(d.as_secs() as i64);
    let mut nsec = d.subsec_nanos() as i32;
    if nsec != 0 {
        sec -= 1;
        nsec = 1_000_000_000 - nsec;
    }
    Timespec { sec, nsec }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn before_epoch() {
        let t = std::time::UNIX_EPOCH - std::time::Duration::new(1, 250_000_000);
        assert_eq!(
            Timespec::from_system_time(t),
            Timespec {
                sec: -2,
                nsec: 750_000_000
            }
        );
        assert_eq!(
            negative(std::time::Duration::new(1, 250_000_000)),
            Timespec {
                sec: -2,
                nsec: 750_000_000
            }
        );
        assert_eq!(
            negative(std::time::Duration::new(3, 0)),
            Timespec { sec: -3, nsec: 0 }
        );
    }
}
