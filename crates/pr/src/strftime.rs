//! 日付の書式化 (gnulib の `nstrftime` を C ロケールで動かした場合と同じ結果)。
//!
//! GNU coreutils の `nstrftime` は、曜日・月の名前・午前/午後・`%c`・`%x`・`%X`・`%r` と
//! `E`・`O` 修飾子付きの変換を libc の `strftime` に任せる。本実装はそれらを C ロケールの
//! 値 (`Sun`・`Jan`・`AM`・`%a %b %e %H:%M:%S %Y` 等) で書式化する。
//!
//! 対応する変換: `%a %A %b %B %c %C %d %D %e %F %g %G %h %H %I %j %k %l %m %M %n %N %p %P
//! %q %r %R %s %S %t %T %u %U %V %w %W %x %X %y %Y %z %:z %::z %:::z %Z %%`、
//! フラグ `_ - 0 + ^ #`、幅、修飾子 `E`・`O`。不明な変換は `%` から書式の文字までをそのまま
//! 出力する (gnulib と同じ)。

use crate::time::Tm;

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

/// 書式化に使う時刻。
pub struct Time<'a> {
    pub tm: &'a Tm,
    /// ナノ秒 (`%N`)
    pub ns: i32,
    /// UNIX 時刻 (`%s`)
    pub t: i64,
}

/// `format` に従って `time` を書式化する。
pub fn nstrftime(format: &[u8], time: &Time) -> Vec<u8> {
    let mut out = Vec::new();
    internal(&mut out, format, time, false, 0, -1);
    out
}

/// 1 つの変換の状態 (フラグ・幅・大文字小文字の変換)。
struct Spec {
    pad: u8,
    width: i32,
    to_lowcase: bool,
    to_uppcase: bool,
}

impl Spec {
    /// 幅に足りない分の詰め物の数。
    fn padding(&self, n: usize) -> usize {
        let w = if self.pad == b'-' || self.width < 0 {
            0
        } else {
            self.width as usize
        };
        w.saturating_sub(n)
    }

    fn pad_byte(&self) -> u8 {
        if self.pad == b'0' || self.pad == b'+' {
            b'0'
        } else {
            b' '
        }
    }

    /// gnulib の `add` (幅まで詰め物をしてから `s` をそのまま出力する)。
    fn add(&self, out: &mut Vec<u8>, s: &[u8]) {
        let delta = self.padding(s.len());
        out.resize(out.len() + delta, self.pad_byte());
        out.extend_from_slice(s);
    }

    /// gnulib の `cpy` (幅まで詰め物をしてから、大文字・小文字を変換して出力する)。
    fn cpy(&self, out: &mut Vec<u8>, s: &[u8]) {
        let delta = self.padding(s.len());
        out.resize(out.len() + delta, self.pad_byte());
        if self.to_lowcase {
            out.extend(s.iter().map(u8::to_ascii_lowercase));
        } else if self.to_uppcase {
            out.extend(s.iter().map(u8::to_ascii_uppercase));
        } else {
            out.extend_from_slice(s);
        }
    }
}

/// 数値の変換の種類 (gnulib の `do_number` 等の飛び先)。
enum Num {
    /// `DO_NUMBER`
    Number(i32),
    /// `DO_NUMBER_SPACEPAD`
    SpacePad(i32),
    /// `DO_SIGNED_NUMBER`
    Signed(bool, u32),
    /// `DO_YEARISH`
    Yearish(bool, u32),
    /// `DO_TZ_OFFSET` (コロンの位置のマスク)
    TzOffset(bool, u32, u32),
}

fn is_leap(y: i32) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

/// ISO 週の 1 週目の初日から `yday` までの日数。
fn iso_week_days(yday: i32, wday: i32) -> i32 {
    const BIG_ENOUGH_MULTIPLE_OF_7: i32 = (366 / 7 + 2) * 7;
    yday - (yday - wday + 4 + BIG_ENOUGH_MULTIPLE_OF_7) % 7 + 4 - 1
}

