//! ランダムな順列 (gnulib の `randperm_new`)。
//!
//! 先頭から `i` 番目と `i + choose(n - i)` 番目を入れ替える (Fisher–Yates) ことで、
//! `n` 要素のランダムな順列の先頭 `h` 要素を作る。乱数を引く順序と回数は GNU と同じなので、
//! 同じ乱数源からは同じ順列になる。
//!
//! GNU は `n` が大きく `h` が小さい場合に、配列の代わりにハッシュ表で入れ替えを記録する
//! (疎な方式)。GNU 9.4 の疎な方式には不具合があり、`i == j` (入れ替えない) のとき、位置 `i` が
//! それ以前に入れ替え済みでも本来の値ではなく `i` を出力する (結果に重複が出うる)。
//! `--random-source` で GNU と同じ出力にするため、この不具合も再現する。そのため疎・密の
//! 切り替えは GNU と同じ条件にしなければならない。

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use crate::rng::{Rand, RandError};

/// 順列の要素 (添字) の型。要素数が `u32` に収まれば `u32` を使い、メモリと
/// キャッシュの使用量を半分にする。
pub trait Idx: Copy {
    fn from_usize(i: usize) -> Self;
    fn to_usize(self) -> usize;
}

impl Idx for u32 {
    #[inline(always)]
    fn from_usize(i: usize) -> Self {
        i as u32
    }
    #[inline(always)]
    fn to_usize(self) -> usize {
        self as usize
    }
}

impl Idx for usize {
    #[inline(always)]
    fn from_usize(i: usize) -> Self {
        i
    }
    #[inline(always)]
    fn to_usize(self) -> usize {
        self
    }
}

/// 順列を作れなかった理由。
#[derive(Debug)]
pub enum PermError {
    Rand(RandError),
    /// 配列を確保できなかった (GNU の `xalloc_die`: `memory exhausted`)。
    NoMemory,
}

impl From<RandError> for PermError {
    fn from(e: RandError) -> Self {
        PermError::Rand(e)
    }
}

/// `n` 要素のランダムな順列の先頭 `h` 要素 (`h <= n`) を返す。
pub fn randperm<T: Idx, R: Rand>(rng: &mut R, h: usize, n: usize) -> Result<Vec<T>, PermError> {
    debug_assert!(h <= n);
    if h == 0 {
        return Ok(Vec::new());
    }
    // GNU と同じ条件 (疎な方式は GNU の不具合を再現するため、結果に影響する)
    if n >= 128 * 1024 && n / h >= 32 {
        return sparse(rng, h, n);
    }
    let mut v: Vec<T> = Vec::new();
    v.try_reserve_exact(n).map_err(|_| PermError::NoMemory)?;
    v.extend((0..n).map(T::from_usize));
    partial_shuffle(rng, &mut v, h)?;
    v.truncate(h);
    Ok(v)
}

/// `v` の先頭 `h` 要素を、`v` 全体のランダムな順列の先頭になるよう入れ替える。
pub fn partial_shuffle<T: Copy, R: Rand>(
    rng: &mut R,
    v: &mut [T],
    h: usize,
) -> Result<(), RandError> {
    let n = v.len();
    // 配列が大きいとキャッシュミスが律速になるため、入れ替える位置を先に何個か引いて
    // 先読みしておく (乱数を引く順序は変わらない)
    const AHEAD: usize = 16;
    if std::mem::size_of_val(v) < (4 << 20) || h <= AHEAD {
        for i in 0..h {
            let j = i + rng.choose((n - i) as u64)? as usize;
            v.swap(i, j);
        }
        return Ok(());
    }
    let mut ring = [0usize; AHEAD];
    for (k, slot) in ring.iter_mut().enumerate() {
        *slot = k + rng.choose((n - k) as u64)? as usize;
        prefetch(v.as_ptr().wrapping_add(*slot));
    }
    for i in 0..h {
        let slot = i % AHEAD;
        let j = ring[slot];
        let next = i + AHEAD;
        if next < h {
            let nj = next + rng.choose((n - next) as u64)? as usize;
            ring[slot] = nj;
            prefetch(v.as_ptr().wrapping_add(nj));
        }
        v.swap(i, j);
    }
    Ok(())
}

