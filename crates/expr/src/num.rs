//! expr の整数 (GNU は GMP の `mpz_t` を使う任意精度の整数)。
//!
//! よく使う `i64` の範囲は [`Num::Small`] で計算し、あふれたら [`Num::Big`] (符号と、10^9 を
//! 基数とする語の並び) に切り替える。基数を 10 の累乗にして、10 進数との変換を線形の時間で
//! 行う。必要な演算は 10 進数との変換、加減乗算、0 方向に切り捨てる除算とその剰余
//! (`mpz_tdiv_q`・`mpz_tdiv_r`) だけ。乗除算は筆算 (2 乗の時間) で、GMP より遅い
//! (数万桁で差が出る)。

use std::cmp::Ordering;

/// 任意精度の符号付き整数。`i64` に収まる値は常に [`Num::Small`] で持つ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Num {
    Small(i64),
    Big(Big),
}

/// `i64` に収まらない整数 (符号と絶対値)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Big {
    neg: bool,
    /// 絶対値の 10^9 を基数とする語の並び (下位が先)。上位の 0 の語は持たない。
    mag: Vec<u32>,
}

/// 語の基数 (10^9)。
const BASE: u32 = 1_000_000_000;
const BASE64: u64 = BASE as u64;

impl Num {
    /// `-?[0-9]+` の形の文字列 (GNU の `looks_like_integer` を満たすもの) から作る。
    pub fn parse(s: &[u8]) -> Num {
        let (neg, digits) = match s.split_first() {
            Some((b'-', rest)) => (true, rest),
            _ => (false, s),
        };
        // 先頭の 0 を除いて 18 桁以下なら i64 に収まる
        let start = digits
            .iter()
            .position(|&d| d != b'0')
            .unwrap_or(digits.len());
        let digits = &digits[start..];
        if digits.len() <= 18 {
            let v = digits
                .iter()
                .fold(0i64, |acc, &d| acc * 10 + i64::from(d - b'0'));
            return Num::Small(if neg { -v } else { v });
        }
        // 下位から 9 桁ずつ
        let mag = digits.rchunks(9).map(parse_chunk).collect();
        Num::from_big(neg, mag)
    }

    /// 符号と絶対値から作る (`i64` に収まれば [`Num::Small`] にする)。
    fn from_big(neg: bool, mut mag: Vec<u32>) -> Num {
        trim(&mut mag);
        if mag.len() <= 3 {
            let v = mag
                .iter()
                .rev()
                .fold(0u128, |acc, &w| acc * u128::from(BASE) + u128::from(w));
            if neg {
                if v <= u128::from(i64::MIN.unsigned_abs()) {
                    return Num::Small(0i64.wrapping_sub_unsigned(v as u64));
                }
            } else if let Ok(v) = i64::try_from(v) {
                return Num::Small(v);
            }
        }
        Num::Big(Big { neg, mag })
    }

    /// 符号と絶対値に分ける。
    fn parts(&self) -> (bool, Vec<u32>) {
        match self {
            Num::Small(v) => {
                let mut a = v.unsigned_abs();
                let mut mag = Vec::with_capacity(3);
                while a != 0 {
                    mag.push((a % BASE64) as u32);
                    a /= BASE64;
                }
                (*v < 0, mag)
            }
            Num::Big(b) => (b.neg, b.mag.clone()),
        }
    }

    /// 0 か。
    pub fn is_zero(&self) -> bool {
        matches!(self, Num::Small(0))
    }

    /// 負か。
    pub fn is_negative(&self) -> bool {
        match self {
            Num::Small(v) => *v < 0,
            Num::Big(b) => b.neg,
        }
    }

    /// `u64` に収まれば返す (負の数は `None`)。
    pub fn to_u64(&self) -> Option<u64> {
        match self {
            Num::Small(v) => u64::try_from(*v).ok(),
            Num::Big(b) if !b.neg && b.mag.len() <= 3 => {
                let v = b
                    .mag
                    .iter()
                    .rev()
                    .fold(0u128, |acc, &w| acc * u128::from(BASE) + u128::from(w));
                u64::try_from(v).ok()
            }
            Num::Big(_) => None,
        }
    }

    pub fn add(&self, other: &Num) -> Num {
        if let (Num::Small(a), Num::Small(b)) = (self, other) {
            if let Some(v) = a.checked_add(*b) {
                return Num::Small(v);
            }
        }
        let (an, a) = self.parts();
        let (bn, b) = other.parts();
        add_signed(an, &a, bn, &b)
    }

    pub fn sub(&self, other: &Num) -> Num {
        if let (Num::Small(a), Num::Small(b)) = (self, other) {
            if let Some(v) = a.checked_sub(*b) {
                return Num::Small(v);
            }
        }
        let (an, a) = self.parts();
        let (bn, b) = other.parts();
        add_signed(an, &a, !bn, &b)
    }

    pub fn mul(&self, other: &Num) -> Num {
        if let (Num::Small(a), Num::Small(b)) = (self, other) {
            if let Some(v) = a.checked_mul(*b) {
                return Num::Small(v);
            }
        }
        let (an, a) = self.parts();
        let (bn, b) = other.parts();
        Num::from_big(an != bn, mul_mag(&a, &b))
    }

