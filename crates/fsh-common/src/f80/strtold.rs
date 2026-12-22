//! glibc の `strtold` (C ロケール、x86 の 80 ビット) 相当の解析。
//!
//! 10 進数は正確に丸める (最近接偶数)。ほとんどの値は [`dec2f80`] の 128 ビットの計算で決まり、
//! 決まらない場合だけ多倍長整数で割り算する。あふれと 0 以外へのアンダーフローは glibc と同じく
//! `ERANGE` になる。
//!
//! glibc との差: 1 万桁を超える数字で書いた非正規化数 (`1e-4932` 程度より小さい値) では、glibc が
//! 最後の桁を誤って丸めたり `ERANGE` にしなかったりすることがあるが、ここでは正確に丸める。

use super::{dec2f80, round_parts, Kind, RoundFlags, F80};
use crate::bignum::{self, BigUint};
use crate::ctype::is_space;

/// [`strtold`] の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Strtold {
    pub value: F80,
    /// 読んだバイト数 (数値として読めなければ 0)。
    pub len: usize,
    /// `errno` が `ERANGE` になるか。
    pub range_error: bool,
}

/// gnulib の `xstrtold (s, NULL, &d, cl_strtold)`。全体が数値で、0 以外への
/// アンダーフローやあふれが無ければ値を返す。
pub fn xstrtold(s: &[u8]) -> Option<F80> {
    let r = strtold(s);
    let bad = r.len == 0 || r.len != s.len() || (!r.value.is_zero() && r.range_error);
    (!bad).then_some(r.value)
}