/// 疎な方式: 入れ替えた位置だけをハッシュ表に記録する。
fn sparse<T: Idx, R: Rand>(rng: &mut R, h: usize, n: usize) -> Result<Vec<T>, PermError> {
    let mut map: HashMap<usize, usize, BuildHasherDefault<IdHasher>> = HashMap::default();
    map.try_reserve(h.saturating_mul(2))
        .map_err(|_| PermError::NoMemory)?;
    let mut v = Vec::new();
    v.try_reserve_exact(h).map_err(|_| PermError::NoMemory)?;
    for i in 0..h {
        let j = i + rng.choose((n - i) as u64)? as usize;
        if j == i {
            // GNU 9.4 の sparse_swap は i == j のとき、入れ替え済みでも i を出力する
            // (同じ添字を 2 回 hash_remove するため)。位置 i は以降参照されない
            v.push(T::from_usize(i));
            continue;
        }
        let vi = map.get(&i).copied().unwrap_or(i);
        let vj = map.get(&j).copied().unwrap_or(j);
        map.insert(i, vj);
        map.insert(j, vi);
        v.push(T::from_usize(vj));
    }
    Ok(v)
}

/// 整数のキー用の軽いハッシュ (乗算で上位ビットに混ぜる)。
#[derive(Default)]
struct IdHasher(u64);

impl Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(8) ^ u64::from(b)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
    }
    fn write_usize(&mut self, i: usize) {
        self.0 = (i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

/// `p` の指すデータをキャッシュに先読みする (ヒントのみ。`p` は不正でもよい)。
#[inline(always)]
pub fn prefetch<T>(p: *const T) {
    #[cfg(all(target_arch = "x86_64", target_feature = "sse"))]
    {
        // SAFETY: prefetch 命令はメモリを読まず、不正なアドレスでも例外にならない。
        // SSE は x86_64 の基本命令セットに含まれる。
        unsafe {
            std::arch::x86_64::_mm_prefetch(p.cast::<i8>(), std::arch::x86_64::_MM_HINT_T0);
        }
    }
    #[cfg(all(target_arch = "x86", target_feature = "sse"))]
    {
        // SAFETY: prefetch 命令はメモリを読まず、不正なアドレスでも例外にならない。
        // `target_feature = "sse"` で SSE が使えることを確かめている。
        unsafe {
            std::arch::x86::_mm_prefetch(p.cast::<i8>(), std::arch::x86::_MM_HINT_T0);
        }
    }
    #[cfg(not(any(
        all(target_arch = "x86_64", target_feature = "sse"),
        all(target_arch = "x86", target_feature = "sse")
    )))]
    let _ = p;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 決まった列を返す乱数源 (尽きたら 0)。
    struct Seq(Vec<u64>, usize);

    impl Rand for Seq {
        fn choose(&mut self, choices: u64) -> Result<u64, RandError> {
            let v = self.0.get(self.1).copied().unwrap_or(0) % choices;
            self.1 += 1;
            Ok(v)
        }
    }

    fn naive(vals: &[u64], h: usize, n: usize) -> Vec<usize> {
        let mut r = Seq(vals.to_vec(), 0);
        let mut v: Vec<usize> = (0..n).collect();
        for i in 0..h {
            let j = i + r.choose((n - i) as u64).unwrap() as usize;
            v.swap(i, j);
        }
        v.truncate(h);
        v
    }

    #[test]
    fn dense_sparse_and_prefetch_agree() {
        let vals: Vec<u64> = (0..5000u64)
            .map(|x| x.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 7)
            .collect();
        for (h, n) in [
            (1, 1),
            (3, 5),
            (10, 200_000),
            (100, 200_000),
            (2000, 2_000_000),
        ] {
            let expected = naive(&vals, h, n);
            let got: Vec<usize> = randperm(&mut Seq(vals.clone(), 0), h, n).unwrap();
            assert_eq!(got, expected, "h={h} n={n}");
            let got: Vec<u32> = randperm(&mut Seq(vals.clone(), 0), h, n).unwrap();
            assert!(got.iter().zip(&expected).all(|(&a, &b)| a as usize == b));
            let mut v: Vec<usize> = (0..n).collect();
            partial_shuffle(&mut Seq(vals.clone(), 0), &mut v, h).unwrap();
            assert_eq!(&v[..h], &expected[..]);
        }
        assert!(randperm::<u32, _>(&mut Seq(vec![], 0), 0, 0)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn sparse_reproduces_gnu_bug_when_i_equals_j() {
        // i = 0 で 0 と 1 を入れ替え、i = 1 で j = 1 (入れ替えない)。本来は 0 だが GNU は 1
        let got: Vec<u32> = randperm(&mut Seq(vec![1, 0], 0), 2, 200_000).unwrap();
        assert_eq!(got, [1, 1]);
        // 密な方式 (GNU に不具合は無い) では本来の値
        let got: Vec<u32> = randperm(&mut Seq(vec![1, 0], 0), 2, 5).unwrap();
        assert_eq!(got, [1, 0]);
    }
}
