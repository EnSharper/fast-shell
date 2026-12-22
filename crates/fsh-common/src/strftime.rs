//! 時刻の書式化 (gnulib の `nstrftime.c` の移植。`fprintftime` と `nstrftime`)。
//!
//! GNU の拡張 (`%N`・`%q`・`%s`・`%:z`・`%::z`・`%:::z`・`%P`・`%k`・`%l`)、フラグ (`_` `-` `0`
//! `+` `^` `#`)・幅・修飾子 (`E`・`O`) をすべて扱う。ロケールは C・POSIX (と、LC_TIME が同じ
//! C.UTF-8) だけを対象にし、曜日・月の名前や `%c`・`%x`・`%X`・`%r` の書式は C ロケールの値を使う。
//! 不正な指定は GNU と同じく `%` から指定の終わりまでをそのまま出力する。
//!
//! `%s` と libc に任せる指定 (`%c` 等) は [`crate::datetime`] の変換を使うため、シングルスレッド専用。

use std::borrow::Cow;

use crate::datetime::tm::Tm;

/// 書式化の出力先。
pub trait Sink {
    /// `s` を書く。
    fn put(&mut self, s: &[u8]);
    /// `b` を `n` 個書く。
    fn fill(&mut self, b: u8, n: usize);
}

impl Sink for Vec<u8> {
    fn put(&mut self, s: &[u8]) {
        self.extend_from_slice(s);
    }
    fn fill(&mut self, b: u8, n: usize) {
        self.resize(self.len() + n, b);
    }
}

impl Sink for crate::out::StickyOut {
    fn put(&mut self, s: &[u8]) {
        self.write(s);
    }
    fn fill(&mut self, b: u8, n: usize) {
        if b == b' ' {
            self.spaces(n as u64);
        } else {
            let chunk = [b; 512];
            let mut n = n;
            while n > 0 {
                let k = n.min(chunk.len());
                self.write(&chunk[..k]);
                n -= k;
            }
        }
    }
}

/// 書式化する時刻。
#[derive(Clone, Copy, Debug)]
pub struct Time<'a> {
    pub tm: &'a Tm,
    /// ナノ秒 (`%N`)。
    pub ns: i32,
    /// `%s` の秒数を求めるタイムゾーン (GNU と同じく `mktime_z (tz, tm)` で求め直す。
    /// glibc の mktime は前回の結果を覚えていて、曖昧な時刻の解釈に影響するため、呼び出しの
    /// 回数も GNU に合わせる)。`None` は UTC。
    pub tz: Option<&'a crate::datetime::tm::Tz>,
    /// `tm` の時刻 (エポックからの秒) が分かっていれば、`%s` は `tz` から求め直さずにこれを使う
    /// (pr・du。Windows の地方時は UCRT の `mktime` と規則が異なるため)。`None` なら GNU と同じく
    /// `mktime_z (tz, tm)` で求める。
    pub secs: Option<i64>,
}

const ABDAY: [&[u8]; 7] = [b"Sun", b"Mon", b"Tue", b"Wed", b"Thu", b"Fri", b"Sat"];
const DAY: [&[u8]; 7] = [
    b"Sunday",
    b"Monday",
    b"Tuesday",
    b"Wednesday",
    b"Thursday",
    b"Friday",
    b"Saturday",
];
const ABMON: [&[u8]; 12] = [
    b"Jan", b"Feb", b"Mar", b"Apr", b"May", b"Jun", b"Jul", b"Aug", b"Sep", b"Oct", b"Nov", b"Dec",
];
const MON: [&[u8]; 12] = [
    b"January",
    b"February",
    b"March",
    b"April",
    b"May",
    b"June",
    b"July",
    b"August",
    b"September",
    b"October",
    b"November",
    b"December",
];

/// `fprintftime`。`out` に書き、書いたバイト数を返す (失敗すれば `None`。GNU は 0 を返し、
/// それまでの出力は残る)。
pub fn fprintftime(out: &mut dyn Sink, format: &[u8], time: &Time) -> Option<usize> {
    let mut st = State {
        p: Some(out),
        maxsize: usize::MAX,
        i: 0,
    };
    internal(&mut st, format, time, false, 0, -1)
}

