//! `date MMDDhhmm[[CC]YY][.ss]` の解釈 (gnulib の `posixtm.c`。`PDS_TRAILING_YEAR | PDS_CENTURY |
//! PDS_SECONDS`)。

use crate::sys;
use crate::tm::Tm;

/// 年の部分 (`year`)。`pairs` は 2 桁ずつの数 (0〜2 個)。
fn year(tm: &mut Tm, pairs: &[i32], now: i64) -> bool {
    match pairs {
        [yy] => {
            // 00〜68 は 2000〜2068、69〜99 は 1969〜1999
            tm.year = *yy + if *yy <= 68 { 100 } else { 0 };
        }
        [cc, yy] => tm.year = cc * 100 + yy - 1900,
        _ => match sys::localtime(now) {
            Some(t) => tm.year = t.year,
            None => return false,
        },
    }
    true
}

/// `posix_time_parse`。
fn parse(s: &[u8], now: i64) -> Option<Tm> {
    let mut tm = Tm::default();
    let mut len = s.len();
    let dot = s.iter().position(|&b| b == b'.');
    if let Some(d) = dot {
        len = d;
        if s.len() - len != 3 {
            return None;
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
    tm.mon = pairs[0] - 1;
    tm.mday = pairs[1];
    tm.hour = pairs[2];
    tm.min = pairs[3];
    if !year(&mut tm, &pairs[4..], now) {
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

/// `posixtime`。`now` は年を省略した場合に使う今の時刻。
pub fn posixtime(s: &[u8], now: i64) -> Option<i64> {
    let mut tm0 = parse(s, now)?;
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
