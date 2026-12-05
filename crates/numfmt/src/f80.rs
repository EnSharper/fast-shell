//! seq の f80.rs の複製に除算と整数との変換を加えたもの (共通化の候補)。
//!
//! x86 の 80 ビット拡張倍精度 (`long double`) をソフトウェアで再現する。
//!
//! GNU seq は値を `long double` で計算する (`first + i * step`)。Rust には該当する型が無く、
//! また x86-64 以外では `long double` の精度が異なる (aarch64 Linux は 128 ビット、Windows と
//! macOS は 64 ビット) ため、全プラットフォームで x86-64 Linux の GNU seq と同じ結果に
//! なるよう、仮数 64 ビット・指数 15 ビットの演算を最近接偶数丸めで行う。
//!
//! - 値は `mant × 2^exp` (正規化数は `mant` の最上位ビットが立っている)。
//!   非正規化数は `exp == MIN_EXP` で `mant < 2^63`。
//! - 無効な演算 (`inf - inf` 等) の結果は x87 と同じく符号の付いた NaN (`-nan` と表示される)。

use std::cmp::Ordering;

use fsh_common::ctype::is_space;

use crate::bignum::{self, BigUint};

/// 最小の指数 (最小の非正規化数は `1 × 2^-16445`、最小の正規化数は `2^63 × 2^-16445`)。
pub const MIN_EXP: i32 = -16445;
/// 最大の指数 (最大値は `(2^64 - 1) × 2^16320`)。
pub const MAX_EXP: i32 = 16320;

/// 値の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Zero,
    /// `mant × 2^exp` (`mant != 0`)。
    Finite {
        mant: u64,
        exp: i32,
    },
    Inf,
    Nan,
}

/// 80 ビットの `long double`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct F80 {
    pub neg: bool,
    pub kind: Kind,
}

/// 丸めの結果の例外 (glibc の `strtold` の `ERANGE` の判定に使う)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub overflow: bool,
    /// 指数の範囲を無制限として丸めた値が最小の正規化数より小さく、かつ不正確。
    pub underflow: bool,
}

impl F80 {
    pub const ZERO: F80 = F80 {
        neg: false,
        kind: Kind::Zero,
    };
    pub const ONE: F80 = F80 {
        neg: false,
        kind: Kind::Finite {
            mant: 1 << 63,
            exp: -63,
        },
    };
    pub const INFINITY: F80 = F80 {
        neg: false,
        kind: Kind::Inf,
    };
    /// x87 の既定の NaN (符号ビットが立っている)。
    pub const DEFAULT_NAN: F80 = F80 {
        neg: true,
        kind: Kind::Nan,
    };

    pub fn from_u64(v: u64) -> F80 {
        F80::from_magnitude(false, v)
    }

    /// `±v` (常に正確)。
    fn from_magnitude(neg: bool, v: u64) -> F80 {
        if v == 0 {
            return F80 {
                neg,
                kind: Kind::Zero,
            };
        }
        let lz = v.leading_zeros();
        F80 {
            neg,
            kind: Kind::Finite {
                mant: v << lz,
                exp: -(lz as i32),
            },
        }
    }

    pub fn is_nan(self) -> bool {
        self.kind == Kind::Nan
    }

    pub fn is_finite(self) -> bool {
        matches!(self.kind, Kind::Zero | Kind::Finite { .. })
    }

    pub fn is_zero(self) -> bool {
        self.kind == Kind::Zero
    }

    #[cfg(test)]
    pub fn neg(self) -> F80 {
        F80 {
            neg: !self.neg,
            kind: self.kind,
        }
    }

    /// 0 以上 2^64 未満の値の整数部 (C の `(uintmax_t) x`)。範囲外なら `None`。
    pub fn trunc_u64(self) -> Option<u64> {
        match self.kind {
            Kind::Zero => Some(0),
            Kind::Finite { mant, exp } if !self.neg && exp <= 0 => Some(if exp <= -64 {
                0
            } else {
                mant >> exp.unsigned_abs()
            }),
            _ => None,
        }
    }

    /// `self + other` (最近接偶数丸め)。
    pub fn add(self, other: F80) -> F80 {
        match (self.kind, other.kind) {
            (Kind::Nan, _) => self,
            (_, Kind::Nan) => other,
            (Kind::Inf, Kind::Inf) => {
                if self.neg == other.neg {
                    self
                } else {
                    F80::DEFAULT_NAN
                }
            }
            (Kind::Inf, _) => self,
            (_, Kind::Inf) => other,
            (Kind::Zero, Kind::Zero) => F80 {
                neg: self.neg && other.neg,
                kind: Kind::Zero,
            },
            (Kind::Zero, _) => other,
            (_, Kind::Zero) => self,
            (Kind::Finite { mant: ma, exp: ea }, Kind::Finite { mant: mb, exp: eb }) => {
                add_finite(self.neg, ma, ea, other.neg, mb, eb)
            }
        }
    }