    /// 0 方向に切り捨てた商と剰余 (`mpz_tdiv_q`・`mpz_tdiv_r`)。`other` は 0 でないこと。
    pub fn div_rem(&self, other: &Num) -> (Num, Num) {
        if let (Num::Small(a), Num::Small(b)) = (self, other) {
            if let (Some(q), Some(r)) = (a.checked_div(*b), a.checked_rem(*b)) {
                return (Num::Small(q), Num::Small(r));
            }
        }
        let (an, a) = self.parts();
        let (bn, b) = other.parts();
        let (q, r) = div_rem_mag(&a, &b);
        // 剰余の符号は被除数と同じ
        (Num::from_big(an != bn, q), Num::from_big(an, r))
    }

    /// 10 進数の表記 (`mpz_get_str (NULL, 10, v)`) を `out` に追加する。
    pub fn push_decimal(&self, out: &mut Vec<u8>) {
        match self {
            Num::Small(v) => {
                if *v < 0 {
                    out.push(b'-');
                }
                out.extend_from_slice(v.unsigned_abs().to_string().as_bytes());
            }
            Num::Big(b) => {
                if b.neg {
                    out.push(b'-');
                }
                let mut iter = b.mag.iter().rev();
                if let Some(&top) = iter.next() {
                    out.extend_from_slice(top.to_string().as_bytes());
                }
                for &w in iter {
                    let mut buf = [b'0'; 9];
                    let mut w = w;
                    for d in buf.iter_mut().rev() {
                        *d = b'0' + (w % 10) as u8;
                        w /= 10;
                    }
                    out.extend_from_slice(&buf);
                }
            }
        }
    }
}

fn parse_chunk(d: &[u8]) -> u32 {
    d.iter()
        .fold(0u32, |acc, &c| acc * 10 + u32::from(c - b'0'))
}

fn trim(mag: &mut Vec<u32>) {
    while mag.last() == Some(&0) {
        mag.pop();
    }
}

/// `mag *= k` (`k < BASE`)。
fn mul_small(mag: &mut Vec<u32>, k: u32) {
    let mut carry = 0u64;
    for w in mag.iter_mut() {
        let v = u64::from(*w) * u64::from(k) + carry;
        *w = (v % BASE64) as u32;
        carry = v / BASE64;
    }
    if carry != 0 {
        mag.push(carry as u32);
    }
}

/// `mag /= k` として余りを返す (`0 < k < BASE`)。
fn div_small(mag: &mut Vec<u32>, k: u32) -> u32 {
    let mut rem = 0u64;
    for w in mag.iter_mut().rev() {
        let v = rem * BASE64 + u64::from(*w);
        *w = (v / u64::from(k)) as u32;
        rem = v % u64::from(k);
    }
    trim(mag);
    rem as u32
}

fn cmp_mag(a: &[u32], b: &[u32]) -> Ordering {
    a.len()
        .cmp(&b.len())
        .then_with(|| a.iter().rev().cmp(b.iter().rev()))
}

fn add_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    let (long, short) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let mut out = Vec::with_capacity(long.len() + 1);
    let mut carry = 0u32;
    for (i, &w) in long.iter().enumerate() {
        let mut v = w + short.get(i).copied().unwrap_or(0) + carry;
        carry = u32::from(v >= BASE);
        if carry != 0 {
            v -= BASE;
        }
        out.push(v);
    }
    if carry != 0 {
        out.push(carry);
    }
    out
}

/// `a - b` (`a >= b` であること)。
fn sub_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len());
    let mut borrow = 0i64;
    for (i, &w) in a.iter().enumerate() {
        let mut v = i64::from(w) - i64::from(b.get(i).copied().unwrap_or(0)) - borrow;
        borrow = 0;
        if v < 0 {
            v += i64::from(BASE);
            borrow = 1;
        }
        out.push(v as u32);
    }
    trim(&mut out);
    out
}

/// 符号付きの加算 (`(-1)^an * a + (-1)^bn * b`)。
fn add_signed(an: bool, a: &[u32], bn: bool, b: &[u32]) -> Num {
    if an == bn {
        return Num::from_big(an, add_mag(a, b));
    }
    match cmp_mag(a, b) {
        Ordering::Equal => Num::Small(0),
        Ordering::Greater => Num::from_big(an, sub_mag(a, b)),
        Ordering::Less => Num::from_big(bn, sub_mag(b, a)),
    }
}

fn mul_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    // 列ごとに積を u128 に足し込み、基数での割り算は列ごとに 1 回だけ行う
    // (積は 10^18 未満なので、u128 は 10^20 個以上足してもあふれない)
    let mut out = Vec::with_capacity(a.len() + b.len());
    let mut acc = 0u128;
    for k in 0..a.len() + b.len() - 1 {
        let lo = k.saturating_sub(b.len() - 1);
        let hi = k.min(a.len() - 1);
        for i in lo..=hi {
            acc += u128::from(u64::from(a[i]) * u64::from(b[k - i]));
        }
        out.push((acc % u128::from(BASE)) as u32);
        acc /= u128::from(BASE);
    }
    while acc != 0 {
        out.push((acc % u128::from(BASE)) as u32);
        acc /= u128::from(BASE);
    }
    trim(&mut out);
    out
}

