//! 2^128 以上の数の素因数分解に使う多倍長の符号無し整数と、その素因数分解。
//!
//! GNU は GMP (`mpz_t`) で分解する。本実装は必要な演算 (10 進数との変換、小さな数による
//! 除算、比較、減算、シフト、2 進の最大公約数と除算、モンゴメリ乗算) だけを持つ。
//! 分解の手順は試し割り・Miller-Rabin・Pollard の ρ 法 (Brent の変形) で、128 ビット以下に
//! なった部分は [`crate::num128`] で分解する。

use std::cmp::Ordering;

use crate::num128;
use crate::primes::{COUNT, PRIMES};

/// 64 ビットの語の並び (下位が先)。上位の 0 の語は持たない (0 は空)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Big(Vec<u64>);

/// 1 語に収まる 10 の最大の累乗 (10^19)。
const POW10_19: u64 = 10_000_000_000_000_000_000;

impl Big {
    pub fn from_u128(v: u128) -> Self {
        let mut n = Big(vec![v as u64, (v >> 64) as u64]);
        n.trim();
        n
    }

    /// ASCII の 10 進数字の列から作る。
    pub fn from_digits(digits: &[u8]) -> Self {
        let mut n = Big(Vec::with_capacity(digits.len() / 19 + 1));
        // 先頭の端数を先に処理し、残りは 19 桁ずつ
        let head = digits.len() % 19;
        let (first, rest) = digits.split_at(head);
        if !first.is_empty() {
            n.mul_add_small(1, parse_digits(first));
        }
        for chunk in rest.chunks(19) {
            n.mul_add_small(POW10_19, parse_digits(chunk));
        }
        n
    }

    fn trim(&mut self) {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
    }

    pub fn is_zero(&self) -> bool {
        self.0.is_empty()
    }

    fn is_one(&self) -> bool {
        self.0 == [1]
    }

    /// 128 ビットに収まれば `Some`。
    pub fn to_u128(&self) -> Option<u128> {
        match self.0.as_slice() {
            [] => Some(0),
            [a] => Some(u128::from(*a)),
            [a, b] => Some(u128::from(*a) | (u128::from(*b) << 64)),
            _ => None,
        }
    }

    fn bit_len(&self) -> u64 {
        match self.0.last() {
            Some(&top) => self.0.len() as u64 * 64 - u64::from(top.leading_zeros()),
            None => 0,
        }
    }

    fn bit(&self, i: u64) -> bool {
        self.0
            .get((i / 64) as usize)
            .is_some_and(|w| w >> (i % 64) & 1 == 1)
    }

    /// 末尾の 0 のビットの数 (0 なら 0)。
    fn trailing_zeros(&self) -> u64 {
        for (i, &w) in self.0.iter().enumerate() {
            if w != 0 {
                return i as u64 * 64 + u64::from(w.trailing_zeros());
            }
        }
        0
    }

    fn mul_add_small(&mut self, k: u64, add: u64) {
        let mut carry = add;
        for w in &mut self.0 {
            let t = u128::from(*w) * u128::from(k) + u128::from(carry);
            *w = t as u64;
            carry = (t >> 64) as u64;
        }
        if carry != 0 {
            self.0.push(carry);
        }
    }

    fn shr(&mut self, bits: u64) {
        let words = (bits / 64) as usize;
        let bits = (bits % 64) as u32;
        if words >= self.0.len() {
            self.0.clear();
            return;
        }
        self.0.drain(..words);
        if bits > 0 {
            for i in 0..self.0.len() {
                let hi = self.0.get(i + 1).copied().unwrap_or(0);
                self.0[i] = (self.0[i] >> bits) | (hi << (64 - bits));
            }
        }
        self.trim();
    }

    /// 1 ビット左にシフトして `bit` を最下位に入れる。
    fn shl1_with(&mut self, bit: bool) {
        let mut carry = u64::from(bit);
        for w in &mut self.0 {
            let next = *w >> 63;
            *w = (*w << 1) | carry;
            carry = next;
        }
        if carry != 0 {
            self.0.push(carry);
        }
    }

    /// `self /= d` をして余りを返す (`d > 0`)。
    fn div_rem_small(&mut self, d: u64) -> u64 {
        let mut rem = 0u64;
        for w in self.0.iter_mut().rev() {
            let t = (u128::from(rem) << 64) | u128::from(*w);
            *w = (t / u128::from(d)) as u64;
            rem = (t % u128::from(d)) as u64;
        }
        self.trim();
        rem
    }