    /// `self × other` (最近接偶数丸め)。
    pub fn mul(self, other: F80) -> F80 {
        let neg = self.neg != other.neg;
        match (self.kind, other.kind) {
            (Kind::Nan, _) => self,
            (_, Kind::Nan) => other,
            (Kind::Inf, Kind::Zero) | (Kind::Zero, Kind::Inf) => F80::DEFAULT_NAN,
            (Kind::Inf, _) | (_, Kind::Inf) => F80 {
                neg,
                kind: Kind::Inf,
            },
            (Kind::Zero, _) | (_, Kind::Zero) => F80 {
                neg,
                kind: Kind::Zero,
            },
            (Kind::Finite { mant: ma, exp: ea }, Kind::Finite { mant: mb, exp: eb }) => {
                let m = u128::from(ma) * u128::from(mb);
                round(neg, m, i64::from(ea) + i64::from(eb), false).0
            }
        }
    }

    /// 符号付き整数からの変換 (C の `(long double) i`。常に正確)。
    pub fn from_i64(v: i64) -> F80 {
        // C の整数 0 は +0
        F80::from_magnitude(v < 0, v.unsigned_abs())
    }

    /// 符号を反転する (C の `-x`)。
    pub fn negate(self) -> F80 {
        F80 {
            neg: !self.neg,
            kind: self.kind,
        }
    }

    /// 絶対値。
    pub fn abs(self) -> F80 {
        F80 {
            neg: false,
            kind: self.kind,
        }
    }

    /// `self - other` (最近接偶数丸め)。
    pub fn sub(self, other: F80) -> F80 {
        self.add(other.negate())
    }

    /// 0 へ向けて切り捨てた整数 (x86-64 の `(intmax_t) x`)。範囲外や NaN は
    /// x87 の「不定値」の `i64::MIN` になる。
    pub fn trunc_i64(self) -> i64 {
        match self.kind {
            Kind::Zero => 0,
            Kind::Finite { mant, exp } => {
                let mag: u128 = if exp <= -64 {
                    0
                } else if exp <= 0 {
                    u128::from(mant >> exp.unsigned_abs())
                } else if exp < 64 {
                    u128::from(mant) << exp
                } else {
                    return i64::MIN;
                };
                if self.neg {
                    if mag <= 1u128 << 63 {
                        (mag as i128).wrapping_neg() as i64
                    } else {
                        i64::MIN
                    }
                } else if mag <= i64::MAX as u128 {
                    mag as i64
                } else {
                    i64::MIN
                }
            }
            Kind::Inf | Kind::Nan => i64::MIN,
        }
    }

    /// `self / other` (最近接偶数丸め)。
    pub fn div(self, other: F80) -> F80 {
        let neg = self.neg != other.neg;
        match (self.kind, other.kind) {
            (Kind::Nan, _) => self,
            (_, Kind::Nan) => other,
            (Kind::Inf, Kind::Inf) | (Kind::Zero, Kind::Zero) => F80::DEFAULT_NAN,
            (Kind::Inf, _) | (_, Kind::Zero) => F80 {
                neg,
                kind: Kind::Inf,
            },
            (Kind::Zero, _) | (_, Kind::Inf) => F80 {
                neg,
                kind: Kind::Zero,
            },
            (Kind::Finite { mant: ma, exp: ea }, Kind::Finite { mant: mb, exp: eb }) => {
                // 2 のべき乗で割る場合は指数をずらすだけ (丸めは非正規化数の場合だけ起きる)
                if mb.is_power_of_two() {
                    let e = i64::from(ea) - i64::from(eb) - i64::from(mb.trailing_zeros());
                    return round(neg, u128::from(ma), e, false).0;
                }
                // 仮数を正規化してから 128 ビットの商を 2 段階で求める
                let la = ma.leading_zeros();
                let lb = mb.leading_zeros();
                let ma = ma << la;
                let mb = mb << lb;
                let num = u128::from(ma) << 64;
                let den = u128::from(mb);
                let q1 = num / den;
                let r1 = num - q1 * den;
                // 残りの 2 ビットと、割り切れないかどうか (r1 < den < 2^64 なので小さな割り算)
                let mut num2 = r1 << 2;
                let mut q2 = 0;
                while num2 >= den {
                    num2 -= den;
                    q2 += 1;
                }
                let sticky = num2 != 0;
                let m = (q1 << 2) | q2;
                let e = i64::from(ea) - i64::from(la) - (i64::from(eb) - i64::from(lb)) - 66;
                round(neg, m, e, sticky).0
            }
        }
    }