/// `nstrftime (buf, size, ...)`。`size` バイト (NUL を含む) に収まらなければ `None`。
pub fn nstrftime(size: usize, format: &[u8], time: &Time) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    let mut st = State {
        p: Some(&mut buf),
        maxsize: size,
        i: 0,
    };
    internal(&mut st, format, time, false, 0, -1)?;
    Some(buf)
}

struct State<'a> {
    /// 出力先 (`None` は長さだけ数える)。
    p: Option<&'a mut dyn Sink>,
    maxsize: usize,
    /// 書いたバイト数。
    i: usize,
}

/// 大文字・小文字の変換。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    Keep,
    Lower,
    Upper,
}

impl State<'_> {
    /// `width_add`: 幅 `width` まで `pad` で埋めてから `n` バイトの `s` を書く。
    fn add(&mut self, width: i32, pad: u8, s: &[u8], case: Case) -> Option<()> {
        let n = s.len();
        let w = if pad == b'-' || width < 0 {
            0
        } else {
            width as usize
        };
        let incr = n.max(w);
        if incr >= self.maxsize - self.i {
            return None;
        }
        if let Some(p) = self.p.as_deref_mut() {
            if n < w {
                p.fill(
                    if pad == b'0' || pad == b'+' {
                        b'0'
                    } else {
                        b' '
                    },
                    w - n,
                );
            }
            match case {
                Case::Keep => p.put(s),
                Case::Lower => p.put(&s.to_ascii_lowercase()),
                Case::Upper => p.put(&s.to_ascii_uppercase()),
            }
        }
        self.i += incr;
        Some(())
    }
}

/// `underlying_strftime`: libc の strftime で `" %<modifier><format_char>"` を書式化し、先頭の
/// 空白を除いた結果 (gnulib は C ロケールの名前や `E`・`O` の修飾子をこうして libc に任せる)。
fn underlying(modifier: u8, format_char: u8, tm: &Tm) -> Cow<'static, [u8]> {
    let ufmt: &[u8] = if modifier != 0 {
        &[b' ', b'%', modifier, format_char]
    } else {
        &[b' ', b'%', format_char]
    };
    #[cfg(unix)]
    {
        // C ロケールの名前は libc に聞かずに表から引く (結果は同じ。単体テストで確かめている)
        if let b'a' | b'A' | b'b' | b'h' | b'B' | b'p' = format_char {
            return emulate(ufmt, tm);
        }
        Cow::Owned(crate::datetime::sys::strftime(ufmt, tm))
    }
    #[cfg(not(unix))]
    {
        emulate(ufmt, tm)
    }
}

/// glibc の C ロケールの strftime の 1 つの指定 (`" %Od"` など) を真似る (libc の strftime が
/// glibc と異なる Windows で使う。Unix でも曜日・月の名前と AM/PM はこれで求める)。年は 4 桁に埋める (glibc は埋めないが、
/// 1000 年以降 (Windows で扱える 1601〜30827 年を含む) では同じ)。
fn emulate(ufmt: &[u8], tm: &Tm) -> Cow<'static, [u8]> {
    let fc = *ufmt.last().unwrap_or(&0);
    let name = |table: &[&'static [u8]], i: i32| -> Cow<'static, [u8]> {
        usize::try_from(i)
            .ok()
            .and_then(|i| table.get(i))
            .copied()
            .unwrap_or(b"?")
            .into()
    };
    let sub: Vec<u8> = match fc {
        b'a' => return name(&ABDAY, tm.wday),
        b'A' => return name(&DAY, tm.wday),
        b'b' | b'h' => return name(&ABMON, tm.mon),
        b'B' => return name(&MON, tm.mon),
        b'p' => {
            return if tm.hour > 11 {
                b"PM"[..].into()
            } else {
                b"AM"[..].into()
            }
        }
        b'c' => b"%a %b %e %H:%M:%S %Y".to_vec(),
        b'x' => b"%m/%d/%y".to_vec(),
        b'X' => b"%H:%M:%S".to_vec(),
        b'r' => b"%I:%M:%S %p".to_vec(),
        b'C' | b'Y' | b'y' | b'd' | b'e' | b'H' | b'I' | b'k' | b'l' | b'j' | b'M' | b'm'
        | b'S' | b'U' | b'u' | b'V' | b'g' | b'G' | b'W' | b'w' | b'z' => vec![b'%', fc],
        // glibc が知らない指定はそのまま
        _ => return ufmt[1..].to_vec().into(),
    };
    let mut out = Vec::new();
    let mut st = State {
        p: Some(&mut out),
        maxsize: usize::MAX,
        i: 0,
    };
    let time = Time {
        tm,
        ns: 0,
        tz: None,
        secs: None,
    };
    let _ = internal(&mut st, &sub, &time, false, 0, -1);
    out.into()
}

