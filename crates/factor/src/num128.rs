//! 128 ビットの数の素因数分解 (試し割り・Miller-Rabin・Pollard の ρ 法)。
//!
//! 2^64 未満になった部分は [`crate::num64`] で分解する。

use crate::num64;
use crate::primes::{inverse128, COUNT, INV64, LIM64, PRIMES};

/// `a * b` の (下位, 上位) 128 ビット。
#[inline(always)]
fn mul_wide(a: u128, b: u128) -> (u128, u128) {
    let (a0, a1) = (a as u64 as u128, a >> 64);
    let (b0, b1) = (b as u64 as u128, b >> 64);
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let p11 = a1 * b1;
    // 中間の和 (最大 3 * (2^64 - 1) 程度で桁あふれしない)
    let mid = (p00 >> 64) + (p01 as u64 as u128) + (p10 as u64 as u128);
    let lo = (p00 as u64 as u128) | (mid << 64);
    let hi = p11 + (p01 >> 64) + (p10 >> 64) + (mid >> 64);
    (lo, hi)
}

/// 法 `n` (奇数) のモンゴメリ表現の演算 (R = 2^128)。
struct Mont128 {
    n: u128,
    ninv: u128,
    one: u128,
    r2: u128,
}

impl Mont128 {
    fn new(n: u128) -> Self {
        debug_assert!(n & 1 == 1 && n > 1);
        let one = ((u128::MAX % n) + 1) % n;
        // R^2 mod n = one を 128 回 2 倍する
        let mut r2 = one;
        for _ in 0..128 {
            r2 = add_mod(r2, r2, n);
        }
        Mont128 {
            n,
            ninv: inverse128(n),
            one,
            r2,
        }
    }

    #[inline(always)]
    fn mul(&self, a: u128, b: u128) -> u128 {
        let (lo, hi) = mul_wide(a, b);
        let m = lo.wrapping_mul(self.ninv);
        let mn_hi = mul_wide(m, self.n).1;
        let (r, borrow) = hi.overflowing_sub(mn_hi);
        if borrow {
            r.wrapping_add(self.n)
        } else {
            r
        }
    }

    #[inline(always)]
    fn add(&self, a: u128, b: u128) -> u128 {
        add_mod(a, b, self.n)
    }

    fn convert(&self, a: u128) -> u128 {
        self.mul(a % self.n, self.r2)
    }

    fn pow(&self, base: u128, mut e: u128) -> u128 {
        let mut result = self.one;
        let mut b = base;
        while e > 0 {
            if e & 1 == 1 {
                result = self.mul(result, b);
            }
            b = self.mul(b, b);
            e >>= 1;
        }
        result
    }
}

#[inline(always)]
fn add_mod(a: u128, b: u128, n: u128) -> u128 {
    let (s, carry) = a.overflowing_add(b);
    if carry || s >= n {
        s.wrapping_sub(n)
    } else {
        s
    }
}

fn strong_probable_prime(m: &Mont128, a: u128) -> bool {
    let n = m.n;
    let a = m.convert(a);
    if a == 0 {
        return true;
    }
    let s = (n - 1).trailing_zeros();
    let d = (n - 1) >> s;
    let minus_one = n - m.one;
    let mut x = m.pow(a, d);
    if x == m.one || x == minus_one {
        return true;
    }
    for _ in 1..s {
        x = m.mul(x, x);
        if x == minus_one {
            return true;
        }
        if x == m.one {
            return false;
        }
    }
    false
}

/// 2^64 以上の数の素数判定に使う Miller-Rabin の底 (最初の 12 個の素数)。強い Lucas 判定と
/// 併せて使う。
pub const BASES: [u32; 12] = [2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37];

/// 奇数 `n` (>= 2^64、小さな素因数を持たない) が素数か。
///
/// Baillie-PSW 判定 (底 2 の Miller-Rabin と強い Lucas 判定) に、最初の 12 個の素数を底とする
/// Miller-Rabin を加える (3.18 * 10^23 (約 2^78) 未満は底だけで決定的)。Baillie-PSW をすり抜ける
/// 合成数は知られていない。
fn is_prime_odd(n: u128) -> bool {
    let m = Mont128::new(n);
    BASES
        .iter()
        .all(|&a| strong_probable_prime(&m, u128::from(a)))
        && strong_lucas(&m)
}

/// `n` が平方数か。
fn is_square(n: u128) -> bool {
    let mut r = (n as f64).sqrt() as u128;
    while r.checked_mul(r).is_none_or(|sq| sq > n) {
        r -= 1;
    }
    while (r + 1).checked_mul(r + 1).is_some_and(|sq| sq <= n) {
        r += 1;
    }
    r * r == n
}

