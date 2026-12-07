//! 128 ビットの数の素因数分解 (試し割り・Miller-Rabin・Pollard の ρ 法)。
//!
//! 2^64 未満になった部分は [`crate::num64`] で分解する。

use crate::num64;
use crate::primes::{inverse128, COUNT, PRIMES};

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

/// 素数判定に使う Miller-Rabin の底 (最初の 20 個の素数)。
///
/// 最初の 13 個の素数で 3.3 * 10^24 (約 2^81) 未満は決定的。それ以上は確率的な判定になる
/// (GMP の `mpz_probab_prime_p` と同じ種類の判定)。
pub const BASES: [u32; 20] = [
    2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 41, 43, 47, 53, 59, 61, 67, 71,
];

/// 奇数 `n` (>= 2^64、小さな素因数を持たない) が素数か。
fn is_prime_odd(n: u128) -> bool {
    let m = Mont128::new(n);
    BASES
        .iter()
        .all(|&a| strong_probable_prime(&m, u128::from(a)))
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
        let p = u128::from(PRIMES[i]);
        let inv = inverse128(p);
        let lim = u128::MAX / p;
        let mut q = n.wrapping_mul(inv);
        while q <= lim {
            out.push(p);
            n = q;
            q = n.wrapping_mul(inv);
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
