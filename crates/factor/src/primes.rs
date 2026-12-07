//! 試し割りに使う小さな素数の表 (コンパイル時に篩で作る)。
//!
//! 割り切れるかの判定は除算を使わず、奇数 `p` の 2^64 (2^128) を法とする逆元 `inv` を掛けて
//! `n * inv <= MAX / p` を比べる (GNU の factor.c と同じ方法)。割り切れるときは `n * inv` が
//! そのまま商になる。

/// 表に入れる素数の上限 (これ未満の素数を持つ)。GNU と同じく 5000 未満にしている。
const LIMIT: usize = 5000;

/// `LIMIT` 未満の素数の個数。
pub const COUNT: usize = count_primes();

/// 2 から始まる `LIMIT` 未満の素数。
pub static PRIMES: [u32; COUNT] = make_primes();

/// 奇素数 `PRIMES[i]` (i >= 1) の、2^64 を法とする逆元 (`PRIMES[0]` = 2 の欄は使わない)。
pub static INV64: [u64; COUNT] = make_inv64();

/// `u64::MAX / PRIMES[i]`。
pub static LIM64: [u64; COUNT] = make_lim64();

const fn sieve() -> [bool; LIMIT] {
    let mut composite = [false; LIMIT];
    composite[0] = true;
    composite[1] = true;
    let mut i = 2;
    while i * i < LIMIT {
        if !composite[i] {
            let mut j = i * i;
            while j < LIMIT {
                composite[j] = true;
                j += i;
            }
        }
        i += 1;
    }
    composite
}

const fn count_primes() -> usize {
    let composite = sieve();
    let mut n = 0;
    let mut i = 0;
    while i < LIMIT {
        if !composite[i] {
            n += 1;
        }
        i += 1;
    }
    n
}

const fn make_primes() -> [u32; COUNT] {
    let composite = sieve();
    let mut primes = [0; COUNT];
    let mut n = 0;
    let mut i = 0;
    while i < LIMIT {
        if !composite[i] {
            primes[n] = i as u32;
            n += 1;
        }
        i += 1;
    }
    primes
}

/// 奇数 `p` の 2^64 を法とする逆元 (ニュートン法。1 回ごとに正しいビット数が倍になる)。
pub const fn inverse64(p: u64) -> u64 {
    let mut inv = p; // p * p ≡ 1 (mod 8) なので下位 3 ビットは正しい
    let mut i = 0;
    while i < 5 {
        inv = inv.wrapping_mul(2u64.wrapping_sub(p.wrapping_mul(inv)));
        i += 1;
    }
    inv
}

/// 奇数 `p` の 2^128 を法とする逆元。
pub const fn inverse128(p: u128) -> u128 {
    let mut inv = p;
    let mut i = 0;
    while i < 6 {
        inv = inv.wrapping_mul(2u128.wrapping_sub(p.wrapping_mul(inv)));
        i += 1;
    }
    inv
}

const fn make_inv64() -> [u64; COUNT] {
    let primes = make_primes();
    let mut inv = [0; COUNT];
    let mut i = 1;
    while i < COUNT {
        inv[i] = inverse64(primes[i] as u64);
        i += 1;
    }
    inv
}

const fn make_lim64() -> [u64; COUNT] {
    let primes = make_primes();
    let mut lim = [0; COUNT];
    let mut i = 0;
    while i < COUNT {
        lim[i] = u64::MAX / primes[i] as u64;
        i += 1;
    }
    lim
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table() {
        assert_eq!(COUNT, 669);
        assert_eq!(&PRIMES[..6], &[2, 3, 5, 7, 11, 13]);
        assert_eq!(PRIMES[COUNT - 1], 4999);
        for i in 1..COUNT {
            let p = u64::from(PRIMES[i]);
            assert_eq!(p.wrapping_mul(INV64[i]), 1);
            assert_eq!(u128::from(p).wrapping_mul(inverse128(u128::from(p))), 1);
            assert_eq!(LIM64[i], u64::MAX / p);
        }
    }
}
