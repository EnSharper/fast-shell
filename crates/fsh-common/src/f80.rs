//! x86 の 80 ビット拡張倍精度 (`long double`) をソフトウェアで再現する。
//!
//! GNU の seq・printf・numfmt・sort (`-g`) は値を `long double` で読み・計算し・表示する。Rust には
//! 該当する型が無く、また x86-64 以外では `long double` の精度が異なる (aarch64 Linux は 128 ビット、
//! Windows と macOS は 64 ビット) ため、全プラットフォームで x86-64 Linux の GNU と同じ結果に
//! なるよう、仮数 64 ビット・指数 15 ビットの演算を最近接偶数丸めで行う。
//!
//! - 値は `mant × 2^exp` (正規化数は `mant` の最上位ビットが立っている)。
//!   非正規化数は `exp == MIN_EXP` で `mant < 2^63`。
//! - 無効な演算 (`inf - inf` 等) の結果は x87 と同じく符号の付いた NaN (`-nan` と表示される)。
//! - [`strtold`](fn@strtold) は glibc の `strtold` (C ロケール) 相当の解析、[`printf`] は glibc の
//!   `printf` の `%Lf` `%Le` `%Lg` `%La` 相当の書式化。

use std::cmp::Ordering;
use std::ops::{Add, Div, Mul, Neg, Sub};

mod dec2f80;
pub mod printf;
mod strtold;

pub use strtold::{strtold, xstrtold, Strtold};

/// 最小の指数 (最小の非正規化数は `1 × 2^-16445`、最小の正規化数は `2^63 × 2^-16445`)。
pub const MIN_EXP: i32 = -16445;
/// 最大の指数 (最大値は `(2^64 - 1) × 2^16320`)。
pub const MAX_EXP: i32 = 16320;

/// 値の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 0 (符号は [`F80::neg`])。
    Zero,
    /// 0 以外の有限の値 `mant × 2^exp`。不変条件は [`F80`] を参照。
    Finite {
        /// 仮数 (0 以外)。
        mant: u64,
        /// 指数 (`MIN_EXP..=MAX_EXP`)。
        exp: i32,
    },
    /// 無限大。
    Inf,
    /// NaN (ペイロードは持たない)。
    Nan,
}

/// 80 ビットの `long double`。
///
/// 導出した `PartialEq` はビット列としての比較 (`0` と `-0` は異なる)。数値としての比較は
/// [`F80::partial_cmp`]・[`F80::lt`]・[`F80::num_eq`] を使う。
///
/// 四則演算 (`+` `-` `*` `/`) と符号の反転 (`-x`) は x87 と同じく最近接偶数に丸める。
///
/// # 不変条件
///
/// [`Kind::Finite`] の値は次を満たすこと ([`round_parts`] と演算の結果は満たす)。
/// 満たさない値を直接作ると、比較 ([`F80::partial_cmp`] の (指数, 仮数) の辞書順) や
/// 書式化の結果が正しくなくなる。
///
/// - `mant != 0`。
/// - 正規化数は `mant` の最上位ビットが立っている (`mant >= 2^63`)。
/// - 非正規化数 (`mant < 2^63`) は `exp == MIN_EXP`。
/// - `MIN_EXP <= exp <= MAX_EXP`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct F80 {
    /// 符号 (真なら負。0・無限大・NaN にも付く)。
    pub neg: bool,
    /// 値の種類と絶対値。
    pub kind: Kind,
}

/// 丸めの結果の例外 (glibc の `strtold` の `ERANGE` の判定に使う)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoundFlags {
    /// 丸めた値が最大値を超えた (結果は無限大)。
    pub overflow: bool,
    /// 指数の範囲を無制限として丸めた値が最小の正規化数より小さく、かつ不正確。
    pub underflow: bool,
}

impl F80 {
    /// `+0`。
    pub const ZERO: F80 = F80 {
        neg: false,
        kind: Kind::Zero,
    };
    /// `1`。
    pub const ONE: F80 = F80 {
        neg: false,
        kind: Kind::Finite {
            mant: 1 << 63,
            exp: -63,
        },
    };
    /// `+inf`。
    pub const INFINITY: F80 = F80 {
        neg: false,
        kind: Kind::Inf,
    };
    /// x87 の既定の NaN (符号ビットが立っている)。
    pub const DEFAULT_NAN: F80 = F80 {
        neg: true,
        kind: Kind::Nan,
    };