    fn rem_small(&self, d: u64) -> u64 {
        let mut rem = 0u64;
        for &w in self.0.iter().rev() {
            let t = (u128::from(rem) << 64) | u128::from(w);
            rem = (t % u128::from(d)) as u64;
        }
        rem
    }

    /// `self -= other` (`self >= other`)。
    fn sub_assign(&mut self, other: &Big) {
        let mut borrow = false;
        for (i, w) in self.0.iter_mut().enumerate() {
            let o = other.0.get(i).copied().unwrap_or(0);
            if o == 0 && !borrow && i >= other.0.len() {
                break;
            }
            let (d1, b1) = w.overflowing_sub(o);
            let (d2, b2) = d1.overflowing_sub(u64::from(borrow));
            *w = d2;
            borrow = b1 || b2;
        }
        debug_assert!(!borrow);
        self.trim();
    }

    /// `self / d` (割り切れることが分かっている場合に使う。余りは捨てる)。
    fn div(&self, d: &Big) -> Big {
        let mut q = Big(vec![0; self.0.len()]);
        let mut r = Big::default();
        for i in (0..self.bit_len()).rev() {
            r.shl1_with(self.bit(i));
            if r >= *d {
                r.sub_assign(d);
                q.0[(i / 64) as usize] |= 1 << (i % 64);
            }
        }
        q.trim();
        q
    }

    /// 10 進数で `out` に加える。
    pub fn push_decimal(&self, out: &mut Vec<u8>) {
        if self.is_zero() {
            out.push(b'0');
            return;
        }
        let mut n = self.clone();
        let mut chunks = Vec::new();
        while !n.is_zero() {
            chunks.push(n.div_rem_small(POW10_19));
        }
        let top = chunks.pop().unwrap_or(0);
        crate::fmt::push_u64(out, top);
        for &c in chunks.iter().rev() {
            crate::fmt::push_u64_padded19(out, c);
        }
    }
}

fn parse_digits(d: &[u8]) -> u64 {
    d.iter().fold(0, |v, &c| v * 10 + u64::from(c - b'0'))
}

impl PartialOrd for Big {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Big {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0
            .len()
            .cmp(&other.0.len())
            .then_with(|| self.0.iter().rev().cmp(other.0.iter().rev()))
    }
}

/// `a` と奇数 `b` の最大公約数 (2 進の互除法)。
fn gcd_odd(mut a: Big, mut b: Big) -> Big {
    debug_assert!(b.0.first().is_some_and(|w| w & 1 == 1));
    if a.is_zero() {
        return b;
    }
    let tz = a.trailing_zeros();
    a.shr(tz);
    loop {
        let tz = b.trailing_zeros();
        b.shr(tz);
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        b.sub_assign(&a);
        if b.is_zero() {
            return a;
        }
    }
}

/// 法 `n` (奇数、2 語以上) のモンゴメリ表現の演算 (R = 2^(64k))。値は `k` 語の固定長。
struct Mont {
    n: Vec<u64>,
    /// `-n^-1 mod 2^64`。
    ninv: u64,
    one: Vec<u64>,
    r2: Vec<u64>,
    /// 乗算の作業領域 (`k + 2` 語)。
    t: Vec<u64>,
}

impl Mont {
    fn new(n: &Big) -> Self {
        let k = n.0.len();
        let nv = n.0.clone();
        let ninv = crate::primes::inverse64(nv[0]).wrapping_neg();
        let mut m = Mont {
            n: nv,
            ninv,
            one: Vec::new(),
            r2: Vec::new(),
            t: vec![0; k + 2],
        };
        // 1 を 64k 回 2 倍すると R mod n、さらに 64k 回で R^2 mod n
        let mut r = vec![0; k];
        r[0] = 1;
        for _ in 0..64 * k {
            r = m.add(&r, &r);
        }
        m.one = r.clone();
        for _ in 0..64 * k {
            r = m.add(&r, &r);
        }
        m.r2 = r;
        m
    }

    fn k(&self) -> usize {
        self.n.len()
    }

    /// `a + b mod n`。
    fn add(&self, a: &[u64], b: &[u64]) -> Vec<u64> {
        let mut out = vec![0; self.k()];
        let mut carry = false;
        for i in 0..self.k() {
            let (s1, c1) = a[i].overflowing_add(b[i]);
            let (s2, c2) = s1.overflowing_add(u64::from(carry));
            out[i] = s2;
            carry = c1 || c2;
        }
        if carry || !lt(&out, &self.n) {
            sub_in_place(&mut out, &self.n);
        }
        out
    }