/// ヤコビ記号 (a / n) (`n` は奇数)。
fn jacobi(mut a: u128, mut n: u128) -> i32 {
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

/// 符号付きの小さな整数のモンゴメリ表現。
fn signed(m: &Mont128, v: i64) -> u128 {
    let x = m.convert(u128::from(v.unsigned_abs()));
    if v < 0 && x != 0 {
        m.n - x
    } else {
        x
    }
}

impl Mont128 {
    fn sub(&self, a: u128, b: u128) -> u128 {
        if a >= b {
            a - b
        } else {
            a.wrapping_sub(b).wrapping_add(self.n)
        }
    }

    /// `x / 2 mod n`。
    fn half(&self, x: u128) -> u128 {
        if x & 1 == 0 {
            x >> 1
        } else {
            // (x + n) / 2 (x と n はどちらも奇数)
            (x >> 1) + (self.n >> 1) + 1
        }
    }
}

/// 強い Lucas 判定 (Selfridge の方法で D, P = 1, Q を選ぶ)。
fn strong_lucas(m: &Mont128) -> bool {
    let n = m.n;
    if is_square(n) {
        return false;
    }
    // D = 5, -7, 9, -11, ... で (D / n) = -1 となるものを探す
    let mut d: i64 = 5;
    loop {
        let a = if d < 0 {
            n - (u128::from(d.unsigned_abs()) % n)
        } else {
            u128::from(d.unsigned_abs())
        };
        match jacobi(a, n) {
            -1 => break,
            0 if u128::from(d.unsigned_abs()) != n => return false,
            _ => {}
        }
        d = if d > 0 { -(d + 2) } else { -d + 2 };
    }
    let q = (1 - d) / 4;
    let dm = signed(m, d);
    let qm = signed(m, q);
    let k = n + 1;
    let s = k.trailing_zeros();
    let dd = k >> s;
    // U_1 = 1, V_1 = P = 1, Q^1 = Q から dd の上位のビットから順に求める
    let mut u = m.one;
    let mut v = m.one;
    let mut qk = qm;
    for i in (0..127 - dd.leading_zeros()).rev() {
        // 2 倍: U_2k = U_k V_k, V_2k = V_k^2 - 2 Q^k
        u = m.mul(u, v);
        v = m.sub(m.mul(v, v), m.add(qk, qk));
        qk = m.mul(qk, qk);
        if dd >> i & 1 == 1 {
            // 1 増やす: U_k+1 = (U_k + V_k) / 2, V_k+1 = (D U_k + V_k) / 2
            let nu = m.half(m.add(u, v));
            let nv = m.half(m.add(m.mul(dm, u), v));
            u = nu;
            v = nv;
            qk = m.mul(qk, qm);
        }
    }
    if u == 0 || v == 0 {
        return true;
    }
    for _ in 1..s {
        v = m.sub(m.mul(v, v), m.add(qk, qk));
        if v == 0 {
            return true;
        }
        qk = m.mul(qk, qk);
    }
    false
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    if a == 0 {
        return b;
    }
    if b == 0 {
        return a;
    }
    let shift = (a | b).trailing_zeros();
    a >>= a.trailing_zeros();
    loop {
        b >>= b.trailing_zeros();
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        b -= a;
        if b == 0 {
            return a << shift;
        }
    }
}

fn rho(n: u128) -> u128 {
    let m = Mont128::new(n);
    let mut c = m.one;
    loop {
        if let Some(d) = rho_with(&m, c) {
            return d;
        }
        c = m.add(c, m.one);
    }
}

fn rho_with(m: &Mont128, c: u128) -> Option<u128> {
    const BATCH: u64 = 128;
    let n = m.n;
    let f = |x: u128| m.add(m.mul(x, x), c);
    let mut y = m.add(m.one, m.one);
    let mut x = y;
    let mut ys = y;
    let mut q = m.one;
    let mut g = 1;
    let mut r: u64 = 1;
    while g == 1 {
        x = y;
        for _ in 0..r {
            y = f(y);
        }
        let mut k = 0;
        while k < r && g == 1 {
            ys = y;
            for _ in 0..BATCH.min(r - k) {
                y = f(y);
                q = m.mul(q, x.abs_diff(y));
            }
            g = gcd(q, n);
            k += BATCH;
        }
        r *= 2;
    }
    if g == n {
        loop {
            ys = f(ys);
            g = gcd(x.abs_diff(ys), n);
            if g != 1 {
                break;
            }
        }
    }
    (g != n).then_some(g)
}

/// 小さな素因数を持たない `n` (> 1) を分解して `out` に加える (順不同)。
pub fn factor_large(n: u128, out: &mut Vec<u128>) {
    if let Ok(n) = u64::try_from(n) {
        num64::factor_large(n, out);
        return;
    }
    if is_prime_odd(n) {
        out.push(n);
        return;
    }
    let d = rho(n);
    factor_large(d, out);
    factor_large(n / d, out);
}

/// `n` が奇素数 `PRIMES[i]` で割り切れれば商を返す (GNU の factor.c の 2 語の試し割りと同じ方法)。
///
/// `n = hi * 2^64 + lo`、`p` の 2^64 を法とする逆元を `inv` とする。割り切れるなら商の下位の語は
/// `q0 = lo * inv mod 2^64` で、`n - q0 * p = (hi - h) * 2^64` (`h` は `q0 * p` の上位の語) となる。
/// したがって `h <= hi` かつ `hi - h` が `p` で割り切れることが条件で、商の上位の語は
/// `(hi - h) * inv mod 2^64` になる。
#[inline(always)]
fn div_exact(n: u128, i: usize) -> Option<u128> {
    let (hi, lo) = ((n >> 64) as u64, n as u64);
    let inv = INV64[i];
    let q0 = lo.wrapping_mul(inv);
    let h = ((u128::from(q0) * u128::from(PRIMES[i])) >> 64) as u64;
    if h > hi {
        return None;
    }
    let q1 = (hi - h).wrapping_mul(inv);
    if q1 > LIM64[i] {
        return None;
    }
    Some((u128::from(q1) << 64) | u128::from(q0))
}

/// `n` の素因数を小さい順に `out` に加える。
pub fn factor(n: u128, out: &mut Vec<u128>) {
    if let Ok(n) = u64::try_from(n) {
        num64::factor(n, out);
        return;
    }
    let tz = n.trailing_zeros();
    for _ in 0..tz {
        out.push(2);
    }
    let mut n = n >> tz;
    let mut i = 1;
    while i < COUNT {
        if let Ok(small) = u64::try_from(n) {
            num64::factor_odd_from(small, i, out);
            return;
        }
        while let Some(q) = div_exact(n, i) {
            out.push(u128::from(PRIMES[i]));
            n = q;
        }
        i += 1;
    }
    if let Ok(small) = u64::try_from(n) {
        num64::factor_odd_from(small, COUNT, out);
        return;
    }
    let first = out.len();
    factor_large(n, out);
    out[first..].sort_unstable();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn factors(n: u128) -> Vec<u128> {
        let mut v = Vec::new();
        factor(n, &mut v);
        v
    }

    #[test]
    fn lucas() {
        // 強い Lucas 擬素数 (5459 = 53 * 103 など) は通り、底 2 の強擬素数は通らない
        for (n, prime) in [
            (5459u128, true),
            (5777, true),
            (10877, true),
            (16109, true),
            (18971, true),
            (3825123056546413051, false),
            (5, true),
            (1000003, true),
            (18446744073709551557, true),
            ((1 << 127) - 1, true),
            (u128::MAX - 158, true),
            (u128::MAX - 2, false),
        ] {
            assert_eq!(strong_lucas(&Mont128::new(n)), prime, "{n}");
        }
        // 20000 未満で通るのは素数と 5 つの強い Lucas 擬素数だけ
        for n in (3..20000u128).step_by(2) {
            let prime = (3..n).take_while(|d| d * d <= n).all(|d| n % d != 0);
            let pseudo = [5459, 5777, 10877, 16109, 18971].contains(&n);
            assert_eq!(strong_lucas(&Mont128::new(n)), prime || pseudo, "{n}");
        }
    }

    #[test]
    fn divisibility() {
        let ns = [
            u128::MAX,
            u128::MAX - 1,
            1 << 64,
            (1 << 64) + 1,
            3 * 4999 * 4999 * (1u128 << 90),
            340282366920938463463374607431768211297,
            4999u128.pow(10),
        ];
        for &n in &ns {
            for (i, &p) in PRIMES.iter().enumerate().skip(1) {
                let p = u128::from(p);
                for m in [n, n / 3, n.wrapping_mul(7) | 1] {
                    let expected = (m % p == 0).then_some(m / p);
                    assert_eq!(div_exact(m, i), expected, "{m} {p}");
                }
            }
        }
    }

    #[test]
    fn mul_wide_matches() {
        let a = u128::MAX;
        assert_eq!(mul_wide(a, a), (1, u128::MAX - 1));
        assert_eq!(mul_wide(1 << 64, 1 << 64), (0, 1));
    }

    #[test]
    fn large() {
        assert_eq!(factors(1 << 127), vec![2; 127]);
        assert_eq!(
            factors(u128::MAX),
            vec![3, 5, 17, 257, 641, 65537, 274177, 6700417, 67280421310721]
        );
        assert_eq!(
            factors(340282366920938463463374607431768211297),
            vec![340282366920938463463374607431768211297]
        );
        assert_eq!(
            factors(1000000007 * 18446744073709551557),
            vec![1000000007, 18446744073709551557]
        );
        assert_eq!(
            factors(1000003 * 1000000000000000003 * 9),
            vec![3, 3, 1000003, 1000000000000000003]
        );
    }
}
