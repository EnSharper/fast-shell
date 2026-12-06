//! glibc の `strtold` (C ロケール、x86 の 80 ビット) 相当の解析。
//!
//! 10 進数は多倍長整数で割り算して正確に丸める (最近接偶数)。あふれと 0 以外への
//! アンダーフローは glibc と同じく `ERANGE` になる。

use super::{round_parts, Kind, RoundFlags, F80};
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
    let (value, len, flags) = if starts_with_ignore_case(rest, b"inf") {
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
    } else if let Some(r) = parse_hex(rest) {
        r
    } else if let Some(r) = parse_dec(rest) {
        r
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

/// 連続する数字の終わり。
fn skip(s: &[u8], mut i: usize, pred: fn(&u8) -> bool) -> usize {
    while s.get(i).is_some_and(pred) {
        i += 1;
    }
    i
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

fn parse_dec(s: &[u8]) -> Option<(F80, usize, RoundFlags)> {
    let int_end = skip(s, 0, u8::is_ascii_digit);
    let (frac_start, frac_end) = if s.get(int_end) == Some(&b'.') {
        (int_end + 1, skip(s, int_end + 1, u8::is_ascii_digit))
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
    let digits: Vec<u8> = s[..int_end]
        .iter()
        .chain(&s[frac_start..frac_end])
        .copied()
        .collect();
    let exp = exp - (frac_end - frac_start) as i64;
    let (v, flags) = decimal_to_f80(&digits, exp);
    Some((v, end, flags))
}

/// 正確に丸めるのに十分な有効桁数 (非正規化数の中間点の 10 進表記は 1 万 2 千桁程度)。
const MAX_DIGITS: usize = 13000;

/// `digits × 10^exp` を丸める。
fn decimal_to_f80(digits: &[u8], exp: i64) -> (F80, RoundFlags) {
    let start = digits
        .iter()
        .position(|&d| d != b'0')
        .unwrap_or(digits.len());
    let mut digits = &digits[start..];
    let mut exp = exp;
    while let Some((&b'0', rest)) = digits.split_last() {
        digits = rest;
        exp += 1;
    }
    if digits.is_empty() {
        return (F80::ZERO, RoundFlags::default());
    }
    let mut sticky = false;
    if digits.len() > MAX_DIGITS {
        exp += (digits.len() - MAX_DIGITS) as i64;
        digits = &digits[..MAX_DIGITS];
        sticky = true;
    }
    // 値は [10^(exp + n - 1), 10^(exp + n))
    let magnitude = exp + digits.len() as i64;
    if magnitude > 4934 {
        return (
            F80::INFINITY,
            RoundFlags {
                overflow: true,
                underflow: false,
            },
        );
    }
    if magnitude < -4952 {
        return (
            F80::ZERO,
            RoundFlags {
                overflow: false,
                underflow: true,
            },
        );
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
}