    /// `a - b mod n`。
    fn sub(&self, a: &[u64], b: &[u64]) -> Vec<u64> {
        let mut out = a.to_vec();
        if sub_in_place(&mut out, b) {
            add_in_place(&mut out, &self.n);
        }
        out
    }

    /// `a * b / R mod n` を `out` に書く (CIOS 法)。
    fn mul_into(&mut self, a: &[u64], b: &[u64], out: &mut [u64]) {
        let k = self.k();
        let t = &mut self.t;
        t.fill(0);
        for &bi in &b[..k] {
            let mut c = 0u64;
            for j in 0..k {
                let s = u128::from(t[j]) + u128::from(a[j]) * u128::from(bi) + u128::from(c);
                t[j] = s as u64;
                c = (s >> 64) as u64;
            }
            let s = u128::from(t[k]) + u128::from(c);
            t[k] = s as u64;
            t[k + 1] = (s >> 64) as u64;
            let m = t[0].wrapping_mul(self.ninv);
            let s = u128::from(t[0]) + u128::from(m) * u128::from(self.n[0]);
            let mut c = (s >> 64) as u64;
            for j in 1..k {
                let s = u128::from(t[j]) + u128::from(m) * u128::from(self.n[j]) + u128::from(c);
                t[j - 1] = s as u64;
                c = (s >> 64) as u64;
            }
            let s = u128::from(t[k]) + u128::from(c);
            t[k - 1] = s as u64;
            t[k] = t[k + 1] + (s >> 64) as u64;
        }
        out.copy_from_slice(&t[..k]);
        if t[k] != 0 || !lt(out, &self.n) {
            sub_in_place(out, &self.n);
        }
    }

    fn mul(&mut self, a: &[u64], b: &[u64]) -> Vec<u64> {
        let mut out = vec![0; self.k()];
        self.mul_into(a, b, &mut out);
        out
    }

    fn convert(&mut self, a: u64) -> Vec<u64> {
        let mut v = vec![0; self.k()];
        v[0] = a;
        let r2 = self.r2.clone();
        self.mul(&v, &r2)
    }
}

/// `a < b` (同じ長さ)。
fn lt(a: &[u64], b: &[u64]) -> bool {
    a.iter().rev().cmp(b.iter().rev()) == Ordering::Less
}

/// `a -= b` (同じ長さ)。借りが出たら真。
fn sub_in_place(a: &mut [u64], b: &[u64]) -> bool {
    let mut borrow = false;
    for (x, &y) in a.iter_mut().zip(b) {
        let (d1, b1) = x.overflowing_sub(y);
        let (d2, b2) = d1.overflowing_sub(u64::from(borrow));
        *x = d2;
        borrow = b1 || b2;
    }
    borrow
}

/// `a += b` (同じ長さ。桁あふれは捨てる)。
fn add_in_place(a: &mut [u64], b: &[u64]) {
    let mut carry = false;
    for (x, &y) in a.iter_mut().zip(b) {
        let (s1, c1) = x.overflowing_add(y);
        let (s2, c2) = s1.overflowing_add(u64::from(carry));
        *x = s2;
        carry = c1 || c2;
    }
}

fn to_big(v: &[u64]) -> Big {
    let mut b = Big(v.to_vec());
    b.trim();
    b
}

/// 奇数 `n` (> 1) が底 `a` の強擬素数か。
fn strong_probable_prime(m: &mut Mont, n: &Big, a: u64) -> bool {
    let mut nm1 = n.clone();
    nm1.sub_assign(&Big(vec![1]));
    let s = nm1.trailing_zeros();
    let mut d = nm1;
    d.shr(s);
    let minus_one = m.sub(&vec![0; m.k()], &m.one.clone());
    let base = m.convert(a);
    let one = m.one.clone();
    // 左から 2 進で累乗する
    let mut x = one.clone();
    for i in (0..d.bit_len()).rev() {
        x = m.mul(&x, &x);
        if d.bit(i) {
            x = m.mul(&x, &base);
        }
    }
    if x == one || x == minus_one {
        return true;
    }
    for _ in 1..s {
        x = m.mul(&x, &x);
        if x == minus_one {
            return true;
        }
        if x == one {
            return false;
        }
    }
    false
}

fn is_prime(n: &Big) -> bool {
    let mut m = Mont::new(n);
    num128::BASES
        .iter()
        .all(|&a| strong_probable_prime(&mut m, n, u64::from(a)))
}

