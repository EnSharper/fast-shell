//! POSIX の形式の日時の解釈 (gnulib の `posixtm.c`)。
//!
//! 書式は `syntax_bits` (gnulib の `PDS_*`) で決まる。
//!
//! - `date MMDDhhmm[[CC]YY][.ss]`: `PDS_TRAILING_YEAR | PDS_CENTURY | PDS_SECONDS`
//! - `touch -t [[CC]YY]MMDDhhmm[.ss]`: `PDS_LEADING_YEAR | PDS_CENTURY | PDS_SECONDS`
//! - `touch MMDDhhmm[YY] FILE...` (廃止された形式): `PDS_TRAILING_YEAR | PDS_PRE_2000`

use super::sys;
use super::tm::Tm;

/// 年を `MMDDhhmm` の前に置く (既定。gnulib と同じく 0 で、`PDS_TRAILING_YEAR` が無いことを表す)。
pub const PDS_LEADING_YEAR: u32 = 0;
/// 年を `MMDDhhmm` の後に置く。
pub const PDS_TRAILING_YEAR: u32 = 1;
/// 4 桁の年 (`CCYY`) を受け付ける。
pub const PDS_CENTURY: u32 = 2;
/// `.ss` (秒) を受け付ける。
pub const PDS_SECONDS: u32 = 4;
/// 2 桁の年の 00〜68 (2000〜2068 年) を受け付けない。
pub const PDS_PRE_2000: u32 = 8;

/// 年の部分 (`year`)。`pairs` は 2 桁ずつの数 (0〜2 個)。
fn year(tm: &mut Tm, pairs: &[i32], syntax_bits: u32, now: i64) -> bool {
    match pairs {
        [yy] => {
            // 00〜68 は 2000〜2068、69〜99 は 1969〜1999
            tm.year = *yy;
            if *yy <= 68 {
                if syntax_bits & PDS_PRE_2000 != 0 {
                    return false;
                }
                tm.year += 100;
            }
        }
        [cc, yy] => {
            if syntax_bits & PDS_CENTURY == 0 {
                return false;
            }
            tm.year = cc * 100 + yy - 1900;
        }
        _ => match sys::localtime(now) {
            Some(t) => tm.year = t.year,
            None => return false,
        },
    }
    true
}

/// `posix_time_parse`。
fn parse(s: &[u8], syntax_bits: u32, now: i64) -> Option<Tm> {
    let mut tm = Tm::default();
    let mut len = s.len();
    let mut dot = None;
    if syntax_bits & PDS_SECONDS != 0 {
        dot = s.iter().position(|&b| b == b'.');
        if let Some(d) = dot {
            len = d;
            if s.len() - len != 3 {
                return None;
            }
        }
    }
    if !((8..=12).contains(&len) && len % 2 == 0) {
        return None;
    }
    if !s[..len].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let pairs: Vec<i32> = s[..len]
        .chunks(2)
        .map(|p| 10 * i32::from(p[0] - b'0') + i32::from(p[1] - b'0'))
        .collect();
    let mut p = &pairs[..];
    if syntax_bits & PDS_TRAILING_YEAR == 0 {
        let (y, rest) = p.split_at(p.len() - 4);
        if !year(&mut tm, y, syntax_bits, now) {
            return None;
        }
        p = rest;
    }
    tm.mon = p[0] - 1;
    tm.mday = p[1];
    tm.hour = p[2];
    tm.min = p[3];
    if syntax_bits & PDS_TRAILING_YEAR != 0 && !year(&mut tm, &p[4..], syntax_bits, now) {
        return None;
    }
    match dot {
        None => tm.sec = 0,
        Some(d) if s[d + 1].is_ascii_digit() && s[d + 2].is_ascii_digit() => {
            tm.sec = 10 * i32::from(s[d + 1] - b'0') + i32::from(s[d + 2] - b'0');
        }
        Some(_) => return None,
    }
    Some(tm)
}