/// 絶対値の商と剰余 (Knuth の Algorithm D を基数 10^9 で行う)。`b` は 0 でないこと。
fn div_rem_mag(a: &[u32], b: &[u32]) -> (Vec<u32>, Vec<u32>) {
    if cmp_mag(a, b) == Ordering::Less {
        return (Vec::new(), a.to_vec());
    }
    if b.len() == 1 {
        let mut q = a.to_vec();
        let r = div_small(&mut q, b[0]);
        let mut r = vec![r];
        trim(&mut r);
        return (q, r);
    }
    // 除数の最上位の語が BASE / 2 以上になるように両方に d を掛ける
    let d = BASE / (b[b.len() - 1] + 1);
    let mut v = b.to_vec();
    mul_small(&mut v, d);
    let mut u = a.to_vec();
    mul_small(&mut u, d);
    if u.len() == a.len() {
        u.push(0);
    }
    let n = v.len();
    let m = u.len() - n;
    let mut q = vec![0u32; m];
    let vtop = u64::from(v[n - 1]);
    let vnext = u64::from(v[n - 2]);
    for j in (0..m).rev() {
        let num = u64::from(u[j + n]) * BASE64 + u64::from(u[j + n - 1]);
        let mut qhat = num / vtop;
        let mut rhat = num % vtop;
        while qhat >= BASE64 || qhat * vnext > rhat * BASE64 + u64::from(u[j + n - 2]) {
            qhat -= 1;
            rhat += vtop;
            if rhat >= BASE64 {
                break;
            }
        }
        // u[j..=j+n] -= qhat * v
        let mut borrow = 0i64;
        let mut carry = 0u64;
        for i in 0..n {
            let p = qhat * u64::from(v[i]) + carry;
            carry = p / BASE64;
            let mut t = i64::from(u[i + j]) - borrow - (p % BASE64) as i64;
            borrow = 0;
            if t < 0 {
                t += i64::from(BASE);
                borrow = 1;
            }
            u[i + j] = t as u32;
        }
        let t = i64::from(u[j + n]) - borrow - carry as i64;
        if t < 0 {
            // 引きすぎたので 1 回足し戻す (最上位の語の桁上がりは負の分と打ち消し合う)
            qhat -= 1;
            let mut c = 0u32;
            for i in 0..n {
                let mut s = u[i + j] + v[i] + c;
                c = u32::from(s >= BASE);
                if c != 0 {
                    s -= BASE;
                }
                u[i + j] = s;
            }
            u[j + n] = (t + i64::from(c)) as u32;
        } else {
            u[j + n] = t as u32;
        }
        q[j] = qhat as u32;
    }
    trim(&mut q);
    u.truncate(n);
    trim(&mut u);
    div_small(&mut u, d);
    (q, u)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> Num {
        Num::parse(s.as_bytes())
    }

    fn s(v: &Num) -> String {
        let mut out = Vec::new();
        v.push_decimal(&mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn parse_and_print() {
        for (input, want) in [
            ("0", "0"),
            ("-0", "0"),
            ("007", "7"),
            ("-9223372036854775808", "-9223372036854775808"),
            ("9223372036854775808", "9223372036854775808"),
            (
                "-000123456789012345678901234567890",
                "-123456789012345678901234567890",
            ),
            (
                "1000000000000000000000000000",
                "1000000000000000000000000000",
            ),
        ] {
            assert_eq!(s(&n(input)), want, "{input}");
        }
        assert_eq!(n("-9223372036854775808"), Num::Small(i64::MIN));
        assert!(matches!(n("9223372036854775808"), Num::Big(_)));
    }

    #[test]
    fn arithmetic() {
        let a = n("9223372036854775807");
        assert_eq!(s(&a.add(&n("1"))), "9223372036854775808");
        assert_eq!(s(&a.add(&n("1")).sub(&n("1"))), "9223372036854775807");
        assert_eq!(
            s(&n("99999999999999999999999").mul(&n("99999999999999999999"))),
            "9999999999999999999899900000000000000000001"
        );
        assert_eq!(
            s(&n("-9223372036854775808").mul(&n("-1"))),
            "9223372036854775808"
        );
        let (q, r) = n("-9223372036854775808").div_rem(&n("-1"));
        assert_eq!((s(&q), s(&r)), ("9223372036854775808".into(), "0".into()));
        let (q, r) = n("-7").div_rem(&n("2"));
        assert_eq!((s(&q), s(&r)), ("-3".into(), "-1".into()));
        let (q, r) =
            n("123456789012345678901234567890123456789").div_rem(&n("-98765432109876543210"));
        assert_eq!(
            (s(&q), s(&r)),
            ("-1249999988609375000".into(), "15297067891529706789".into())
        );
        let (q, r) =
            n("340282366920938463463374607431768211456").div_rem(&n("18446744073709551616"));
        assert_eq!((s(&q), s(&r)), ("18446744073709551616".into(), "0".into()));
    }
}
