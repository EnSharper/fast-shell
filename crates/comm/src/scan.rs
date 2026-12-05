//! 行の区切りの探索 (`memchr` 相当)。`crates/cut/src/scan.rs` の `find` と同じ。
//!
//! 先頭の 32 バイトは 8 バイトずつ SWAR で調べ (行が短い場合に速い)、その先は 64 バイトの
//! ブロックごとに「含むかどうか」だけを調べる (固定長配列の畳み込みはコンパイラの
//! 自動ベクトル化が効く)。64 バイトに満たない残りは再び SWAR で調べる。

/// SWAR で調べる先頭部分の長さ。
const SWAR_PREFIX: usize = 32;
/// ブロックの長さ。
const BLOCK: usize = 64;

const LO: u64 = 0x0101_0101_0101_0101;
const HI: u64 = 0x8080_8080_8080_8080;

#[inline(always)]
fn load(hay: &[u8], i: usize) -> u64 {
    let bytes: [u8; 8] = hay[i..i + 8].try_into().expect("8 バイト");
    u64::from_le_bytes(bytes)
}

/// `word` のうち 0 のバイトに最上位ビットを立てる。最下位の立ったビットは正確
/// (それより上位のバイトには桁借りによる誤検出がありうる)。
#[inline(always)]
fn zero_bytes(word: u64) -> u64 {
    word.wrapping_sub(LO) & !word & HI
}

/// `hay` の中で最初の `a` の位置。
#[inline]
pub fn find(a: u8, hay: &[u8]) -> Option<usize> {
    let pattern = LO * u64::from(a);
    let len = hay.len();
    let mut i = 0;
    while i + 8 <= len && i < SWAR_PREFIX {
        let m = zero_bytes(load(hay, i) ^ pattern);
        if m != 0 {
            return Some(i + (m.trailing_zeros() / 8) as usize);
        }
        i += 8;
    }
    while i + BLOCK <= len {
        let block: &[u8; BLOCK] = hay[i..i + BLOCK].try_into().expect("ブロック");
        if block.iter().fold(false, |acc, &c| acc | (c == a)) {
            return block.iter().position(|&c| c == a).map(|k| i + k);
        }
        i += BLOCK;
    }
    while i + 8 <= len {
        let m = zero_bytes(load(hay, i) ^ pattern);
        if m != 0 {
            return Some(i + (m.trailing_zeros() / 8) as usize);
        }
        i += 8;
    }
    hay[i..].iter().position(|&c| c == a).map(|k| i + k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_matches_naive() {
        // 位置と長さを変えて、境界 (8・32・64 バイト) の前後をすべて調べる
        for len in 0..300 {
            for pos in 0..=len {
                for a in [b'\n', 0, 0x80, 0xff] {
                    let mut hay: Vec<u8> = (0..len)
                        .map(|k| [b'a', a.wrapping_add(1), a.wrapping_sub(1), 0x7f][k % 4])
                        .collect();
                    if pos < len {
                        hay[pos] = a;
                        if pos + 1 < len {
                            hay[pos + 1] = a;
                        }
                    }
                    let naive = hay.iter().position(|&c| c == a);
                    assert_eq!(find(a, &hay), naive, "{len} {pos} {a}");
                }
            }
        }
    }
}
