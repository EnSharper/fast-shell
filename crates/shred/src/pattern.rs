//! 上書きの模様 (GNU shred.c の `patterns`・`genpattern`・`fillpattern`・`passname`)。
//!
//! 模様は 12 ビットの値 (3 バイトの周期) で、0x1000 のビットが立っていれば 512 バイトごとに
//! 先頭のビットを反転する。負の値は乱数で上書きするパスを表す。

use crate::rng::{RandError, Rng};

/// セクタの大きさ (GNU の `SECTOR_SIZE`)。
pub const SECTOR_SIZE: usize = 512;

/// 乱数のパス。
pub const RANDOM: i32 = -1;

/// GNU の `patterns`: 正の値はその数の模様の組、負の値はその数の乱数のパス、0 は終わり。
const PATTERNS: [i32; 55] = [
    -2, // 2 random passes
    2, 0x000, 0xFFF, // 1-bit
    2, 0x555, 0xAAA, // 2-bit
    -1,    // 1 random pass
    6, 0x249, 0x492, 0x6DB, 0x924, 0xB6D, 0xDB6, // 3-bit
    12, 0x111, 0x222, 0x333, 0x444, 0x666, 0x777, 0x888, 0x999, 0xBBB, 0xCCC, 0xDDD,
    0xEEE, // 4-bit
    -1,    // 1 random pass
    // The following patterns have the first bit per block flipped
    8, 0x1000, 0x1249, 0x1492, 0x16DB, 0x1924, 0x1B6D, 0x1DB6, 0x1FFF, 14, 0x1111, 0x1222, 0x1333,
    0x1444, 0x1555, 0x1666, 0x1777, 0x1888, 0x1999, 0x1AAA, 0x1BBB, 0x1CCC, 0x1DDD, 0x1EEE,
    -1, // 1 random pass
    0,  // End
];

/// GNU の `genpattern`: `num` 回のパスの模様を選んで並べる。
///
/// 乱数の使い方 (`randint_choose` を呼ぶ順序と引数) は GNU と同じ。`dest` は空で、`num` 要素を
/// 確保済みのもの (確保の失敗は呼び出し側で `memory exhausted` にする)。
pub fn genpattern(dest: &mut Vec<i32>, num: usize, rng: &mut Rng) -> Result<(), RandError> {
    dest.clear();
    dest.resize(num, 0);
    if num == 0 {
        return Ok(());
    }

    // Stage 1: choose the passes to use
    let mut p = 0;
    let mut randpasses = 0;
    let mut d = 0;
    let mut n = num;
    loop {
        let k = PATTERNS[p];
        p += 1;
        if k == 0 {
            p = 0;
        } else if k < 0 {
            let k = k.unsigned_abs() as usize;
            if k >= n {
                randpasses += n;
                break;
            }
            randpasses += k;
            n -= k;
        } else if k as usize <= n {
            let k = k as usize;
            dest[d..d + k].copy_from_slice(&PATTERNS[p..p + k]);
            p += k;
            d += k;
            n -= k;
        } else if n < 2 || 3 * n < k as usize {
            randpasses += n;
            break;
        } else {
            // Pad out with n of the k available
            let mut k = k as usize;
            loop {
                if n == k || rng.choose(k as u64)? < n as u64 {
                    dest[d] = PATTERNS[p];
                    d += 1;
                    n -= 1;
                }
                p += 1;
                k -= 1;
                if n == 0 {
                    break;
                }
            }
            break;
        }
    }
    let mut top = num - randpasses;

    // 乱数のパスを先頭と末尾と等間隔の位置に置き (Bresenham の DDA)、残りを混ぜる。
    // GNU は randpasses を 1 減らして使う (patterns の先頭が -2 なので randpasses は 1 以上)
    let randpasses = randpasses - 1;
    let mut accum = randpasses;
    for n in 0..num {
        if accum <= randpasses {
            accum += num - 1;
            dest[top] = dest[n];
            top += 1;
            dest[n] = RANDOM;
        } else {
            let swap = n + rng.choose((top - n) as u64)? as usize;
            dest.swap(n, swap);
        }
        accum -= randpasses;
    }
    Ok(())
}