/// `posixtime (p, s, syntax_bits)`: `s` を地方時 (TZ 環境変数) の日時として解釈し、エポックからの
/// 秒を返す。解釈できないか、存在しない日時 (`0931`・`25:61` 等) なら `None`。
///
/// `syntax_bits` は `PDS_*` の組み合わせ。`now` は年を省略した場合に使う今の時刻 (gnulib は
/// `time (NULL)`)。`s` は C の文字列と同じく最初の NUL までを使う。
///
/// ```
/// use fsh_common::datetime::posixtm::{posixtime, PDS_CENTURY, PDS_LEADING_YEAR, PDS_SECONDS};
///
/// // touch -t [[CC]YY]MMDDhhmm[.ss]
/// let bits = PDS_LEADING_YEAR | PDS_CENTURY | PDS_SECONDS;
/// assert!(posixtime(b"202401021530.45", bits, 0).is_some());
/// assert_eq!(posixtime(b"202413021530", bits, 0), None);
/// ```
pub fn posixtime(s: &[u8], syntax_bits: u32, now: i64) -> Option<i64> {
    let s = match s.iter().position(|&b| b == 0) {
        Some(n) => &s[..n],
        None => s,
    };
    let mut tm0 = parse(s, syntax_bits, now)?;
    let mut leapsec = false;
    loop {
        let tm1 = Tm {
            wday: -1,
            isdst: -1,
            ..tm0.clone()
        };
        let (t, tm1) = sys::mktime(&tm1)?;
        if tm0.year == tm1.year
            && tm0.mon == tm1.mon
            && tm0.mday == tm1.mday
            && tm0.hour == tm1.hour
            && tm0.min == tm1.min
            && tm0.sec == tm1.sec
        {
            return t.checked_add(i64::from(leapsec));
        }
        // 60 秒は次の秒として受け付ける (POSIX)
        if tm0.sec != 60 {
            return None;
        }
        tm0.sec = 59;
        leapsec = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATE: u32 = PDS_TRAILING_YEAR | PDS_CENTURY | PDS_SECONDS;
    const TOUCH_T: u32 = PDS_CENTURY | PDS_SECONDS;
    const TOUCH_OBSOLETE: u32 = PDS_TRAILING_YEAR | PDS_PRE_2000;

    /// 分解した結果 (年 - 1900, 月 (0〜11), 日, 時, 分, 秒)。
    fn fields(s: &[u8], bits: u32) -> Option<(i32, i32, i32, i32, i32, i32)> {
        parse(s, bits, 0).map(|t| (t.year, t.mon, t.mday, t.hour, t.min, t.sec))
    }

    #[test]
    fn trailing_year() {
        assert_eq!(fields(b"01021530", DATE).map(|f| f.1), Some(0));
        assert_eq!(
            fields(b"0102153024.45", DATE),
            Some((124, 0, 2, 15, 30, 45))
        );
        assert_eq!(fields(b"010215301999", DATE), Some((99, 0, 2, 15, 30, 0)));
        assert_eq!(fields(b"0102153069", DATE), Some((69, 0, 2, 15, 30, 0)));
        assert_eq!(fields(b"0102153068", DATE), Some((168, 0, 2, 15, 30, 0)));
    }

    #[test]
    fn leading_year() {
        assert_eq!(
            fields(b"202401021530.45", TOUCH_T),
            Some((124, 0, 2, 15, 30, 45))
        );
        assert_eq!(fields(b"2401021530", TOUCH_T), Some((124, 0, 2, 15, 30, 0)));
        assert_eq!(fields(b"6901021530", TOUCH_T), Some((69, 0, 2, 15, 30, 0)));
        assert_eq!(fields(b"01021530", TOUCH_T).map(|f| f.1), Some(0));
        assert_eq!(fields(b"20240102153", TOUCH_T), None);
        assert_eq!(fields(b"202401021530.4", TOUCH_T), None);
        assert_eq!(fields(b"202401021530.4x", TOUCH_T), None);
        assert_eq!(fields(b"20240102153x", TOUCH_T), None);
    }

    #[test]
    fn obsolete_touch() {
        assert_eq!(
            fields(b"0102153099", TOUCH_OBSOLETE),
            Some((99, 0, 2, 15, 30, 0))
        );
        // 00〜68 と 4 桁の年と秒は受け付けない
        assert_eq!(fields(b"0102153024", TOUCH_OBSOLETE), None);
        assert_eq!(fields(b"010215301999", TOUCH_OBSOLETE), None);
        assert_eq!(fields(b"01021530.45", TOUCH_OBSOLETE), None);
        assert_eq!(fields(b"01021530", TOUCH_OBSOLETE).map(|f| f.1), Some(0));
    }
}