/// 奇数の合成数 `n` の自明でない約数を求める。
fn rho(n: &Big) -> Big {
    let mut m = Mont::new(n);
    let mut c = m.one.clone();
    loop {
        if let Some(d) = rho_with(&mut m, n, &c) {
            return d;
        }
        let one = m.one.clone();
        c = m.add(&c, &one);
    }
}

fn rho_with(m: &mut Mont, n: &Big, c: &[u64]) -> Option<Big> {
    const BATCH: u64 = 128;
    let k = m.k();
    let mut tmp = vec![0; k];
    let mut f = |m: &mut Mont, x: &mut Vec<u64>| {
        m.mul_into(x, x, &mut tmp);
        *x = m.add(&tmp, c);
    };
    let mut y = m.add(&m.one, &m.one);
    let mut x = y.clone();
    let mut ys = y.clone();
    let mut q = m.one.clone();
    let mut g = Big(vec![1]);
    let mut r: u64 = 1;
    while g.is_one() {
        x.clone_from(&y);
        for _ in 0..r {
            f(m, &mut y);
        }
        let mut kk = 0;
        while kk < r && g.is_one() {
            ys.clone_from(&y);
            for _ in 0..BATCH.min(r - kk) {
                f(m, &mut y);
                let d = m.sub(&x, &y);
                q = m.mul(&q, &d);
            }
            g = gcd_odd(to_big(&q), n.clone());
            kk += BATCH;
        }
        r *= 2;
    }
    if g == *n {
        loop {
            f(m, &mut ys);
            g = gcd_odd(to_big(&m.sub(&x, &ys)), n.clone());
            if !g.is_one() {
                break;
            }
        }
    }
    (g != *n).then_some(g)
}

/// 小さな素因数を持たない `n` (> 1) を分解して `out` に加える。
fn factor_large(n: Big, out: &mut Vec<Big>) {
    if let Some(v) = n.to_u128() {
        let mut small = Vec::new();
        num128::factor_large(v, &mut small);
        out.extend(small.into_iter().map(Big::from_u128));
        return;
    }
    if is_prime(&n) {
        out.push(n);
        return;
    }
    let d = rho(&n);
    let rest = n.div(&d);
    factor_large(d, out);
    factor_large(rest, out);
}

/// `n` の素因数を小さい順に返す。
pub fn factor(mut n: Big) -> Vec<Big> {
    let mut out = Vec::new();
    if let Some(v) = n.to_u128() {
        let mut small = Vec::new();
        num128::factor(v, &mut small);
        return small.into_iter().map(Big::from_u128).collect();
    }
    let tz = n.trailing_zeros();
    n.shr(tz);
    for _ in 0..tz {
        out.push(Big::from_u128(2));
    }
    for &p in &PRIMES[1..COUNT] {
        let p = u64::from(p);
        while n.rem_small(p) == 0 {
            n.div_rem_small(p);
            out.push(Big::from_u128(u128::from(p)));
        }
        if let Some(v) = n.to_u128() {
            if v < u128::from(p) * u128::from(p) {
                if v > 1 {
                    out.push(Big::from_u128(v));
                }
                return out;
            }
        }
    }
    if !n.is_one() {
        let first = out.len();
        factor_large(n, &mut out);
        out[first..].sort_unstable();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn big(s: &str) -> Big {
        Big::from_digits(s.as_bytes())
    }

    fn dec(n: &Big) -> String {
        let mut v = Vec::new();
        n.push_decimal(&mut v);
        String::from_utf8(v).unwrap()
    }

    #[test]
    fn decimal() {
        for s in [
            "0",
            "1",
            "10000000000000000000",
            "340282366920938463463374607431768211456",
            "123456789012345678901234567890123456789012345678901",
        ] {
            assert_eq!(dec(&big(s)), s);
        }
    }

    #[test]
    fn factors() {
        let f = |s: &str| factor(big(s)).iter().map(dec).collect::<Vec<_>>().join(" ");
        assert_eq!(
            f("170141695075011470327519790753472744823883954655220267"),
            "1000003 1000000007 170141183460469231731687303715884105727"
        );
        assert_eq!(
            f("123456789012345678901234567890123456789012345678901"),
            "67 35671 2514203 20545870655930819766546995617806986531"
        );
        assert_eq!(
            f("680564733841876926926749214863536422912"),
            ["2"; 129].join(" ")
        );
        // 10^108
        assert_eq!(
            f("1000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000"),
            [["2"; 108].join(" "), ["5"; 108].join(" ")].join(" ")
        );
    }
}