/// gnulib の `__strftime_internal`。
fn internal(out: &mut Vec<u8>, format: &[u8], time: &Time, upcase: bool, yr_spec: u8, width0: i32) {
    let tp = time.tm;
    let at = |i: usize| format.get(i).copied().unwrap_or(0);
    let mut hour12 = tp.hour;
    if hour12 > 12 {
        hour12 -= 12;
    } else if hour12 == 0 {
        hour12 = 12;
    }

    let mut width = width0;
    let mut f = 0;
    while f < format.len() {
        let mut spec = Spec {
            pad: 0,
            width,
            to_lowcase: false,
            to_uppcase: upcase,
        };
        width = -1;
        if format[f] != b'%' {
            spec.add(out, &format[f..f + 1]);
            f += 1;
            continue;
        }
        let percent = f;
        let mut change_case = false;
        loop {
            f += 1;
            match at(f) {
                c @ (b'_' | b'-' | b'+' | b'0') => spec.pad = c,
                b'^' => spec.to_uppcase = true,
                b'#' => change_case = true,
                _ => break,
            }
        }
        if at(f).is_ascii_digit() {
            spec.width = 0;
            while at(f).is_ascii_digit() {
                spec.width = spec
                    .width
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
        let format_char = at(f);

        // 不正な書式: `%` から現在の文字までをそのまま出力する
        macro_rules! bad_format {
            () => {{
                spec.cpy(out, &format[percent..=f.min(format.len() - 1)]);
                f += 1;
                continue;
            }};
        }

        let num = match format_char {
            b'%' => {
                if f - 1 != percent {
                    // bad_percent
                    f -= 1;
                    bad_format!();
                }
                spec.add(out, b"%");
                f += 1;
                continue;
            }
            b'a' | b'A' => {
                if modifier != 0 {
                    bad_format!();
                }
                if change_case {
                    spec.to_uppcase = true;
                    spec.to_lowcase = false;
                }
                let names = if format_char == b'a' { &ABDAY } else { &DAY };
                spec.cpy(out, name(names, tp.wday));
                f += 1;
                continue;
            }
            b'b' | b'h' | b'B' => {
                if change_case {
                    spec.to_uppcase = true;
                    spec.to_lowcase = false;
                }
                if modifier == b'E' {
                    bad_format!();
                }
                let names = if format_char == b'B' { &MON } else { &ABMON };
                spec.cpy(out, name(names, tp.mon));
                f += 1;
                continue;
            }
            b'c' | b'x' | b'X' | b'r' => {
                if modifier == b'O' && format_char != b'r' {
                    bad_format!();
                }
                let sub: &[u8] = match format_char {
                    b'c' => b"%a %b %e %H:%M:%S %Y",
                    b'x' => b"%m/%d/%y",
                    b'X' => b"%H:%M:%S",
                    _ => b"%I:%M:%S %p",
                };
                let mut buf = Vec::new();
                internal(&mut buf, sub, time, false, 0, -1);
                spec.cpy(out, &buf);
                f += 1;
                continue;
            }
            b'C' => {
                if modifier == b'E' {
                    underlying(out, &spec, b'C', time);
                    f += 1;
                    continue;
                }
                let negative_year = tp.year < -1900;
                let zero_thru_1899 = !negative_year && tp.year < 0;
                let century = (tp.year - 99 * i32::from(zero_thru_1899)) / 100 + 1900 / 100;
                Num::Yearish(negative_year, century as u32)
            }
            b'D' | b'R' | b'T' => {
                if format_char == b'D' && modifier != 0 {
                    bad_format!();
                }
                let sub: &[u8] = match format_char {
                    b'D' => b"%m/%d/%y",
                    b'R' => b"%H:%M",
                    _ => b"%H:%M:%S",
                };
                let mut buf = Vec::new();
                internal(&mut buf, sub, time, spec.to_uppcase, spec.pad, -1);
                spec.add(out, &buf);
                f += 1;
                continue;
            }
            b'F' => {
                if modifier != 0 {
                    bad_format!();
                }
                let subwidth = if spec.pad == 0 && spec.width < 0 {
                    spec.pad = b'+';
                    4
                } else {
                    (spec.width - 6).max(0)
                };
                let mut buf = Vec::new();
                internal(
                    &mut buf,
                    b"%Y-%m-%d",
                    time,
                    spec.to_uppcase,
                    spec.pad,
                    subwidth,
                );
                spec.add(out, &buf);
                f += 1;
                continue;
            }
            b'd' => {
                if modifier == b'E' {
                    bad_format!();
                }
                Num::Number(tp.mday)
            }
            b'e' => {
                if modifier == b'E' {
                    bad_format!();
                }
                Num::SpacePad(tp.mday)
            }
            b'H' | b'I' | b'M' | b'S' | b'W' | b'w' | b'U' => {
                if modifier == b'E' {
                    bad_format!();
                }
                Num::Number(match format_char {
                    b'H' => tp.hour,
                    b'I' => hour12,
                    b'M' => tp.min,
                    b'S' => tp.sec,
                    b'W' => (tp.yday - (tp.wday - 1 + 7) % 7 + 7) / 7,
                    b'w' => tp.wday,
                    _ => (tp.yday - tp.wday + 7) / 7,
                })
            }
            b'k' | b'l' => {
                if modifier == b'E' {
                    bad_format!();
                }
                Num::SpacePad(if format_char == b'k' { tp.hour } else { hour12 })
            }
            b'j' => {
                if modifier == b'E' {
                    bad_format!();
                }
                Num::Signed(tp.yday < -1, (tp.yday as u32).wrapping_add(1))
            }
            b'm' => {
                if modifier == b'E' {
                    bad_format!();
                }
                Num::Signed(tp.mon < -1, (tp.mon as u32).wrapping_add(1))
            }
            b'N' => {
                if modifier == b'E' {
                    bad_format!();
                }
                let mut n = time.ns;
                let ns_digits = 9;
                if spec.width <= 0 {
                    spec.width = ns_digits;
                }
                let mut ndigs = ns_digits;
                while spec.width < ndigs || (1 < ndigs && n % 10 == 0) {
                    ndigs -= 1;
                    n /= 10;
                }
                let mut buf = vec![0u8; ndigs as usize];
                for j in (0..ndigs as usize).rev() {
                    buf[j] = (n % 10) as u8 + b'0';
                    n /= 10;
                }
                if spec.pad == 0 {
                    spec.pad = b'0';
                }
                out.extend_from_slice(&buf);
                let rest = Spec {
                    width: spec.width - ndigs,
                    ..spec
                };
                rest.add(out, b"");
                f += 1;
                continue;
            }
            b'n' | b't' => {
                spec.add(out, if format_char == b'n' { b"\n" } else { b"\t" });
                f += 1;
                continue;
            }
            b'P' | b'p' => {
                if format_char == b'P' {
                    spec.to_lowcase = true;
                }
                if change_case {
                    spec.to_uppcase = false;
                    spec.to_lowcase = true;
                }
                spec.cpy(out, if tp.hour > 11 { b"PM" } else { b"AM" });
                f += 1;
                continue;
            }
            b'q' => Num::Signed(false, (((tp.mon * 11) >> 5) + 1) as u32),
            b's' => {
                let negative = time.t < 0;
                let digits = time.t.unsigned_abs().to_string();
                sign_and_padding(out, &mut spec, 1, negative, false, digits.as_bytes());
                f += 1;
                continue;
            }
            b'u' => Num::Number((tp.wday - 1 + 7) % 7 + 1),
            b'V' | b'g' | b'G' => {
                if modifier == b'E' {
                    bad_format!();
                }
                let year = tp.year
                    + if tp.year < 0 {
                        1900 % 400
                    } else {
                        1900 % 400 - 400
                    };
                let mut year_adjust = 0;
                let mut days = iso_week_days(tp.yday, tp.wday);
                if days < 0 {
                    year_adjust = -1;
                    days = iso_week_days(tp.yday + (365 + i32::from(is_leap(year - 1))), tp.wday);
                } else {
                    let d = iso_week_days(tp.yday - (365 + i32::from(is_leap(year))), tp.wday);
                    if 0 <= d {
                        year_adjust = 1;
                        days = d;
                    }
                }
                match format_char {
                    b'g' => {
                        let yy = (tp.year % 100 + year_adjust) % 100;
                        let v = if 0 <= yy {
                            yy
                        } else if tp.year < -1900 - year_adjust {
                            -yy
                        } else {
                            yy + 100
                        };
                        Num::Yearish(false, v as u32)
                    }
                    b'G' => Num::Yearish(
                        tp.year < -1900 - year_adjust,
                        (tp.year as u32)
                            .wrapping_add(1900)
                            .wrapping_add(year_adjust as u32),
                    ),
                    _ => Num::Number(days / 7 + 1),
                }
            }
            b'Y' => {
                if modifier == b'E' {
                    underlying(out, &spec, b'Y', time);
                    f += 1;
                    continue;
                }
                if modifier == b'O' {
                    bad_format!();
                }
                Num::Yearish(tp.year < -1900, (tp.year as u32).wrapping_add(1900))
            }
            b'y' => {
                if modifier == b'E' {
                    underlying(out, &spec, b'y', time);
                    f += 1;
                    continue;
                }
                let mut yy = tp.year % 100;
                if yy < 0 {
                    yy = if tp.year < -1900 { -yy } else { yy + 100 };
                }
                Num::Yearish(false, yy as u32)
            }
            b'Z' => {
                if change_case {
                    spec.to_uppcase = false;
                    spec.to_lowcase = true;
                }
                spec.cpy(out, &tp.zone);
                f += 1;
                continue;
            }
            b':' | b'z' => {
                let mut colons = 0;
                if format_char == b':' {
                    colons = 1;
                    while at(f + colons) == b':' {
                        colons += 1;
                    }
                    if at(f + colons) != b'z' {
                        bad_format!();
                    }
                    f += colons;
                }
                if tp.isdst < 0 {
                    f += 1;
                    continue;
                }
                let diff = tp.gmtoff as i32;
                let negative = diff < 0 || (diff == 0 && tp.zone.first() == Some(&b'-'));
                let hour_diff = diff / 60 / 60;
                let min_diff = diff / 60 % 60;
                let sec_diff = diff % 60;
                let hh_mm = (hour_diff * 100 + min_diff) as u32;
                let hh_mm_ss = (hour_diff * 10000 + min_diff * 100 + sec_diff) as u32;
                let (digits, mask, v) = match colons {
                    0 => (5, 0, hh_mm),
                    1 => (6, 0o4, hh_mm),
                    2 => (9, 0o24, hh_mm_ss),
                    3 if sec_diff != 0 => (9, 0o24, hh_mm_ss),
                    3 if min_diff != 0 => (6, 0o4, hh_mm),
                    3 => (3, 0, hour_diff as u32),
                    _ => bad_format!(),
                };
                number(
                    out,
                    &mut spec,
                    modifier,
                    yr_spec,
                    digits,
                    Num::TzOffset(negative, v, mask),
                    format_char,
                    time,
                );
                f += 1;
                continue;
            }
            0 => {
                // `%` で書式が終わる (GNU の拡張)
                f -= 1;
                bad_format!();
            }
            _ => bad_format!(),
        };
        let digits = match format_char {
            b'C' | b'd' | b'e' | b'H' | b'I' | b'M' | b'S' | b'W' | b'U' | b'k' | b'l' | b'm'
            | b'g' | b'V' | b'y' => 2,
            b'j' => 3,
            b'Y' | b'G' => 4,
            _ => 1,
        };
        number(
            out,
            &mut spec,
            modifier,
            yr_spec,
            digits,
            num,
            format_char,
            time,
        );
        f += 1;
    }
}

fn name<'a>(names: &[&'a [u8]], i: i32) -> &'a [u8] {
    usize::try_from(i)
        .ok()
        .and_then(|i| names.get(i).copied())
        .unwrap_or(b"?")
}