/// GNU の `periodic_pattern`: 模様が 1 バイトの繰り返しでないか。
pub fn periodic(kind: i32) -> bool {
    if kind <= 0 {
        return false;
    }
    let r = triple(kind);
    r[0] != r[1] || r[0] != r[2]
}

/// 模様の 3 バイト。
fn triple(kind: i32) -> [u8; 3] {
    let mut bits = (kind & 0xfff) as u32;
    bits |= bits << 12;
    [(bits >> 4) as u8, (bits >> 8) as u8, bits as u8]
}

/// GNU の `fillpattern`: `buf` を模様で埋める。`buf` が 3 バイト未満でも先頭の 3 バイトは
/// 書く (`buf` の確保は 3 バイト以上)。`len` は埋める長さ。
pub fn fill(kind: i32, buf: &mut [u8], len: usize) {
    let r = triple(kind);
    buf[..3].copy_from_slice(&r);
    let mut i = 3;
    while i <= len / 2 {
        buf.copy_within(..i, i);
        i *= 2;
    }
    if i < len {
        buf.copy_within(..len - i, i);
    }
    if kind & 0x1000 != 0 {
        for b in buf[..len].iter_mut().step_by(SECTOR_SIZE) {
            *b ^= 0x80;
        }
    }
}

/// GNU の `passname`: 模様の先頭 3 バイトの 16 進表記、乱数なら `random`。
pub fn name(first: Option<&[u8]>) -> String {
    match first {
        Some(d) => format!("{:02x}{:02x}{:02x}", d[0], d[1], d[2]),
        None => "random".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 大きな単位で書いても、模様の 3 バイト周期と 512 バイトごとの反転がファイル全体で続く
    /// (`PassWriter` と同じく、`fill` したバッファの先頭から `lim` バイトずつ書く)。
    #[test]
    fn big_chunks_keep_pattern() {
        let total = 3 * 1024 * 1024 + 12345;
        for &kind in PATTERNS.iter().filter(|&&k| k > 0x10) {
            let chunk: usize = if periodic(kind) { 60 * 1024 } else { 64 * 1024 } * 16;
            let fill_size = chunk.div_ceil(3) * 3;
            let mut buf = vec![0u8; fill_size];
            fill(kind, &mut buf, fill_size);
            let mut out = Vec::with_capacity(total);
            while out.len() < total {
                let lim = chunk.min(total - out.len());
                out.extend_from_slice(&buf[..lim]);
            }
            let t = triple(kind);
            for (i, &b) in out.iter().enumerate() {
                let mut e = t[i % 3];
                if kind & 0x1000 != 0 && i % SECTOR_SIZE == 0 {
                    e ^= 0x80;
                }
                assert_eq!(b, e, "kind {kind:#x} offset {i}");
            }
        }
    }

    #[test]
    fn fill_patterns() {
        let mut buf = vec![0u8; 1030];
        fill(0x249, &mut buf, 1030);
        assert_eq!(&buf[..6], &[0x24, 0x92, 0x49, 0x24, 0x92, 0x49]);
        assert!(buf.chunks(3).all(|c| c == &[0x24, 0x92, 0x49][..c.len()]));
        fill(0x1000, &mut buf, 1030);
        assert_eq!(buf[0], 0x80);
        assert_eq!(buf[512], 0x80);
        assert_eq!(buf[1024], 0x80);
        assert_eq!(buf[1], 0);
        assert_eq!(name(Some(&buf)), "800000");
        fill(0x1000, &mut buf, 0);
        assert_eq!(name(Some(&buf)), "000000");
        assert!(periodic(0x249));
        assert!(!periodic(0x555));
        assert!(!periodic(0x1000));
        assert!(!periodic(-1));
    }
}