/// 年が閏年か (`__isleap`)。
fn is_leap(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// ISO 週の最初の日から `yday` (曜日 `wday`) までの日数 (`iso_week_days`)。
fn iso_week_days(yday: i32, wday: i32) -> i32 {
    let big_enough_multiple_of_7 = (366 / 7 + 2) * 7;
    yday - (yday - wday + 4 + big_enough_multiple_of_7) % 7 + 4 - 1
}

/// 数値の書式化の種類 (gnulib のラベル)。
#[derive(Clone, Copy, PartialEq, Eq)]
enum NumKind {
    /// `do_number` (符号の判定は `number_value < 0`)。
    Number,
    /// `do_number_spacepad`。
    SpacePad,
    /// `do_signed_number`。
    Signed,
    /// `do_yearish`。
    Yearish,
    /// `do_tz_offset`。
    TzOffset,
}

/// `__strftime_internal`。
fn internal(
    st: &mut State,
    format: &[u8],
    time: &Time,
    upcase: bool,
    yr_spec: u8,
    mut width: i32,
) -> Option<usize> {
    let tp = time.tm;
    let at = |k: usize| format.get(k).copied().unwrap_or(0);
    let mut hour12 = tp.hour;
    if hour12 > 12 {
        hour12 -= 12;
    } else if hour12 == 0 {
        hour12 = 12;
    }
    let zone: &[u8] = &tp.zone;
    let start_i = st.i;

    let mut f = 0usize;
    while f < format.len() {
        let mut pad: u8 = 0;
        let mut to_lowcase = false;
        let mut to_uppcase = upcase;
        let mut change_case = false;

        if format[f] != b'%' {
            st.add(width, pad, &format[f..=f], Case::Keep)?;
            width = -1;
            f += 1;
            continue;
        }
        let percent = f;
        loop {
            f += 1;
            match at(f) {
                c @ (b'_' | b'-' | b'+' | b'0') => pad = c,
                b'^' => to_uppcase = true,
                b'#' => change_case = true,
                _ => break,
            }
        }
        if at(f).is_ascii_digit() {
            width = 0;
            while at(f).is_ascii_digit() {
                width = width
                    .checked_mul(10)
                    .and_then(|w| w.checked_add(i32::from(at(f) - b'0')))
                    .unwrap_or(i32::MAX);
                f += 1;
            }
        }
        let modifier = match at(f) {
            c @ (b'E' | b'O') => {
                f += 1;
                c
            }
            _ => 0,
        };

        let case = |lower: bool, upper: bool| {
            if lower {
                Case::Lower
            } else if upper {
                Case::Upper
            } else {
                Case::Keep
            }
        };

        // 数値の指定は (桁数, 負か, 値, 種類) を求めて共通の処理に進む
        let mut num: Option<(i32, bool, u32, NumKind)> = None;
        let mut colon_mask = 0u32;
        let mut subfmt: Option<(&[u8], i32)> = None;
        let mut bad = false;
        // C ロケールの名前など、gnulib が libc の strftime に任せる指定 (underlying_strftime)
        let mut under = false;
        let mut format_char = at(f);

        match at(f) {
            b'%' => {
                if f - 1 != percent {
                    // bad_percent
                    f -= 1;
                    bad = true;
                } else {
                    st.add(width, pad, b"%", case(to_lowcase, to_uppcase))?;
                }
            }
            b'a' | b'A' => {
                if modifier != 0 {
                    bad = true;
                } else {
                    if change_case {
                        to_uppcase = true;
                        to_lowcase = false;
                    }
                    under = true;
                }
            }
            c @ (b'b' | b'h' | b'B') => {
                if c != b'B' && change_case {
                    to_uppcase = true;
                    to_lowcase = false;
                }
                if modifier == b'E' {
                    bad = true;
                } else {
                    if c == b'B' && change_case {
                        to_uppcase = true;
                        to_lowcase = false;
                    }
                    under = true;
                }
            }
            b'c' | b'x' | b'X' => {
                if modifier == b'O' {
                    bad = true;
                } else {
                    under = true;
                }
            }
            b'C' if modifier == b'E' => under = true,
            b'C' => {
                let negative_year = tp.year < -1900;
                let zero_thru_1899 = !negative_year & (tp.year < 0);
                let century = (tp.year - 99 * i32::from(zero_thru_1899)) / 100 + 19;
                num = Some((2, negative_year, century as u32, NumKind::Yearish));
            }
            b'D' => {
                if modifier != 0 {
                    bad = true;
                } else {
                    subfmt = Some((b"%m/%d/%y", -1));
                }
            }
            b'd' => {
                if modifier == b'E' {
                    bad = true;
                } else {
                    num = Some((2, false, tp.mday as u32, NumKind::Number));
                }
            }
            b'e' => {
                if modifier == b'E' {
                    bad = true;
                } else {
                    num = Some((2, false, tp.mday as u32, NumKind::SpacePad));
                }
            }
            b'F' => {
                if modifier != 0 {
                    bad = true;
                } else {
                    let subwidth = if pad == 0 && width < 0 {
                        pad = b'+';
                        4
                    } else {
                        (width.saturating_sub(6)).max(0)
                    };
                    subfmt = Some((b"%Y-%m-%d", subwidth));
                }
            }
            b'H' => {
                if modifier == b'E' {
                    bad = true;
                } else {
                    num = Some((2, false, tp.hour as u32, NumKind::Number));
                }
            }
            b'I' => {
                if modifier == b'E' {
                    bad = true;
                } else {
                    num = Some((2, false, hour12 as u32, NumKind::Number));
                }
            }
            b'k' => {
                if modifier == b'E' {
                    bad = true;
                } else {
                    num = Some((2, false, tp.hour as u32, NumKind::SpacePad));
                }
            }
            b'l' => {
                if modifier == b'E' {
                    bad = true;
                } else {
                    num = Some((2, false, hour12 as u32, NumKind::SpacePad));
                }
            }
            b'j' => {
                if modifier == b'E' {
                    bad = true;
                } else {
                    num = Some((
                        3,
                        tp.yday < -1,
                        (tp.yday as u32).wrapping_add(1),
                        NumKind::Signed,
                    ));
                }
            }
            b'M' => {
                if modifier == b'E' {
                    bad = true;
                } else {
                    num = Some((2, false, tp.min as u32, NumKind::Number));
                }
            }
            b'm' => {
                if modifier == b'E' {
                    bad = true;
                } else {
                    num = Some((
                        2,
                        tp.mon < -1,
                        (tp.mon as u32).wrapping_add(1),
                        NumKind::Signed,
                    ));
                }
            }
            b'N' => {
                if modifier == b'E' {
                    bad = true;
                } else {
                    let mut n = time.ns;
                    let ns_digits = 9;
                    if width <= 0 {
                        width = ns_digits;
                    }
                    let mut ndigs = ns_digits;
                    while width < ndigs || (1 < ndigs && n % 10 == 0) {
                        ndigs -= 1;
                        n /= 10;
                    }
                    let mut buf = [0u8; 9];
                    for j in (1..=ndigs as usize).rev() {
                        buf[j - 1] = (n % 10) as u8 + b'0';
                        n /= 10;
                    }
                    if pad == 0 {
                        pad = b'0';
                    }
                    st.add(0, pad, &buf[..ndigs as usize], case(to_lowcase, to_uppcase))?;
                    st.add(width - ndigs, pad, b"", Case::Keep)?;
                }
            }
            b'n' => st.add(width, pad, b"\n", Case::Keep)?,
            c @ (b'P' | b'p') => {
                if c == b'P' {
                    to_lowcase = true;
                    format_char = b'p';
                }
                if change_case {
                    to_uppcase = false;
                    to_lowcase = true;
                }
                under = true;
            }
            b'q' => {
                num = Some((
                    1,
                    false,
                    (((tp.mon.wrapping_mul(11)) >> 5) + 1) as u32,
                    NumKind::Signed,
                ));
            }
            b'R' => subfmt = Some((b"%H:%M", -1)),
            b'r' => under = true,
            b'S' => {
                if modifier == b'E' {
                    bad = true;
                } else {
                    num = Some((2, false, tp.sec as u32, NumKind::Number));
                }
            }
            b's' => {
                let t = match time.secs {
                    Some(t) => t,
                    None => {
                        let mut ltm = Tm {
                            yday: -1,
                            ..tp.clone()
                        };
                        let t = crate::datetime::tm::mktime_z(time.tz, &mut ltm);
                        if ltm.yday < 0 {
                            // EOVERFLOW: GNU はここで書式化をやめる
                            return None;
                        }
                        t
                    }
                };
                let digits = t.unsigned_abs().to_string();
                number_sign_and_padding(
                    st,
                    digits.as_bytes(),
                    1,
                    t < 0,
                    false,
                    pad,
                    width,
                    case(to_lowcase, to_uppcase),
                )?;
            }
            b'T' => subfmt = Some((b"%H:%M:%S", -1)),
            b't' => st.add(width, pad, b"\t", Case::Keep)?,
            b'u' => {
                num = Some((
                    1,
                    false,
                    ((tp.wday - 1 + 7) % 7 + 1) as u32,
                    NumKind::Number,
                ))
            }
            b'U' => {
                if modifier == b'E' {
                    bad = true;
                } else {
                    num = Some((
                        2,
                        false,
                        ((tp.yday - tp.wday + 7) / 7) as u32,
                        NumKind::Number,
                    ));
                }
            }
            c @ (b'V' | b'g' | b'G') => {
                if modifier == b'E' {
                    bad = true;
                } else {
                    let year = tp.year.wrapping_add(if tp.year < 0 {
                        1900 % 400
                    } else {
                        1900 % 400 - 400
                    });
                    let mut year_adjust = 0;
                    let mut days = iso_week_days(tp.yday, tp.wday);
                    if days < 0 {
                        year_adjust = -1;
                        days = iso_week_days(
                            tp.yday + (365 + i32::from(is_leap(year.wrapping_sub(1)))),
                            tp.wday,
                        );
                    } else {
                        let d = iso_week_days(tp.yday - (365 + i32::from(is_leap(year))), tp.wday);
                        if 0 <= d {
                            year_adjust = 1;
                            days = d;
                        }
                    }
                    num = Some(match c {
                        b'g' => {
                            let yy = (tp.year % 100 + year_adjust) % 100;
                            let v = if 0 <= yy {
                                yy
                            } else if tp.year < -1900 - year_adjust {
                                -yy
                            } else {
                                yy + 100
                            };
                            (2, false, v as u32, NumKind::Yearish)
                        }
                        b'G' => (
                            4,
                            tp.year < -1900 - year_adjust,
                            (tp.year as u32)
                                .wrapping_add(1900)
                                .wrapping_add(year_adjust as u32),
                            NumKind::Yearish,
                        ),
                        _ => (2, false, (days / 7 + 1) as u32, NumKind::Number),
                    });
                }
            }
            b'W' => {
                if modifier == b'E' {
                    bad = true;
                } else {
                    num = Some((
                        2,
                        false,
                        ((tp.yday - (tp.wday - 1 + 7) % 7 + 7) / 7) as u32,
                        NumKind::Number,
                    ));
                }
            }
            b'w' => {
                if modifier == b'E' {
                    bad = true;
                } else {
                    num = Some((1, false, tp.wday as u32, NumKind::Number));
                }
            }
            b'Y' | b'y' if modifier == b'E' => under = true,
            b'Y' => {
                if modifier == b'O' {
                    bad = true;
                } else {
                    num = Some((
                        4,
                        tp.year < -1900,
                        (tp.year as u32).wrapping_add(1900),
                        NumKind::Yearish,
                    ));
                }
            }
            b'y' => {
                let mut yy = tp.year % 100;
                if yy < 0 {
                    yy = if tp.year < -1900 { -yy } else { yy + 100 };
                }
                num = Some((2, false, yy as u32, NumKind::Yearish));
            }
            b'Z' => {
                if change_case {
                    to_uppcase = false;
                    to_lowcase = true;
                }
                st.add(width, pad, zone, case(to_lowcase, to_uppcase))?;
            }
            c @ (b':' | b'z') => {
                let mut colons = 0;
                let mut ok = true;
                if c == b':' {
                    colons = 1;
                    while at(f + colons) == b':' {
                        colons += 1;
                    }
                    if at(f + colons) != b'z' {
                        ok = false;
                    } else {
                        f += colons;
                    }
                }
                if !ok {
                    bad = true;
                } else if tp.isdst >= 0 {
                    let diff = tp.gmtoff as i32;
                    let negative = diff < 0 || (diff == 0 && zone.first() == Some(&b'-'));
                    let hour_diff = diff / 60 / 60;
                    let min_diff = diff / 60 % 60;
                    let sec_diff = diff % 60;
                    let hh_mm = (6, 0o4, hour_diff * 100 + min_diff);
                    let hh_mm_ss = (9, 0o24, hour_diff * 10000 + min_diff * 100 + sec_diff);
                    let spec = match colons {
                        0 => Some((5, 0, hour_diff * 100 + min_diff)),
                        1 => Some(hh_mm),
                        2 => Some(hh_mm_ss),
                        3 => Some(if sec_diff != 0 {
                            hh_mm_ss
                        } else if min_diff != 0 {
                            hh_mm
                        } else {
                            (3, 0, hour_diff)
                        }),
                        _ => None,
                    };
                    match spec {
                        Some((d, mask, v)) => {
                            colon_mask = mask;
                            num = Some((d, negative, v as u32, NumKind::TzOffset));
                        }
                        None => bad = true,
                    }
                }
            }
            0 => {
                // 書式の末尾の `%` (bad_percent)
                f -= 1;
                bad = true;
            }
            _ => bad = true,
        }

        if bad {
            st.add(
                width,
                pad,
                &format[percent..=f],
                case(to_lowcase, to_uppcase),
            )?;
        } else if under {
            let s = underlying(modifier, format_char, tp);
            st.add(width, pad, &s, case(to_lowcase, to_uppcase))?;
        } else if let Some((sub, subwidth)) = subfmt {
            // subformat: 長さを数えてから幅まで埋めて書く
            let mut count = State {
                p: None,
                maxsize: usize::MAX,
                i: 0,
            };
            let len = internal(&mut count, sub, time, to_uppcase, pad, subwidth)?;
            let w = if pad == b'-' || width < 0 {
                0
            } else {
                width as usize
            };
            let incr = len.max(w);
            if incr >= st.maxsize - st.i {
                return None;
            }
            if let Some(p) = st.p.as_deref_mut() {
                if len < w {
                    p.fill(
                        if pad == b'0' || pad == b'+' {
                            b'0'
                        } else {
                            b' '
                        },
                        w - len,
                    );
                }
                let mut inner = State {
                    p: Some(p),
                    maxsize: st.maxsize - st.i,
                    i: 0,
                };
                internal(&mut inner, sub, time, to_uppcase, pad, subwidth)?;
            }
            st.i += incr;
        } else if let Some((digits, mut negative, mut u, kind)) = num {
            let always_sign;
            match kind {
                NumKind::TzOffset => always_sign = true,
                NumKind::Yearish => {
                    if pad == 0 {
                        pad = yr_spec;
                    }
                    always_sign = pad == b'+'
                        && ((if digits == 2 { 99 } else { 9999 }) < u || digits < width);
                }
                NumKind::SpacePad | NumKind::Number => {
                    if kind == NumKind::SpacePad && pad == 0 {
                        pad = b'_';
                    }
                    negative = (u as i32) < 0;
                    always_sign = false;
                }
                NumKind::Signed => always_sign = false,
            }
            if kind != NumKind::TzOffset {
                colon_mask = 0;
            }
            // do_number_body: `O` (代わりの数字) は libc の strftime に任せる
            if modifier == b'O' && !negative {
                let s = underlying(modifier, format_char, tp);
                st.add(width, pad, &s, case(to_lowcase, to_uppcase))?;
                width = -1;
                f += 1;
                continue;
            }
            if negative {
                u = u.wrapping_neg();
            }
            let mut buf = [0u8; 16];
            let mut b = buf.len();
            loop {
                if colon_mask & 1 != 0 {
                    b -= 1;
                    buf[b] = b':';
                }
                colon_mask >>= 1;
                b -= 1;
                buf[b] = (u % 10) as u8 + b'0';
                u /= 10;
                if u == 0 && colon_mask == 0 {
                    break;
                }
            }
            number_sign_and_padding(
                st,
                &buf[b..],
                digits,
                negative,
                always_sign,
                pad,
                width,
                case(to_lowcase, to_uppcase),
            )?;
        }
        width = -1;
        f += 1;
    }
    Some(st.i - start_i)
}

/// `do_number_sign_and_padding`。
#[expect(clippy::too_many_arguments, reason = "gnulib の局所変数をそのまま渡す")]
fn number_sign_and_padding(
    st: &mut State,
    digits_buf: &[u8],
    digits: i32,
    negative: bool,
    always_sign: bool,
    mut pad: u8,
    mut width: i32,
    case: Case,
) -> Option<()> {
    if pad == 0 {
        pad = b'0';
    }
    if width < 0 {
        width = digits;
    }
    let sign_char = if negative {
        Some(b'-')
    } else if always_sign {
        Some(b'+')
    } else {
        None
    };
    let numlen = digits_buf.len() as i32;
    let shortage = width
        .saturating_sub(i32::from(sign_char.is_some()))
        .saturating_sub(numlen);
    let padding = if pad == b'-' || shortage <= 0 {
        0
    } else {
        shortage
    };
    if let Some(sc) = sign_char {
        if pad == b'_' {
            if let Some(p) = st.p.as_deref_mut() {
                p.fill(b' ', padding as usize);
            }
            st.i += padding as usize;
            width -= padding;
        }
        st.add(0, pad, &[sc], Case::Keep)?;
        width = width.saturating_sub(1);
    }
    st.add(width, pad, digits_buf, case)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(format: &str, tm: &Tm, ns: i32) -> String {
        let mut out = Vec::new();
        fprintftime(
            &mut out,
            format.as_bytes(),
            &Time {
                tm,
                ns,
                tz: None,
                secs: None,
            },
        );
        String::from_utf8(out).unwrap()
    }

    fn sample() -> Tm {
        // 2006-08-14 02:34:56 (月曜) -0600
        Tm {
            sec: 56,
            min: 34,
            hour: 2,
            mday: 14,
            mon: 7,
            year: 106,
            wday: 1,
            yday: 225,
            isdst: 1,
            gmtoff: -6 * 3600,
            zone: b"MDT"[..].into(),
        }
    }

    /// Windows 用の真似 (`emulate`) が glibc の strftime と同じ結果になるか (1970〜3000 年)。
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn emulation_matches_glibc() {
        // gnulib が libc に任せる組み合わせ
        let combos: &[(&[u8], &[u8])] = &[
            (b"aA", b"\0"),
            (b"bhB", b"\0O"),
            (b"cxX", b"\0E"),
            (b"pr", b"\0EO"),
            (b"CYy", b"E"),
            (b"CydeHIkljMmSUuVgGWwzq:", b"O"),
        ];
        let mut t: i64 = 0;
        // 32 ビットの time_t (i686) では 2038 年まで
        let limit: i64 = if std::mem::size_of::<libc::time_t>() < 8 {
            i64::from(i32::MAX)
        } else {
            32_503_680_000
        };
        while t < limit {
            let tm = crate::datetime::gmtime(t).unwrap();
            for &(chars, mods) in combos {
                for (&c, &m) in chars.iter().flat_map(|c| mods.iter().map(move |m| (c, m))) {
                    let mut ufmt = vec![b' ', b'%'];
                    if m != 0 {
                        ufmt.push(m);
                    }
                    ufmt.push(c);
                    assert_eq!(
                        emulate(&ufmt, &tm),
                        crate::datetime::sys::strftime(&ufmt, &tm),
                        "{t} {}",
                        String::from_utf8_lossy(&ufmt)
                    );
                }
            }
            t += 987_654_321;
        }
    }

    #[test]
    fn basic() {
        let tm = sample();
        assert_eq!(
            fmt("%a %b %e %H:%M:%S %Z %Y", &tm, 0),
            "Mon Aug 14 02:34:56 MDT 2006"
        );
        assert_eq!(
            fmt("%F %T %z %:z %::z %:::z", &tm, 0),
            "2006-08-14 02:34:56 -0600 -06:00 -06:00:00 -06"
        );
        assert_eq!(
            fmt("%^a %#Z %-d %_H %10N %3N", &tm, 123_456_789),
            "MON mdt 14  2 1234567890 123"
        );
        assert_eq!(
            fmt("%q %j %U %W %V %G %g %C %y", &tm, 0),
            "3 226 33 33 33 2006 06 20 06"
        );
        assert_eq!(fmt("%5%%:x%", &tm, 0), "   %5%:x%");
    }
}