/// libc の `strftime` に任せる変換 (C ロケールでは修飾子の無い変換と同じ結果) を、
/// フラグ無しで書式化してから幅と大文字・小文字の変換を行う。
fn underlying(out: &mut Vec<u8>, spec: &Spec, format_char: u8, time: &Time) {
    let mut buf = Vec::new();
    internal(&mut buf, &[b'%', format_char], time, false, 0, -1);
    spec.cpy(out, &buf);
}

/// 数値の変換 (gnulib の `do_number` から `do_number_sign_and_padding` まで)。
#[expect(
    clippy::too_many_arguments,
    reason = "gnulib の goto の飛び先の状態をそのまま渡す"
)]
fn number(
    out: &mut Vec<u8>,
    spec: &mut Spec,
    modifier: u8,
    yr_spec: u8,
    digits: i32,
    num: Num,
    format_char: u8,
    time: &Time,
) {
    let (negative, u, always_sign, mask) = match num {
        Num::TzOffset(negative, u, mask) => (negative, u, true, mask),
        Num::Yearish(negative, u) => {
            if spec.pad == 0 {
                spec.pad = yr_spec;
            }
            let always = spec.pad == b'+'
                && ((if digits == 2 { 99 } else { 9999 }) < u || digits < spec.width);
            (negative, u, always, 0)
        }
        Num::SpacePad(v) | Num::Number(v) => {
            if matches!(num, Num::SpacePad(_)) && spec.pad == 0 {
                spec.pad = b'_';
            }
            (v < 0, v as u32, false, 0)
        }
        Num::Signed(negative, u) => (negative, u, false, 0),
    };
    if modifier == b'O' && !negative {
        // gnulib は libc の strftime に `%O` と書式の文字を渡す。glibc は `%O:` (`%O:z` 等)・
        // `%Oq` を知らないため文字どおり出力する。それ以外は、C ロケールに代替の数字が無いため
        // 通常の数字になる
        if matches!(format_char, b':' | b'q') {
            spec.cpy(out, &[b'%', b'O', format_char]);
            return;
        }
        let mut buf = Vec::new();
        internal(&mut buf, &[b'%', format_char], time, false, 0, -1);
        spec.cpy(out, &buf);
        return;
    }
    let mut u = if negative { u.wrapping_neg() } else { u };
    let mut mask = mask;
    let mut buf = Vec::new();
    loop {
        if mask & 1 != 0 {
            buf.push(b':');
        }
        mask >>= 1;
        buf.push((u % 10) as u8 + b'0');
        u /= 10;
        if u == 0 && mask == 0 {
            break;
        }
    }
    buf.reverse();
    sign_and_padding(out, spec, digits, negative, always_sign, &buf);
}

