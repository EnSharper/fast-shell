//! 64 ビットの数の素因数分解 (試し割り・Miller-Rabin・Pollard の ρ 法)。
//!
//! 剰余の乗算はモンゴメリ乗算で行う (法は奇数)。

use crate::primes::{COUNT, INV64, LIM64, PRIMES};

/// 法 `n` (奇数) のモンゴメリ表現の演算。値は `[0, n)` の `x * 2^64 mod n`。
#[derive(Clone, Copy)]
pub struct Mont64 {
    n: u64,
    /// `n` の 2^64 を法とする逆元。
    ninv: u64,
    /// `2^64 mod n` (1 のモンゴメリ表現)。
    one: u64,
    /// `2^128 mod n`。
    r2: u64,
}

impl Mont64 {
    pub fn new(n: u64) -> Self {
        debug_assert!(n & 1 == 1 && n > 1);
        let one = ((u64::MAX % n) + 1) % n;
        let r2 = (u128::from(one) * u128::from(one) % u128::from(n)) as u64;
        Mont64 {
            n,
            ninv: crate::primes::inverse64(n),
            one,
            r2,
        }
    }

    /// `t / 2^64 mod n` (`t < n * 2^64`)。
    #[inline(always)]
    fn redc(&self, t: u128) -> u64 {
        let lo = t as u64;
        let hi = (t >> 64) as u64;
        let m = lo.wrapping_mul(self.ninv);
        // m * n の下位 64 ビットは lo と等しいので、上位どうしの差が結果になる
        let mn_hi = ((u128::from(m) * u128::from(self.n)) >> 64) as u64;
        let (r, borrow) = hi.overflowing_sub(mn_hi);
        if borrow {
            r.wrapping_add(self.n)
        } else {
            r
        }
    }

    #[inline(always)]
    pub fn mul(&self, a: u64, b: u64) -> u64 {
        self.redc(u128::from(a) * u128::from(b))
    }

    #[inline(always)]
    fn add(&self, a: u64, b: u64) -> u64 {
        let (s, carry) = a.overflowing_add(b);
        if carry || s >= self.n {
            s.wrapping_sub(self.n)
        } else {
            s
        }
    }

    fn convert(&self, a: u64) -> u64 {
        self.mul(a % self.n, self.r2)
    }

    fn pow(&self, base: u64, mut e: u64) -> u64 {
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

/// 奇数 `n` (> 1) が底 `a` の強擬素数か (`a mod n == 0` なら真とする)。
fn strong_probable_prime(m: &Mont64, a: u64) -> bool {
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

/// 奇数 `n` (> 1、小さな素因数を持たない) が素数か。64 ビットの範囲で決定的な底を使う。
pub fn is_prime_odd(n: u64) -> bool {
    let m = Mont64::new(n);
    // Jaeschke: 4,759,123,141 未満は底 2, 7, 61 で決定的
    // それ以上は Sinclair の 7 つの底で 2^64 未満すべてに決定的
    let bases: &[u64] = if n < 4_759_123_141 {
        &[2, 7, 61]
    } else {
        &[2, 325, 9375, 28178, 450775, 9780504, 1795265022]
    };
    bases.iter().all(|&a| strong_probable_prime(&m, a))
}

pub fn gcd(mut a: u64, mut b: u64) -> u64 {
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

/// 奇数の合成数 `n` の自明でない約数を Pollard の ρ 法 (Brent の変形) で求める。
fn rho(n: u64) -> u64 {
    let m = Mont64::new(n);
    let mut c = m.one;
    loop {
        if let Some(d) = rho_with(&m, c) {
            return d;
        }
        c = m.add(c, m.one);
    }
}

fn rho_with(m: &Mont64, c: u64) -> Option<u64> {
    const BATCH: u64 = 128;
    let n = m.n;
    let f = |x: u64| m.add(m.mul(x, x), c);
    let diff = |a: u64, b: u64| a.abs_diff(b);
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
                q = m.mul(q, diff(x, y));
            }
            g = gcd(q, n);
            k += BATCH;
        }
        r *= 2;
    }
    if g == n {
        // まとめた積が 0 になった。1 歩ずつやり直す
        loop {
            ys = f(ys);
            g = gcd(diff(x, ys), n);
            if g != 1 {
                break;
            }
        }
    }
    (g != n).then_some(g)
}

/// 小さな素因数を持たない `n` (> 1) を分解して `out` に加える (順不同)。
pub fn factor_large(n: u64, out: &mut Vec<u128>) {
    if is_prime_odd(n) {
        out.push(u128::from(n));
        return;
    }
    let d = rho(n);
    factor_large(d, out);
    factor_large(n / d, out);
}

/// `n` の素因数を小さい順に `out` に加える (`n < 2` なら何も加えない)。
pub fn factor(n: u64, out: &mut Vec<u128>) {
    if n < 2 {
        return;
    }
    let tz = n.trailing_zeros();
    for _ in 0..tz {
        out.push(2);
    }
    factor_odd_from(n >> tz, 1, out);
}

/// 奇数 `n` を、`PRIMES[start..]` で試し割りしてから分解する。
/// `PRIMES[..start]` の素因数を持たないこと。
pub fn factor_odd_from(mut n: u64, start: usize, out: &mut Vec<u128>) {
    // GNU と同じく 8 個ずつまとめて割り、平方根を超えたかはまとめた単位で確かめる
    // (平方根を超えた素数で割っても結果は変わらない)
    let mut i = start;
    while i < COUNT {
        let p = u64::from(PRIMES[i]);
        if p * p > n {
            if n > 1 {
                out.push(u128::from(n));
            }
            return;
        }
        let end = (i + 8).min(COUNT);
        while i < end {
            let inv = INV64[i];
            let lim = LIM64[i];
            let mut q = n.wrapping_mul(inv);
            while q <= lim {
                out.push(u128::from(PRIMES[i]));
                n = q;
                q = n.wrapping_mul(inv);
            }
            i += 1;
        }
    }
    if n == 1 {
        return;
    }
    let first = out.len();
    factor_large(n, out);
    out[first..].sort_unstable();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn factors(n: u64) -> Vec<u128> {
        let mut v = Vec::new();
        factor(n, &mut v);
        v
    }

    #[test]
    fn small() {
        assert_eq!(factors(0), Vec::<u128>::new());
        assert_eq!(factors(1), Vec::<u128>::new());
        assert_eq!(factors(2), vec![2]);
        assert_eq!(factors(12), vec![2, 2, 3]);
        for n in 2..20000u64 {
            let f = factors(n);
            assert_eq!(f.iter().product::<u128>(), u128::from(n));
            assert!(f.windows(2).all(|w| w[0] <= w[1]));
        }
    }

    #[test]
    fn large() {
        assert_eq!(
            factors(18446744073709551615),
            vec![3, 5, 17, 257, 641, 65537, 6700417]
        );
        assert_eq!(factors(18446744073709551557), vec![18446744073709551557]);
        assert_eq!(
            factors(4294967291 * 4294967279),
            vec![4294967279, 4294967291]
        );
        assert_eq!(factors(1000003 * 1000003 * 1000003), vec![1000003; 3]);
        // 底 2 の強擬素数
        assert_eq!(factors(3215031751), vec![151, 751, 28351]);
        assert_eq!(factors(3825123056546413051), vec![149491, 747451, 34233211]);
    }
}
