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

/// 奇数 `n` (> 2^128、小さな素因数を持たない) が素数か。
///
/// Baillie-PSW 判定 (底 2 の Miller-Rabin と強い Lucas 判定) に、底 3〜37 の Miller-Rabin を
/// 加える。Baillie-PSW をすり抜ける合成数は知られていない (Miller-Rabin だけでは、多くの底を
/// すり抜ける合成数を意図的に作れる)。
fn is_prime(n: &Big) -> bool {
    let mut m = Mont::new(n);
    num128::BASES
        .iter()
        .all(|&a| strong_probable_prime(&mut m, n, u64::from(a)))
        && strong_lucas(&mut m, n)
}

impl Big {
    /// `self + v`。
    fn add_small(&self, v: u64) -> Big {
        let mut r = self.clone();
        let mut carry = v;
        for w in &mut r.0 {
            let (s, c) = w.overflowing_add(carry);
            *w = s;
            carry = u64::from(c);
            if carry == 0 {
                break;
            }
        }
        if carry != 0 {
            r.0.push(carry);
        }
        r
    }

    /// `self + other`。
    fn add(&self, other: &Big) -> Big {
        let len = self.0.len().max(other.0.len());
        let mut r = Vec::with_capacity(len + 1);
        let mut carry = false;
        for i in 0..len {
            let a = self.0.get(i).copied().unwrap_or(0);
            let b = other.0.get(i).copied().unwrap_or(0);
            let (s1, c1) = a.overflowing_add(b);
            let (s2, c2) = s1.overflowing_add(u64::from(carry));
            r.push(s2);
            carry = c1 || c2;
        }
        if carry {
            r.push(1);
        }
        Big(r)
    }

    /// 整数の平方根 (切り捨て。ニュートン法)。
    fn isqrt(&self) -> Big {
        if self.is_zero() {
            return Big::default();
        }
        // 平方根以上の 2 の累乗から始めると単調に減少する
        let mut x = Big(vec![1]);
        for _ in 0..self.bit_len().div_ceil(2) {
            x.shl1_with(false);
        }
        loop {
            let mut y = x.add(&self.div(&x));
            y.shr(1);
            if y >= x {
                return x;
            }
            x = y;
        }
    }
}

/// 小さな奇数 `a` と奇数 `n` のヤコビ記号 (a / n)。
fn jacobi_u64(mut a: u64, mut n: u64) -> i32 {
    a %= n;
    let mut result = 1;
    while a != 0 {
        let tz = a.trailing_zeros();
        a >>= tz;
        if tz % 2 == 1 && matches!(n % 8, 3 | 5) {
            result = -result;
        }
        if a % 4 == 3 && n % 4 == 3 {
            result = -result;
        }
        std::mem::swap(&mut a, &mut n);
        a %= n;
    }
    if n == 1 {
        result
    } else {
        0
    }
}

/// ヤコビ記号 (d / n) (`d` は奇数、`n` は `|d|` より大きな奇数)。
fn jacobi(d: i64, n: &Big) -> i32 {
    let a = d.unsigned_abs();
    let n_mod4 = n.0[0] % 4;
    // (-1 / n) = (-1)^((n-1)/2)
    let mut result = if d < 0 && n_mod4 == 3 { -1 } else { 1 };
    // 平方剰余の相互法則: (a / n) = (n / a) (a ≡ n ≡ 3 (mod 4) なら符号が変わる)
    if a % 4 == 3 && n_mod4 == 3 {
        result = -result;
    }
    if a == 1 {
        return result;
    }
    result * jacobi_u64(n.rem_small(a), a)
}

/// 符号付きの小さな整数のモンゴメリ表現。
fn signed(m: &mut Mont, v: i64) -> Vec<u64> {
    let x = m.convert(v.unsigned_abs());
    if v < 0 {
        m.sub(&vec![0; m.k()], &x)
    } else {
        x
    }
}

impl Mont {
    /// `x / 2 mod n`。
    fn half(&self, x: &[u64]) -> Vec<u64> {
        let mut r = x.to_vec();
        let mut top = 0u64;
        if r[0] & 1 == 1 {
            // (x + n) / 2 (桁あふれは最上位のビットになる)
            let mut carry = false;
            for (w, &nw) in r.iter_mut().zip(&self.n) {
                let (s1, c1) = w.overflowing_add(nw);
                let (s2, c2) = s1.overflowing_add(u64::from(carry));
                *w = s2;
                carry = c1 || c2;
            }
            top = u64::from(carry);
        }
        for i in 0..r.len() {
            let hi = r.get(i + 1).copied().unwrap_or(top);
            r[i] = (r[i] >> 1) | (hi << 63);
        }
        r
    }
}