    /// 符号無し整数からの変換 (C の `(long double) u`。常に正確)。
    #[inline]
    pub fn from_u64(v: u64) -> F80 {
        F80::from_magnitude(false, v)
    }

    /// 符号付き整数からの変換 (C の `(long double) i`。常に正確)。
    #[inline]
    pub fn from_i64(v: i64) -> F80 {
        // C の整数 0 は +0
        F80::from_magnitude(v < 0, v.unsigned_abs())
    }

    /// `±v` (常に正確)。
    #[inline]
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

    /// NaN か。
    #[inline]
    pub fn is_nan(self) -> bool {
        self.kind == Kind::Nan
    }

    /// 有限の値 (0 を含む) か。
    #[inline]
    pub fn is_finite(self) -> bool {
        matches!(self.kind, Kind::Zero | Kind::Finite { .. })
    }

    /// `0` または `-0` か。
    #[inline]
    pub fn is_zero(self) -> bool {
        self.kind == Kind::Zero
    }

    /// 絶対値。
    #[inline]
    pub fn abs(self) -> F80 {
        F80 {
            neg: false,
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

    /// 近似値 (高速化の判定にだけ使う)。
    #[inline]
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

    /// 数値としての大小関係 (NaN が含まれれば `None`。`0` と `-0` は等しい)。
    // クレートをまたぐと展開されず、numfmt・sort -g の比較が関数呼び出しになって遅くなる
    // (callgrind の命令数・hyperfine で確認)
    #[inline(always)]
    pub fn partial_cmp(self, other: F80) -> Option<Ordering> {
        if self.is_nan() || other.is_nan() {
            return None;
        }
        // 絶対値の順序を表すキー (非正規化数は `MIN_EXP` で仮数が小さいので、この順序で並ぶ)。
        // 内側の関数は呼び出し元の `inline` を引き継がないため、同じ理由で展開を指定する
        #[inline(always)]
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

    /// C の `self < other`。
    #[inline]
    pub fn lt(self, other: F80) -> bool {
        self.partial_cmp(other) == Some(Ordering::Less)
    }

    /// C の `self == other` (数値として等しいか。導出した `==` はビット列の比較)。
    #[inline]
    pub fn num_eq(self, other: F80) -> bool {
        self.partial_cmp(other) == Some(Ordering::Equal)
    }
}

impl Neg for F80 {
    type Output = F80;

    /// 符号を反転する (C の `-x`)。
    #[inline]
    fn neg(self) -> F80 {
        F80 {
            neg: !self.neg,
            kind: self.kind,
        }
    }
}

impl Add for F80 {
    type Output = F80;

    /// `self + other` (最近接偶数丸め)。
    #[inline]
    fn add(self, other: F80) -> F80 {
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
}

impl Sub for F80 {
    type Output = F80;

    /// `self - other` (最近接偶数丸め)。
    #[inline]
    fn sub(self, other: F80) -> F80 {
        self + -other
    }
}

impl Mul for F80 {
    type Output = F80;

    /// `self × other` (最近接偶数丸め)。
    #[inline]
    fn mul(self, other: F80) -> F80 {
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
                round_parts(neg, m, i64::from(ea) + i64::from(eb), false).0
            }
        }
    }
}

impl Div for F80 {
    type Output = F80;

    /// `self / other` (最近接偶数丸め)。
    fn div(self, other: F80) -> F80 {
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
                    return round_parts(neg, u128::from(ma), e, false).0;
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
                round_parts(neg, m, e, sticky).0
            }
        }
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
        return round_parts(big.0, a + b, e, sticky).0;
    }
    // 指数が同じでも (ea, ma) の比較で a >= b にしてある
    if a == b && !sticky {
        return F80::ZERO;
    }
    // 切り捨てた分 (sticky) だけ b は大きいので、1 引いて sticky を残す
    let diff = a - b - u128::from(sticky);
    round_parts(big.0, diff, e, sticky).0
}