    /// 近似値 (高速化の判定にだけ使う)。
    pub fn to_f64_approx(self) -> f64 {
        let m = match self.kind {
            Kind::Zero => 0.0,
            Kind::Finite { mant, exp } => {
                // 最上位ビットが 2^(exp + 63) の正規化数は、ビット列を直接組み立てる
                let top = i64::from(exp) + 63;
                if mant >> 63 == 1 && (-1000..1000).contains(&top) {
                    f64::from_bits((((top + 1023) as u64) << 52) | ((mant << 1) >> 12))
                } else {
                    (mant as f64) * 2f64.powi(exp)
                }
            }
            Kind::Inf => f64::INFINITY,
            Kind::Nan => f64::NAN,
        };
        if self.neg {
            -m
        } else {
            m
        }
    }

    /// 大小関係 (NaN が含まれれば `None`)。
    pub fn partial_cmp(self, other: F80) -> Option<Ordering> {
        if self.is_nan() || other.is_nan() {
            return None;
        }
        // 絶対値の順序を表すキー
        fn key(kind: Kind) -> (u8, i32, u64) {
            match kind {
                Kind::Zero => (0, 0, 0),
                Kind::Finite { mant, exp } => (1, exp, mant),
                Kind::Inf => (2, 0, 0),
                Kind::Nan => unreachable!(),
            }
        }
        if self.is_zero() && other.is_zero() {
            return Some(Ordering::Equal);
        }
        let sa = if self.is_zero() { false } else { self.neg };
        let sb = if other.is_zero() { false } else { other.neg };
        Some(match (sa, sb) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => key(self.kind).cmp(&key(other.kind)),
            (true, true) => key(other.kind).cmp(&key(self.kind)),
        })
    }

    pub fn lt(self, other: F80) -> bool {
        self.partial_cmp(other) == Some(Ordering::Less)
    }

    pub fn eq(self, other: F80) -> bool {
        self.partial_cmp(other) == Some(Ordering::Equal)
    }
}

fn add_finite(na: bool, ma: u64, ea: i32, nb: bool, mb: u64, eb: i32) -> F80 {
    // 62 ビットの保護桁を付けて、指数の大きい方に揃える
    const GUARD: u32 = 62;
    let (mut big, mut small) = ((na, ma, ea), (nb, mb, eb));
    if (eb, mb) > (ea, ma) {
        std::mem::swap(&mut big, &mut small);
    }
    let a = u128::from(big.1) << GUARD;
    let d = (big.2 - small.2) as u32;
    let b_full = u128::from(small.1) << GUARD;
    let (b, sticky) = if d >= 128 {
        (0, b_full != 0)
    } else {
        (b_full >> d, b_full & ((1u128 << d) - 1) != 0)
    };
    let e = i64::from(big.2) - i64::from(GUARD);
    if big.0 == small.0 {
        return round(big.0, a + b, e, sticky).0;
    }
    // 指数が同じでも (ea, ma) の比較で a >= b にしてある
    if a == b && !sticky {
        return F80::ZERO;
    }
    // 切り捨てた分 (sticky) だけ b は大きいので、1 引いて sticky を残す
    let diff = a - b - u128::from(sticky);
    round(big.0, diff, e, sticky).0
}