fn starts_with_ignore_case(s: &[u8], prefix: &[u8]) -> bool {
    s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// glibc の `strtold` (C ロケール、x86 の 80 ビット)。
pub fn strtold(s: &[u8]) -> Strtold {
    let none = Strtold {
        value: F80::ZERO,
        len: 0,
        range_error: false,
    };
    let mut i = 0;
    while i < s.len() && is_space(s[i]) {
        i += 1;
    }
    let neg = match s.get(i) {
        Some(b'-') => {
            i += 1;
            true
        }
        Some(b'+') => {
            i += 1;
            false
        }
        _ => false,
    };
    let rest = &s[i..];
    // ほとんどの入力は数字で始まるので、先に見分ける
    let (value, len, flags) = if matches!(rest.first(), Some(b'0'..=b'9' | b'.')) {
        match parse_hex(rest).or_else(|| parse_dec(rest)) {
            Some(r) => r,
            None => return none,
        }
    } else if starts_with_ignore_case(rest, b"inf") {
        let n = if starts_with_ignore_case(rest, b"infinity") {
            8
        } else {
            3
        };
        (F80::INFINITY, n, RoundFlags::default())
    } else if starts_with_ignore_case(rest, b"nan") {
        let mut n = 3;
        if rest.get(3) == Some(&b'(') {
            let mut j = 4;
            while j < rest.len() && (rest[j].is_ascii_alphanumeric() || rest[j] == b'_') {
                j += 1;
            }
            if rest.get(j) == Some(&b')') {
                n = j + 1;
            }
        }
        (
            F80 {
                neg: false,
                kind: Kind::Nan,
            },
            n,
            RoundFlags::default(),
        )
    } else {
        return none;
    };
    Strtold {
        value: F80 {
            neg,
            kind: value.kind,
        },
        len: i + len,
        range_error: flags.overflow || flags.underflow,
    }
}

/// 指数部 (記号の後ろ) を読む。数字が無ければ `None`。値は ±10 億に飽和させる。
fn parse_exponent(s: &[u8], start: usize) -> Option<(i64, usize)> {
    let mut i = start;
    let negative = match s.get(i) {
        Some(b'-') => {
            i += 1;
            true
        }
        Some(b'+') => {
            i += 1;
            false
        }
        _ => false,
    };
    let digits_start = i;
    let mut e: i64 = 0;
    while let Some(&c) = s.get(i).filter(|c| c.is_ascii_digit()) {
        e = (e * 10 + i64::from(c - b'0')).min(1_000_000_000);
        i += 1;
    }
    (i > digits_start).then_some((if negative { -e } else { e }, i))
}

fn parse_hex(s: &[u8]) -> Option<(F80, usize, RoundFlags)> {
    if !(s.len() > 2 && s[0] == b'0' && matches!(s[1], b'x' | b'X')) {
        return None;
    }
    let mut mant: u128 = 0;
    let mut exp2: i64 = 0;
    let mut sticky = false;
    let mut n_digits = 0;
    let mut i = 2;
    let mut in_fraction = false;
    loop {
        match s.get(i) {
            Some(&c) if c.is_ascii_hexdigit() => {
                let d = u128::from(char::from(c).to_digit(16).unwrap_or(0));
                if mant >> 124 == 0 {
                    mant = mant << 4 | d;
                    if in_fraction {
                        exp2 -= 4;
                    }
                } else {
                    sticky |= d != 0;
                    if !in_fraction {
                        exp2 += 4;
                    }
                }
                n_digits += 1;
            }
            Some(b'.') if !in_fraction => in_fraction = true,
            _ => break,
        }
        i += 1;
    }
    if n_digits == 0 {
        return None;
    }
    if matches!(s.get(i), Some(b'p' | b'P')) {
        if let Some((e, end)) = parse_exponent(s, i + 1) {
            exp2 += e;
            i = end;
        }
    }
    let (v, flags) = round_parts(false, mant, exp2, sticky);
    Some((v, i, flags))
}

/// 読んだ 10 進数の有効数字の先頭 [`dec2f80::MAX_DIGITS`] 桁。
#[derive(Default)]
struct Significand {
    /// 先頭から 19 桁 (`u64` に入る) ずつの値。
    parts: [u64; 2],
    /// 先頭の 0 を除いた桁数 (`parts` に入れた分)。
    len: usize,
    /// 入りきらずに捨てた桁数。
    dropped: usize,
    /// 捨てた桁に 0 でないものがあるか。
    more: bool,
}

/// `parts` の 1 つに入れる桁数。
const PART_DIGITS: usize = dec2f80::MAX_DIGITS / 2;

impl Significand {
    /// `s[i..]` の先頭の数字の並びを加え、その終わりを返す。
    #[inline]
    fn push_digits(&mut self, s: &[u8], mut i: usize) -> usize {
        while let Some(&c) = s.get(i).filter(|c| c.is_ascii_digit()) {
            let d = u64::from(c - b'0');
            if self.len < PART_DIGITS {
                self.parts[0] = self.parts[0] * 10 + d;
                self.len += usize::from(self.parts[0] != 0);
            } else if self.len < 2 * PART_DIGITS {
                self.parts[1] = self.parts[1] * 10 + d;
                self.len += 1;
            } else {
                self.dropped += 1;
                self.more |= d != 0;
            }
            i += 1;
        }
        i
    }

    fn value(&self) -> u128 {
        let [high, low] = self.parts;
        match self.len.checked_sub(PART_DIGITS) {
            None | Some(0) => u128::from(high),
            Some(n) => u128::from(high) * u128::from(10u64.pow(n as u32)) + u128::from(low),
        }
    }
}

fn parse_dec(s: &[u8]) -> Option<(F80, usize, RoundFlags)> {
    let mut sig = Significand::default();
    let int_end = sig.push_digits(s, 0);
    let (frac_start, frac_end) = if s.get(int_end) == Some(&b'.') {
        (int_end + 1, sig.push_digits(s, int_end + 1))
    } else {
        (int_end, int_end)
    };
    if int_end == 0 && frac_end == frac_start {
        return None;
    }
    let mut end = frac_end;
    let mut exp = 0;
    if matches!(s.get(end), Some(b'e' | b'E')) {
        if let Some((e, e_end)) = parse_exponent(s, end + 1) {
            exp = e;
            end = e_end;
        }
    }
    if sig.len == 0 {
        return Some((F80::ZERO, end, RoundFlags::default()));
    }
    let exp = exp - (frac_end - frac_start) as i64;
    if exp == 0 && sig.len <= PART_DIGITS {
        // 19 桁までの整数は正確に表せる
        return Some((F80::from_u64(sig.parts[0]), end, RoundFlags::default()));
    }
    let top_exp = exp + sig.dropped as i64;
    // 値は [10^(magnitude - 1), 10^magnitude)
    let magnitude = top_exp + sig.len as i64;
    let (v, flags) = if magnitude > 4934 {
        let flags = RoundFlags {
            overflow: true,
            underflow: false,
        };
        (F80::INFINITY, flags)
    } else if magnitude < -4952 {
        let flags = RoundFlags {
            overflow: false,
            underflow: true,
        };
        (F80::ZERO, flags)
    } else {
        dec2f80::decimal(sig.value(), sig.more, top_exp)
            .unwrap_or_else(|| exact_decimal(&s[..int_end], &s[frac_start..frac_end], exp))
    };
    Some((v, end, flags))
}

/// 正確に丸めるのに十分な有効桁数 (非正規化数の中間点の 10 進表記は 1 万 2 千桁程度)。
const MAX_DIGITS: usize = 13000;

/// 数字の列 `int`・`frac` をつないだ整数 (0 以外) × `10^exp` を、多倍長整数の割り算で丸める。
/// 値の範囲は [`dec2f80::decimal`] の条件と同じ。中間点に非常に近い値などでだけ使う。
#[cold]
fn exact_decimal(int: &[u8], frac: &[u8], mut exp: i64) -> (F80, RoundFlags) {
    let digits: Vec<u8> = int
        .iter()
        .chain(frac)
        .copied()
        .skip_while(|&d| d == b'0')
        .collect();
    let mut digits = &digits[..];
    while let Some((&b'0', rest)) = digits.split_last() {
        digits = rest;
        exp += 1;
    }
    let mut sticky = false;
    if digits.len() > MAX_DIGITS {
        exp += (digits.len() - MAX_DIGITS) as i64;
        digits = &digits[..MAX_DIGITS];
        sticky = true;
    }
    let mut n = BigUint::from_digits(digits);
    if exp >= 0 {
        n.mul_pow10(exp as u64);
        let (top, shift, below) = n.top_u128();
        return round_parts(false, top, shift, below || sticky);
    }
    // n / 10^-exp を、商が 126〜127 ビットになるよう 2 の冪で拡大して割る
    let mut den = BigUint::from_u128(1);
    den.mul_pow10(exp.unsigned_abs());
    let k = 126 + den.bit_len() as i64 - n.bit_len() as i64;
    if k >= 0 {
        n.shl(k as u64);
    } else {
        den.shl(k.unsigned_abs());
    }
    let (q, rem) = bignum::div_u128(n, &den);
    round_parts(false, q, -k, rem || sticky)
}

#[cfg(test)]
mod tests {
    use super::super::MIN_EXP;
    use super::*;

    fn fin(mant: u64, exp: i32) -> F80 {
        F80 {
            neg: false,
            kind: Kind::Finite { mant, exp },
        }
    }

    #[test]
    fn parse_simple() {
        assert_eq!(xstrtold(b"1"), Some(F80::ONE));
        assert_eq!(xstrtold(b"0.5"), Some(fin(1 << 63, -64)));
        // 0.1L = 0xc.ccccccccccccccdp-7
        assert_eq!(xstrtold(b"0.1"), Some(fin(0xcccc_cccc_cccc_cccd, -67)));
        assert_eq!(xstrtold(b"1e-1"), Some(fin(0xcccc_cccc_cccc_cccd, -67)));
        assert_eq!(xstrtold(b"0x1p-2"), Some(fin(1 << 63, -65)));
        assert_eq!(xstrtold(b" +1"), Some(F80::ONE));
        assert_eq!(xstrtold(b"inf"), Some(F80::INFINITY));
        assert_eq!(xstrtold(b"-0"), Some(-F80::ZERO));
        for bad in ["", "1 ", "x", "1e5000", "1e-4940", "0x"] {
            assert_eq!(xstrtold(bad.as_bytes()), None, "{bad}");
        }
        // 0 へのアンダーフローは許す
        assert_eq!(xstrtold(b"1e-5000"), Some(F80::ZERO));
        // 最小の非正規化数はちょうど表せる
        assert_eq!(xstrtold(b"0x1p-16445"), Some(fin(1, MIN_EXP)));
    }

    #[test]
    fn parse_prefix() {
        let r = strtold(b"  -1.5e3x");
        assert_eq!(r.len, 8);
        assert!(r.value.neg);
        assert_eq!(strtold(b"x").len, 0);
        assert_eq!(strtold(b"0x").len, 1);
        assert_eq!(strtold(b"1e").len, 1);
        assert_eq!(strtold(b"1e+").len, 1);
        assert_eq!(strtold(b"0x1p").len, 3);
        assert_eq!(strtold(b"infinit").len, 3);
        assert_eq!(strtold(b"infinity").len, 8);
        assert_eq!(strtold(b"nan(abc_1)x").len, 10);
        assert_eq!(strtold(b"nan(abc").len, 3);
        assert!(strtold(b"nan").value.is_nan());
        assert!(strtold(b"-nan").value.neg);
        assert_eq!(strtold(b"-inf").value.kind, Kind::Inf);
        assert!(strtold(b"1e-99999").value.is_zero());
        assert!(strtold(b"1e-99999").range_error);
        assert!(strtold(b"1e99999").range_error);
        assert!(!strtold(b"1e4000").range_error);
    }

    #[test]
    fn parse_stops_at_non_numeric() {
        // (文字列, 同じ値の文字列, 読むバイト数)
        for (s, value, len) in [
            ("00001", "1", 5),
            ("1.5.2", "1.5", 3),
            ("1.5abc", "1.5", 3),
            ("1ex", "1", 1),
            ("1e-", "1", 1),
            ("1E+2", "100", 4),
            (" \t7", "7", 3),
            ("\n1", "1", 2),
            ("\u{b}1", "1", 2),
            ("-.5x", "-0.5", 3),
            ("0.000", "0", 5),
            ("0e99", "0", 4),
            // NUL は数値に含まれないので、C の文字列と同じくその前で止まる
            ("1\x002", "1", 1),
            ("1.\x005", "1", 2),
            ("1e\x005", "1", 1),
            ("0x1\x002", "1", 3),
            ("inf\0inity", "inf", 3),
        ] {
            let r = strtold(s.as_bytes());
            assert_eq!(
                (Some(r.value), r.len),
                (xstrtold(value.as_bytes()), len),
                "{s:?}"
            );
        }
        assert_eq!(strtold(b"nan(1\0)").len, 3);
        for s in [
            "", " ", "-", ".", "-.", "e5", ".e5", "- 1", "+-1", "\x001", "in", "na",
        ] {
            assert_eq!(strtold(s.as_bytes()).len, 0, "{s:?}");
        }
    }

    #[test]
    fn parse_rounding() {
        // 64 ビットの仮数に収まらない 16 進数は最近接偶数に丸める
        assert_eq!(xstrtold(b"0x1.0000000000000001p0"), Some(fin(1 << 63, -63)));
        assert_eq!(
            xstrtold(b"0x1.0000000000000003p0"),
            Some(fin((1 << 63) + 2, -63))
        );
        assert_eq!(
            xstrtold(b"0x1.00000000000000010000000000001p0"),
            Some(fin((1 << 63) + 1, -63))
        );
        // 中間点より少しだけ大きい 10 進数は切り上げる
        assert_eq!(
            xstrtold(b"1.0000000000000000000542101086242752217003726400434970855712890625000001"),
            Some(fin((1 << 63) + 1, -63))
        );
        assert_eq!(
            xstrtold(b"1.0000000000000000000542101086242752217003726400434970855712890625"),
            Some(fin(1 << 63, -63))
        );
        // 最大値
        assert_eq!(
            xstrtold(b"1.18973149535723176502e+4932"),
            Some(fin(u64::MAX, super::super::MAX_EXP))
        );
    }

    /// 128 ビットの計算の結果が、多倍長の計算の結果と同じことを確かめる。128 ビットの計算だけで
    /// 決まったかを返す。
    fn fast_matches_exact(digits: &str, exp: i64) -> bool {
        let mut sig = Significand::default();
        sig.push_digits(digits.as_bytes(), 0);
        let top_exp = exp + sig.dropped as i64;
        let fast = dec2f80::decimal(sig.value(), sig.more, top_exp);
        let exact = exact_decimal(digits.as_bytes(), b"", exp);
        if let Some(fast) = fast {
            assert_eq!(fast, exact, "{digits}e{exp}");
        }
        let text = format!("{digits}e{exp}");
        let r = strtold(text.as_bytes());
        assert_eq!((r.value, r.len), (exact.0, text.len()), "{text}");
        assert_eq!(r.range_error, exact.1.overflow || exact.1.underflow);
        fast.is_some()
    }

    #[test]
    fn fast_path_random() {
        // xorshift の乱数で桁数と指数を変える
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 8) % n
        };
        for i in 0..3000 {
            let len = 1 + next(45) as usize;
            let mut digits: String = (0..len)
                .map(|_| char::from(b'0' + next(10) as u8))
                .collect();
            digits.insert(0, char::from(b'1' + next(9) as u8));
            let magnitude = match i % 8 {
                0 => next(9880) as i64 - 4950,
                1 => next(25) as i64 - 4951,
                2 => 4934 - next(3) as i64,
                3 | 4 => next(700) as i64 - 350,
                _ => next(80) as i64 - 40,
            };
            let fast = fast_matches_exact(&digits, magnitude - digits.len() as i64);
            // 38 桁を超える非正規化数は多倍長整数で計算する
            assert!(fast || digits.len() > 38, "{digits}");
        }
    }

    #[test]
    fn fast_path_midpoints() {
        for m in [
            1u64 << 63,
            (1 << 63) + 1,
            u64::MAX - 1,
            u64::MAX,
            0xcccc_cccc_cccc_cccd,
            0x9184_e72a_0000_0000,
        ] {
            // (2m + 1) × 2^e は隣り合う 2 つの値のちょうど中間
            let mid = 2 * u128::from(m) + 1;
            for e in -60i32..=60 {
                let (digits, exp) = if e >= 0 {
                    let mut n = BigUint::from_u128(mid);
                    n.shl(e as u64);
                    (n, 0)
                } else {
                    let mut n = BigUint::from_u128(mid);
                    for _ in 0..-e {
                        n.mul_add_small(5, 0);
                    }
                    (n, i64::from(e))
                };
                let mut text = Vec::new();
                digits.push_decimal(&mut text);
                let text = String::from_utf8(text).unwrap();
                // 少ない桁の中間点は、多倍長整数を使わずに決まる
                let fast = fast_matches_exact(&text, exp);
                assert!(fast || e < -27 || text.len() > 38, "{text}e{exp}");
                // すぐ上と、すぐ下 (最後の 1 を減らして 9 を続ける)
                for tail in ["1", "00000000000000000000000001"] {
                    fast_matches_exact(&format!("{text}{tail}"), exp - tail.len() as i64);
                }
                let mut below = digits.clone();
                below.sub_assign(&BigUint::from_u128(1));
                let mut text = Vec::new();
                below.push_decimal(&mut text);
                let text = String::from_utf8(text).unwrap();
                for tail in ["", "9", "99999999999999999999999999"] {
                    fast_matches_exact(&format!("{text}{tail}"), exp - tail.len() as i64);
                }
            }
        }
    }

    #[test]
    fn long_and_padded_digits() {
        let value = |s: &str| {
            let r = strtold(s.as_bytes());
            assert_eq!(r.len, s.len(), "{s}");
            assert!(!r.range_error, "{s}");
            r.value
        };
        let zeros = "0".repeat(100);
        for (long, short) in [
            (format!("{zeros}1.5{zeros}"), "1.5"),
            (format!("0.{zeros}25e100"), "0.25"),
            (format!("1{zeros}e-100"), "1"),
            (format!("1{zeros}.{zeros}e-100"), "1"),
            (format!("{zeros}.{zeros}e+99999"), "0"),
            (".5".into(), "0.5"),
            ("5.".into(), "5"),
            // 1e27 と 5^27 の境目
            ("1000000000000000000000000000".into(), "1e27"),
            ("10000000000000000000000000000".into(), "1e28"),
            ("0.0000000000000000000000000001".into(), "1e-28"),
        ] {
            assert_eq!(value(&long), value(short), "{long}");
        }
    }

    #[test]
    fn range_limits() {
        let check = |s: &str, value: F80, range_error: bool| {
            let r = strtold(s.as_bytes());
            assert_eq!((r.value, r.range_error), (value, range_error), "{s}");
        };
        // x86-64 の glibc の結果と同じ
        let max = fin(u64::MAX, super::super::MAX_EXP);
        check("1.189731495357231765021263853030970205e4932", max, false);
        check("1.189731495357231765053511589829488666e4932", max, false);
        check(
            "1.189731495357231765053511589829488668e4932",
            F80::INFINITY,
            true,
        );
        check(
            "1e4932",
            fin(0xd72c_b2a9_5c7e_f6cd, super::super::MAX_EXP),
            false,
        );
        check("1e4933", F80::INFINITY, true);
        let min_normal = fin(1 << 63, MIN_EXP);
        check("3.3621031431120935063e-4932", min_normal, false);
        check(
            "3.362103143112093506171547829024690738e-4932",
            min_normal,
            false,
        );
        check(
            "3.362103143112093506171547829024690737e-4932",
            min_normal,
            true,
        );
        check("3.6e-4951", fin(1, MIN_EXP), true);
        check("5.5e-4951", fin(2, MIN_EXP), true);
        check("1.9e-4951", fin(1, MIN_EXP), true);
        check("1.8e-4951", F80::ZERO, true);
        check("1e-4960", F80::ZERO, true);
    }
}