/// gnulib の `do_number_sign_and_padding`。
fn sign_and_padding(
    out: &mut Vec<u8>,
    spec: &mut Spec,
    digits: i32,
    negative: bool,
    always_sign: bool,
    num: &[u8],
) {
    if spec.pad == 0 {
        spec.pad = b'0';
    }
    if spec.width < 0 {
        spec.width = digits;
    }
    let sign = if negative {
        Some(b'-')
    } else if always_sign {
        Some(b'+')
    } else {
        None
    };
    if let Some(sign) = sign {
        let shortage = i64::from(spec.width) - 1 - num.len() as i64;
        let padding = if spec.pad == b'-' || shortage <= 0 {
            0
        } else {
            shortage
        };
        if spec.pad == b'_' {
            out.resize(out.len() + padding as usize, b' ');
            spec.width -= padding as i32;
        }
        out.push(sign);
        spec.width -= 1;
    }
    spec.cpy(out, num);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tm() -> Tm {
        // 2024-03-05 14:07:09 (火曜) JST
        Tm {
            sec: 9,
            min: 7,
            hour: 14,
            mday: 5,
            mon: 2,
            year: 124,
            wday: 2,
            yday: 64,
            isdst: 0,
            gmtoff: 9 * 3600,
            zone: b"JST".to_vec(),
        }
    }

    fn fmt(f: &str) -> String {
        let tm = tm();
        let time = Time {
            tm: &tm,
            ns: 123_400_000,
            t: 1_709_615_229,
        };
        String::from_utf8(nstrftime(f.as_bytes(), &time)).unwrap()
    }

    #[test]
    fn basic() {
        assert_eq!(fmt("%Y-%m-%d %H:%M"), "2024-03-05 14:07");
        assert_eq!(fmt("%b %e %H:%M %Y"), "Mar  5 14:07 2024");
        assert_eq!(fmt("%c"), "Tue Mar  5 14:07:09 2024");
        assert_eq!(fmt("%D %T %R %r"), "03/05/24 14:07:09 14:07 02:07:09 PM");
        assert_eq!(fmt("%a %A %^B %#b %P %p"), "Tue Tuesday MARCH MAR pm PM");
        assert_eq!(
            fmt("%j %U %W %V %G %g %u %w %q"),
            "065 09 10 10 2024 24 2 2 1"
        );
        assert_eq!(
            fmt("%z %:z %::z %:::z %Z %#Z"),
            "+0900 +09:00 +09:00:00 +09 JST jst"
        );
        assert_eq!(fmt("%s %N %3N %-N"), "1709615229 123400000 123 1234");
        assert_eq!(fmt("%C %y %I %l %k"), "20 24 02  2 14");
    }

    #[test]
    fn flags_and_bad_formats() {
        assert_eq!(fmt("%-d %_m %05e %10A|"), "5  3 00005    Tuesday|");
        assert_eq!(fmt("%F %+12F %10F"), "2024-03-05 +02024-03-05 2024-03-05");
        assert_eq!(fmt("%Q %5Q %:x %Ed %"), "%Q   %5Q %:x %Ed %");
        assert_eq!(fmt("%5%"), "   %5%");
        assert_eq!(fmt("%Od %Ey %_5Oe"), "05 24     5");
        assert_eq!(fmt("%O:z|%O::z|%5Oq|%Oq"), "%O:|%O:|  %Oq|%Oq");
    }
}
