//! 小さな数 (2^24 未満) の素数表 (奇数ごとに 1 ビット)。
//!
//! 多くの小さな数 (`seq 1 10000000 | factor` など) を分解するときは、残りの因数が素数かを
//! 表で確かめれば、平方根まで試し割りをせずに済む。2^16 個ずつの区間に分け、区間の数を
//! 初めて調べるときにその区間だけを篩で作る (1 区間は数十マイクロ秒、4 KiB。全体で 1 MiB)。
//! 表を使い始めるのは 2^24 未満の数をある程度の数 ([`BUILD_AFTER`]) 分解してからにする。

use crate::primes::{COUNT, INV64, LIM64, PRIMES};

/// 表で扱う数の上限 (これ未満)。
pub const LIMIT: u64 = 1 << 24;

/// 表を使い始めるまでに試し割りで分解する、`LIMIT` 未満の数の個数。
pub const BUILD_AFTER: u32 = 10_000;

/// 1 区間の数の個数の 2 の対数。
const SEG_BITS: u32 = 16;

/// 1 区間の奇数の個数を 64 で割ったもの (語数)。
const SEG_WORDS: usize = 1 << (SEG_BITS - 7);

/// 奇数 `n` (< `LIMIT`) が合成数ならビットを立てた表を区間ごとに持つ。
pub struct PrimeTable(Vec<Option<Box<[u64; SEG_WORDS]>>>);

impl PrimeTable {
    pub fn new() -> Self {
        PrimeTable(vec![None; (LIMIT >> SEG_BITS) as usize])
    }

    /// 区間 `seg` の表を作る。
    fn build(seg: u64) -> Box<[u64; SEG_WORDS]> {
        let lo = seg << SEG_BITS;
        let hi = lo + (1 << SEG_BITS);
        // 区間の奇数 lo + 1 + 2i をビット i に対応させる
        let mut t = Box::new([0u64; SEG_WORDS]);
        if seg == 0 {
            t[0] |= 1; // 1 は素数ではない
        }
        for &p in PRIMES.iter().take(COUNT).skip(1) {
            let p = u64::from(p);
            if p * p >= hi {
                break;
            }
            // lo 以上で p * p 以上の、p の奇数倍
            let mut j = (p * p).max(lo.div_ceil(p) * p);
            if j % 2 == 0 {
                j += p;
            }
            while j < hi {
                let i = ((j - lo) / 2) as usize;
                t[i / 64] |= 1 << (i % 64);
                j += 2 * p;
            }
        }
        t
    }

    /// 奇数 `n` (< `LIMIT`) が素数か。
    #[inline]
    fn is_prime_odd(&mut self, n: u64) -> bool {
        let seg = n >> SEG_BITS;
        let t = self.0[seg as usize].get_or_insert_with(|| Self::build(seg));
        let i = ((n & ((1 << SEG_BITS) - 1)) / 2) as usize;
        t[i / 64] >> (i % 64) & 1 == 0
    }

    /// `n` (< `LIMIT`) の素因数を小さい順に `out` に加える。
    #[inline]
    pub fn factor(&mut self, n: u64, out: &mut Vec<u128>) {
        debug_assert!(n < LIMIT);
        if n < 2 {
            return;
        }
        let tz = n.trailing_zeros();
        for _ in 0..tz {
            out.push(2);
        }
        let mut n = n >> tz;
        if n == 1 {
            return;
        }
        if self.is_prime_odd(n) {
            out.push(u128::from(n));
            return;
        }
        // 合成数なので最小の素因数は 2^12 未満 (表に入っている)
        let mut i = 1;
        loop {
            let p = u64::from(PRIMES[i]);
            let mut q = n.wrapping_mul(INV64[i]);
            if q <= LIM64[i] {
                loop {
                    out.push(u128::from(p));
                    n = q;
                    q = n.wrapping_mul(INV64[i]);
                    if q > LIM64[i] {
                        break;
                    }
                }
                if n == 1 {
                    return;
                }
                if p * p > n || self.is_prime_odd(n) {
                    out.push(u128::from(n));
                    return;
                }
            }
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_trial_division() {
        let mut t = PrimeTable::new();
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for n in (0..200_000).chain(LIMIT - 100_000..LIMIT) {
            a.clear();
            b.clear();
            t.factor(n, &mut a);
            crate::num64::factor(n, &mut b);
            assert_eq!(a, b, "{n}");
        }
    }
}