/// `±m × 2^e` (`sticky` なら `m` の最下位より下に 0 でないビットがある) を最近接偶数に丸めて
/// `F80` にし、あふれ・アンダーフローの例外を返す (`neg` は符号)。
pub fn round_parts(neg: bool, m: u128, e: i64, sticky: bool) -> (F80, RoundFlags) {
    let mut flags = RoundFlags::default();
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
    // 非正規化数の範囲。指数の範囲を無制限として丸めた結果も求める
    // (アンダーフローの判定用。glibc は丸めの後で判定する)
    let (unbounded, _) = round_shift(m, 64, sticky);
    let unbounded_top = te + 63 + i64::from(unbounded >> 64 != 0);
    let drop = 64 + (i64::from(MIN_EXP) - te) as u64;
    te = i64::from(MIN_EXP);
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
#[inline]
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
    fn arithmetic() {
        let tenth = xstrtold(b"0.1").unwrap();
        let three = F80::from_u64(3);
        let x = three * tenth;
        // 3 * 0.1L = 0x9.99999999999999ap-5 (x87 の結果)
        assert_eq!(x, fin(0x9999_9999_9999_999a, -65));
        assert_eq!(F80::ONE + -F80::ONE, F80::ZERO);
        assert_eq!(F80::ONE - F80::ONE, F80::ZERO);
        assert!((F80::INFINITY - F80::INFINITY).is_nan());
        assert!((F80::INFINITY * F80::ZERO).is_nan());
        assert_eq!(-F80::ZERO + -F80::ZERO, -F80::ZERO);
        assert_eq!(F80::ZERO + -F80::ZERO, F80::ZERO);
        assert!(F80::ONE.lt(F80::from_u64(2)));
        assert!((-F80::from_u64(2)).lt(-F80::ONE));
        assert!(F80::ZERO.num_eq(-F80::ZERO));
        assert_ne!(F80::ZERO, -F80::ZERO);
        assert!(!F80::DEFAULT_NAN.num_eq(F80::DEFAULT_NAN));
        assert!(!F80::DEFAULT_NAN.lt(F80::ONE) && !F80::ONE.lt(F80::DEFAULT_NAN));
        // 2^64 + 1 は丸められる
        let big = F80::from_u64(u64::MAX) + F80::from_u64(2);
        assert_eq!(big, fin(1 << 63, 1));
        assert_eq!(F80::from_u64(5) - F80::from_u64(7), F80::from_i64(-2));
    }

    #[test]
    fn ordering() {
        // 昇順に並べた値 (同じ組の中は等しい)
        let groups: Vec<Vec<F80>> = vec![
            vec![-F80::INFINITY],
            vec![-fin(u64::MAX, MAX_EXP)],
            vec![-F80::from_u64(2)],
            vec![-F80::ONE],
            vec![-fin(1 << 63, MIN_EXP)],
            vec![-fin(1, MIN_EXP)],
            vec![F80::ZERO, -F80::ZERO],
            vec![fin(1, MIN_EXP)],
            vec![fin((1 << 63) - 1, MIN_EXP)],
            vec![fin(1 << 63, MIN_EXP)],
            vec![fin(1 << 63, MIN_EXP + 1)],
            vec![xstrtold(b"0.1").unwrap()],
            vec![F80::ONE],
            vec![fin((1 << 63) + 1, -63)],
            vec![F80::from_u64(2)],
            vec![fin(u64::MAX, MAX_EXP)],
            vec![F80::INFINITY],
        ];
        for (i, gi) in groups.iter().enumerate() {
            for (j, gj) in groups.iter().enumerate() {
                for &a in gi {
                    for &b in gj {
                        assert_eq!(a.partial_cmp(b), Some(i.cmp(&j)), "{a:?} {b:?}");
                        assert_eq!(a.lt(b), i < j, "{a:?} {b:?}");
                        assert_eq!(a.num_eq(b), i == j, "{a:?} {b:?}");
                    }
                }
                let nan = F80::DEFAULT_NAN;
                assert_eq!(gi[0].partial_cmp(nan), None);
                assert!(!nan.lt(gi[0]) && !gi[0].lt(nan) && !nan.num_eq(gi[0]));
            }
        }
    }

    #[test]
    fn integer_conversions() {
        assert_eq!(F80::from_u64(0), F80::ZERO);
        assert_eq!(F80::from_i64(0), F80::ZERO);
        assert_eq!(F80::from_u64(1), F80::ONE);
        assert_eq!(F80::from_i64(i64::MIN), -fin(1 << 63, 0));
        for v in [0, 1, 7, 1 << 40, u64::MAX] {
            assert_eq!(
                F80::from_u64(v),
                round_parts(false, u128::from(v), 0, false).0
            );
            assert_eq!(F80::from_u64(v).trunc_u64(), Some(v));
        }
        assert_eq!(F80::from_i64(-5).trunc_u64(), None);
        assert_eq!(xstrtold(b"2.9").unwrap().trunc_u64(), Some(2));
        assert_eq!(xstrtold(b"-2.9").unwrap().trunc_i64(), -2);
        assert_eq!(F80::from_i64(i64::MIN).trunc_i64(), i64::MIN);
        assert_eq!(F80::from_i64(i64::MAX).trunc_i64(), i64::MAX);
        // 範囲外・無限大・NaN は x87 の不定値
        assert_eq!(F80::from_u64(1 << 63).trunc_i64(), i64::MIN);
        assert_eq!(F80::INFINITY.trunc_i64(), i64::MIN);
        assert_eq!(F80::DEFAULT_NAN.trunc_i64(), i64::MIN);
        assert_eq!(xstrtold(b"1e30").unwrap().trunc_i64(), i64::MIN);
    }

    #[test]
    fn division() {
        let v = F80::from_u64(1) / F80::from_u64(3);
        // 1 / 3L = 0xa.aaaaaaaaaaaaaabp-5
        assert_eq!(v, fin(0xaaaa_aaaa_aaaa_aaab, -65));
        assert_eq!(
            F80::from_u64(25) / F80::from_u64(10),
            xstrtold(b"2.5").unwrap()
        );
        assert_eq!(
            F80::from_u64(3) / F80::from_u64(4),
            xstrtold(b"0.75").unwrap()
        );
        assert!((F80::ZERO / F80::ZERO).is_nan());
        assert_eq!(F80::ONE / -F80::ZERO, -F80::INFINITY);
        assert_eq!(F80::ONE / F80::INFINITY, F80::ZERO);
        // 非正規化数になる商は丸められる
        let tiny = xstrtold(b"0x1p-16440").unwrap();
        // 2^-16440 / 3 = 10.67 × 2^-16445
        assert_eq!(tiny / F80::from_u64(3), fin(11, MIN_EXP));
    }

    #[test]
    fn rounding() {
        // 正規化数・非正規化数の境目
        let (v, f) = round_parts(false, 1, i64::from(MIN_EXP), false);
        assert_eq!((v, f), (fin(1, MIN_EXP), RoundFlags::default()));
        let (v, f) = round_parts(false, 1, i64::from(MIN_EXP) - 1, false);
        assert_eq!(v, F80::ZERO);
        assert!(f.underflow);
        let (v, f) = round_parts(false, 3, i64::from(MIN_EXP) - 1, false);
        assert_eq!(v, fin(2, MIN_EXP));
        assert!(f.underflow);
        // 最大値を超えるとあふれる
        let (v, f) = round_parts(true, u128::MAX, i64::from(MAX_EXP) - 64, false);
        assert_eq!(v, -F80::INFINITY);
        assert!(f.overflow);
        let (v, f) = round_parts(false, u128::from(u64::MAX), i64::from(MAX_EXP), false);
        assert_eq!((v, f), (fin(u64::MAX, MAX_EXP), RoundFlags::default()));
    }

    #[test]
    fn approx() {
        assert_eq!(F80::from_u64(3).to_f64_approx(), 3.0);
        assert_eq!(xstrtold(b"-0.5").unwrap().to_f64_approx(), -0.5);
        assert_eq!(xstrtold(b"1e-4000").unwrap().to_f64_approx(), 0.0);
        assert!(F80::DEFAULT_NAN.to_f64_approx().is_nan());
    }
}
