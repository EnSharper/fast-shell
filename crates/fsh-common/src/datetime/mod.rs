//! 日時の処理 (gnulib の `parse-datetime.y`・`time_rz.c`・`posixtm.c` の移植と、libc・UCRT の
//! 時刻の変換)。date・touch などで共有する。
//!
//! - [`parse_datetime`]: `date -d`・`touch -d` の日時の文字列の解釈。
//! - [`posixtm`]: `date MMDDhhmm[[CC]YY][.ss]`・`touch -t [[CC]YY]MMDDhhmm[.ss]` の解釈。
//! - [`tm`]: 分解した時刻 ([`tm::Tm`]) と、タイムゾーンを指定した変換 (`localtime_rz`・`mktime_z`)。
//! - [`localtime`]・[`gmtime`]・[`mktime`]・[`timegm`]: libc (Windows は UCRT) の `localtime_r`・
//!   `gmtime_r`・`mktime`・`timegm` (今の TZ 環境変数で変換する)。内部の `sys` には、ほかに `tzset`・
//!   TZ 環境変数の設定 (TZ を変えるのは [`tm::setenv_tz`] だけにする)・libc の `strftime`
//!   ([`crate::strftime`] が `%c` などに使う) がある。
//! - 書式化 (`nstrftime`・`fprintftime`) は [`crate::strftime`]。
//!
//! **同時に複数のスレッドから使ってはならない。** 地方時の変換は TZ 環境変数を書き換えて
//! `tzset` し、libc の静的な状態 (`tzname` 等) を使う。TZ の値の写しはプロセス全体で 1 つ持つので、
//! 別のスレッドから順に使うのはよいが、変換している間に他のスレッドが環境変数を読み書きしたり
//! 時刻を変換したりしてはならない。

pub mod parse_datetime;
pub mod posixtm;
#[cfg(unix)]
#[path = "sys_unix.rs"]
pub(crate) mod sys;
#[cfg(windows)]
#[path = "sys_windows.rs"]
pub(crate) mod sys;
pub mod tm;

/// libc (Windows は UCRT) の時刻の変換。今の TZ 環境変数で変換する (TZ を変えるときは
/// [`tm::setenv_tz`] を使い、`std::env::set_var` などで直接変えない)。
pub use sys::{gmtime, localtime, mktime, timegm, TIME_T_MAX, TIME_T_MIN};

/// 秒とナノ秒 (`struct timespec`。`nsec` は 0〜999999999)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timespec {
    pub sec: i64,
    pub nsec: i32,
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
    // 2^63 秒前 (i64::MIN) も桁あふれさせない
    let mut sec = 0i64.wrapping_sub_unsigned(d.as_secs());
    let mut nsec = d.subsec_nanos() as i32;
    if nsec != 0 {
        sec = sec.wrapping_sub(1);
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
        assert_eq!(
            negative(std::time::Duration::new(1 << 63, 0)),
            Timespec {
                sec: i64::MIN,
                nsec: 0
            }
        );
    }
}