/// `m × 2^e` (`sticky` なら `m` の最下位より下に 0 でないビットがある) を丸める。
pub fn round(neg: bool, m: u128, e: i64, sticky: bool) -> (F80, Flags) {
    let mut flags = Flags::default();
    if m == 0 {
        if sticky {
            flags.underflow = true;
        }
        return (
            F80 {
                neg,
                kind: Kind::Zero,
            },
            flags,
        );
    }
    let lz = m.leading_zeros();
    let m = m << lz;
    let e = e - i64::from(lz);
    // 仮数を 64 ビットにしたときの指数
    let mut te = e + 64;
    // 正規化数の範囲なら 1 回の丸めで済む (アンダーフローは起きない)
    if te >= i64::from(MIN_EXP) {
        let (mut rounded, _) = round_shift(m, 64, sticky);
        if rounded >> 64 != 0 {
            rounded >>= 1;
            te += 1;
        }
        if te > i64::from(MAX_EXP) {
            flags.overflow = true;
            return (
                F80 {
                    neg,
                    kind: Kind::Inf,
                },
                flags,
            );
        }
        return (
            F80 {
                neg,
                kind: Kind::Finite {
                    mant: rounded as u64,
                    exp: te as i32,
                },
            },
            flags,
        );
    }
    // 指数の範囲を無制限として丸めた結果 (アンダーフローの判定用。glibc は丸めの後で判定する)
    let (unbounded, _) = round_shift(m, 64, sticky);
    let unbounded_top = te + 63 + i64::from(unbounded >> 64 != 0);
    let mut drop = 64u64;
    if te < i64::from(MIN_EXP) {
        drop += (i64::from(MIN_EXP) - te) as u64;
        te = i64::from(MIN_EXP);
    }
    let (mut rounded, inexact) = round_shift(m, drop, sticky);
    if rounded >> 64 != 0 {
        rounded >>= 1;
        te += 1;
    }
    if inexact && unbounded_top < i64::from(MIN_EXP) + 63 {
        flags.underflow = true;
    }
    if rounded == 0 {
        return (
            F80 {
                neg,
                kind: Kind::Zero,
            },
            flags,
        );
    }
    if te > i64::from(MAX_EXP) {
        flags.overflow = true;
        return (
            F80 {
                neg,
                kind: Kind::Inf,
            },
            flags,
        );
    }
    (
        F80 {
            neg,
            kind: Kind::Finite {
                mant: rounded as u64,
                exp: te as i32,
            },
        },
        flags,
    )
}

/// `m` を `drop` ビット右にずらして最近接偶数に丸める。戻り値は (結果, 不正確か)。
fn round_shift(m: u128, drop: u64, sticky: bool) -> (u128, bool) {
    if drop == 0 {
        return (m, sticky);
    }
    if drop > 128 {
        return (0, m != 0 || sticky);
    }
    let (kept, rest) = if drop == 128 {
        (0, m)
    } else {
        (m >> drop, m & ((1u128 << drop) - 1))
    };
    let half = 1u128 << (drop - 1);
    let round_up = rest > half || (rest == half && (sticky || kept & 1 == 1));
    (kept + u128::from(round_up), rest != 0 || sticky)
}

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
        (F80::INFINITY, n, Flags::default())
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
            Flags::default(),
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

fn parse_hex(s: &[u8]) -> Option<(F80, usize, Flags)> {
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
    let (v, flags) = round(false, mant, exp2, sticky);
    Some((v, i, flags))
}

fn parse_dec(s: &[u8]) -> Option<(F80, usize, Flags)> {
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
fn decimal_to_f80(digits: &[u8], exp: i64) -> (F80, Flags) {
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
        return (F80::ZERO, Flags::default());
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
            Flags {
                overflow: true,
                underflow: false,
            },
        );
    }
    if magnitude < -4952 {
        return (
            F80::ZERO,
            Flags {
                overflow: false,
                underflow: true,
            },
        );
    }
    let mut n = BigUint::from_digits(digits);
    if exp >= 0 {
        n.mul_pow10(exp as u64);
        let (top, shift, below) = n.top_u128();
        return round(false, top, shift, below || sticky);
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
    round(false, q, -k, rem || sticky)
}

#[cfg(test)]
mod tests {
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
        assert_eq!(xstrtold(b"-0"), Some(F80::ZERO.neg()));
        for bad in ["", "1 ", "x", "1e5000", "1e-4940", "0x"] {
            assert_eq!(xstrtold(bad.as_bytes()), None, "{bad}");
        }
        // 0 へのアンダーフローは許す
        assert_eq!(xstrtold(b"1e-5000"), Some(F80::ZERO));
        // 最小の非正規化数はちょうど表せる
        assert_eq!(xstrtold(b"0x1p-16445"), Some(fin(1, MIN_EXP)));
    }

    #[test]
    fn arithmetic() {
        let tenth = xstrtold(b"0.1").unwrap();
        let three = F80::from_u64(3);
        let x = three.mul(tenth);
        // 3 * 0.1L = 0x9.99999999999999ap-5 (x87 の結果)
        assert_eq!(x, fin(0x9999_9999_9999_999a, -65));
        assert_eq!(F80::ONE.add(F80::ONE.neg()), F80::ZERO);
        assert!(F80::INFINITY.add(F80::INFINITY.neg()).is_nan());
        assert!(F80::ONE.lt(F80::from_u64(2)));
        assert!(F80::from_u64(2).neg().lt(F80::ONE.neg()));
        assert!(F80::ZERO.eq(F80::ZERO.neg()));
        // 2^64 + 1 は丸められる
        let big = F80::from_u64(u64::MAX).add(F80::from_u64(2));
        assert_eq!(big, fin(1 << 63, 1));
    }
}