/// 強い Lucas 判定 (Selfridge の方法で D, P = 1, Q を選ぶ)。
fn strong_lucas(m: &mut Mont, n: &Big) -> bool {
    // 平方数なら (D / n) = -1 となる D が無い
    let root = n.isqrt();
    if mul_big(&root, &root) == *n {
        return false;
    }
    // D = 5, -7, 9, -11, ... で (D / n) = -1 となるものを探す (n は 2^128 より大きいので
    // (D / n) = 0 なら合成数)
    let mut d: i64 = 5;
    loop {
        match jacobi(d, n) {
            -1 => break,
            0 => return false,
            _ => {}
        }
        d = if d > 0 { -(d + 2) } else { -d + 2 };
    }
    let q = (1 - d) / 4;
    let dm = signed(m, d);
    let qm = signed(m, q);
    let k = n.add_small(1);
    let s = k.trailing_zeros();
    let mut dd = k;
    dd.shr(s);
    let zero = vec![0; m.k()];
    // U_1 = 1, V_1 = P = 1, Q^1 = Q から dd の上位のビットから順に求める
    let mut u = m.one.clone();
    let mut v = m.one.clone();
    let mut qk = qm.clone();
    for i in (0..dd.bit_len() - 1).rev() {
        // 2 倍: U_2k = U_k V_k, V_2k = V_k^2 - 2 Q^k
        u = m.mul(&u, &v);
        let v2 = m.mul(&v, &v);
        let q2 = m.add(&qk, &qk);
        v = m.sub(&v2, &q2);
        qk = m.mul(&qk, &qk);
        if dd.bit(i) {
            // 1 増やす: U_k+1 = (U_k + V_k) / 2, V_k+1 = (D U_k + V_k) / 2
            let nu = m.half(&m.add(&u, &v));
            let du = m.mul(&dm, &u);
            let nv = m.half(&m.add(&du, &v));
            u = nu;
            v = nv;
            qk = m.mul(&qk, &qm);
        }
    }
    if u == zero || v == zero {
        return true;
    }
    for _ in 1..s {
        let v2 = m.mul(&v, &v);
        let q2 = m.add(&qk, &qk);
        v = m.sub(&v2, &q2);
        if v == zero {
            return true;
        }
        qk = m.mul(&qk, &qk);
    }
    false
}

/// `a * b` (平方数の判定に使う)。
fn mul_big(a: &Big, b: &Big) -> Big {
    let mut r = vec![0u64; a.0.len() + b.0.len()];
    for (i, &x) in a.0.iter().enumerate() {
        let mut carry = 0u64;
        for (j, &y) in b.0.iter().enumerate() {
            let t = u128::from(r[i + j]) + u128::from(x) * u128::from(y) + u128::from(carry);
            r[i + j] = t as u64;
            carry = (t >> 64) as u64;
        }
        r[i + b.0.len()] = carry;
    }
    let mut r = Big(r);
    r.trim();
    r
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

    /// Arnault (1995) の 397 桁の合成数。306 未満のすべての素数を底とする強擬素数。
    const ARNAULT_P1: &str = "29674495668685510550154174642905332730771991799853043350995075531276838753171770199594238596428121188033664754218345562493168782883";

    fn arnault() -> Big {
        let p1 = big(ARNAULT_P1);
        let mut pm = p1.clone();
        pm.sub_assign(&Big(vec![1]));
        let mut f2 = pm.clone();
        f2.mul_add_small(313, 1);
        let mut f3 = pm;
        f3.mul_add_small(353, 1);
        mul_big(&mul_big(&p1, &f2), &f3)
    }

    #[test]
    fn primality() {
        // 3 語以上の数で Miller-Rabin と強い Lucas 判定を通す
        let p = big("170141183460469231731687303715884105727"); // 2^127 - 1
        let q = big("618970019642690137449562111"); // 2^89 - 1
        let pq = mul_big(&p, &q);
        assert!(is_prime(&big(ARNAULT_P1)));
        assert!(!is_prime(&pq));
        assert!(!is_prime(&mul_big(&p, &p)));
        let a = arnault();
        assert_eq!(dec(&a).len(), 397);
        // Miller-Rabin のすべての底を通るが、強い Lucas 判定で合成数と分かる
        let mut m = Mont::new(&a);
        assert!(num128::BASES
            .iter()
            .all(|&b| strong_probable_prime(&mut m, &a, u64::from(b))));
        assert!(!strong_lucas(&mut m, &a));
        assert!(!is_prime(&a));
        // 2^521 - 1 (メルセンヌ素数)
        let mut m521 = Big(vec![1]);
        for _ in 0..521 {
            m521.shl1_with(false);
        }
        m521.sub_assign(&Big(vec![1]));
        assert!(is_prime(&m521));
        assert_eq!(
            big("12345678901234567890123456789").isqrt(),
            big("111111110611111")
        );
    }

    #[test]
    fn lucas_small() {
        // 1 語の法でも 128 ビット版と同じ結果になる (50 以上 20000 未満で通るのは素数と
        // 5 つの強い Lucas 擬素数だけ)
        for n in (51..20000u64).step_by(2) {
            let prime = (3..n).take_while(|d| d * d <= n).all(|d| n % d != 0);
            let pseudo = [5459, 5777, 10877, 16109, 18971].contains(&n);
            let b = Big(vec![n]);
            assert_eq!(strong_lucas(&mut Mont::new(&b), &b), prime || pseudo, "{n}");
        }
    }

    #[test]
    fn rho_two_large_factors() {
        // 約 2^36 と約 2^101 の素数の積 (3 語) を ρ 法で分解する
        let f = |s: &str| factor(big(s)).iter().map(dec).collect::<Vec<_>>().join(" ");
        let p = big("68719476767"); // 2^36 より大きな素数
        let q = big("2535301200456458802993406410833"); // 2^101 より大きな素数
        let n = mul_big(&p, &q);
        assert_eq!(n.0.len(), 3);
        assert_eq!(f(&dec(&n)), "68719476767 2535301200456458802993406410833");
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
