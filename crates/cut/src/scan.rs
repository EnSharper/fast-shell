//! バイトの探索。
//!
//! - [`find`]: 最初の 1 種類のバイトの位置 (`memchr` 相当)。先頭の 32 バイトは 8 バイトずつ
//!   SWAR で調べ (行が短い場合に速い)、その先は 64 バイトのブロックごとに「含むかどうか」だけを
//!   調べる (固定長配列の畳み込みはコンパイラの自動ベクトル化が効く)。64 バイトに満たない
//!   残りは再び SWAR で調べる。
//! - [`Scanner`]: 2 種類のバイト (フィールドの区切りと行の区切り) の位置を順に返す。
//!   64 バイトごとに該当する位置のビットマスクを作り、ビットを順に取り出す。
//!   探索の結果を待たずに次のブロックを調べられるため、短いフィールドが続く場合に
//!   区切りごとに `memchr2` を呼ぶより速い (x86 / x86-64 では SSE2 でマスクを作る)。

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

/// `a` か `b` の位置を前から順に返す。
pub struct Scanner<'a> {
    hay: &'a [u8],
    a: u8,
    b: u8,
    /// 調べているブロックの先頭。
    base: usize,
    /// ブロック内でまだ返していない位置のビット。
    mask: u64,
}

impl<'a> Scanner<'a> {
    pub fn new(hay: &'a [u8], a: u8, b: u8) -> Self {
        let mut s = Scanner {
            hay,
            a,
            b,
            base: 0,
            mask: 0,
        };
        s.seek(0);
        s
    }

    /// 位置 `pos` 以降を探すようにする。
    pub fn seek(&mut self, pos: usize) {
        self.base = pos - pos % BLOCK;
        self.mask = if self.base < self.hay.len() {
            self.block_mask() & (u64::MAX << (pos - self.base))
        } else {
            0
        };
    }

    /// 次の位置。
    #[inline]
    pub fn next_pos(&mut self) -> Option<usize> {
        loop {
            if self.mask != 0 {
                let i = self.mask.trailing_zeros() as usize;
                self.mask &= self.mask - 1;
                return Some(self.base + i);
            }
            if self.base + BLOCK >= self.hay.len() {
                return None;
            }
            self.base += BLOCK;
            self.mask = self.block_mask();
        }
    }

    #[inline(always)]
    fn block_mask(&self) -> u64 {
        match self.hay.get(self.base..self.base + BLOCK) {
            Some(block) => mask64(block.try_into().expect("ブロック"), self.a, self.b),
            None => mask_scalar(&self.hay[self.base..], self.a, self.b),
        }
    }
}

/// `block` のうち `a` か `b` のバイトの位置のビットを立てる。
#[cfg(all(
    any(target_arch = "x86", target_arch = "x86_64"),
    target_feature = "sse2"
))]
#[inline(always)]
fn mask64(block: &[u8; BLOCK], a: u8, b: u8) -> u64 {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::{
        __m128i, _mm_cmpeq_epi8, _mm_loadu_si128, _mm_movemask_epi8, _mm_or_si128, _mm_set1_epi8,
    };
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::{
        __m128i, _mm_cmpeq_epi8, _mm_loadu_si128, _mm_movemask_epi8, _mm_or_si128, _mm_set1_epi8,
    };
    let mut m = 0u64;
    // SAFETY: SSE2 は target_feature で有効なことをコンパイル時に確認している。
    // 読み込みは 16 バイトずつで、いずれも `block` (64 バイト) の範囲内 (境界の揃っていない
    // 読み込みの `loadu` を使う)。
    unsafe {
        let va = _mm_set1_epi8(a as i8);
        let vb = _mm_set1_epi8(b as i8);
        for j in 0..BLOCK / 16 {
            let v = _mm_loadu_si128(block.as_ptr().add(j * 16).cast::<__m128i>());
            let eq = _mm_or_si128(_mm_cmpeq_epi8(v, va), _mm_cmpeq_epi8(v, vb));
            m |= u64::from(_mm_movemask_epi8(eq) as u16) << (j * 16);
        }
    }
    m
}

/// `block` のうち `a` か `b` のバイトの位置のビットを立てる。
#[cfg(not(all(
    any(target_arch = "x86", target_arch = "x86_64"),
    target_feature = "sse2"
)))]
#[inline(always)]
fn mask64(block: &[u8; BLOCK], a: u8, b: u8) -> u64 {
    mask64_portable(block, a, b)
}

/// [`mask64`] の SIMD を使わない版。
#[cfg_attr(
    all(
        not(test),
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse2"
    ),
    expect(dead_code, reason = "SSE2 が無い環境とテストでだけ使う")
)]
#[inline(always)]
fn mask64_portable(block: &[u8; BLOCK], a: u8, b: u8) -> u64 {
    // 16 バイトずつ組み立てる (64 バイトを一度に組み立てるより速い)
    let mut m = 0u64;
    for (j, part) in block.chunks_exact(16).enumerate() {
        let mut bits = 0u16;
        for (i, &c) in part.iter().enumerate() {
            bits |= u16::from((c == a) | (c == b)) << i;
        }
        m |= u64::from(bits) << (j * 16);
    }
    m
}

/// 64 バイト未満の末尾の部分のマスク。
fn mask_scalar(part: &[u8], a: u8, b: u8) -> u64 {
    part.iter()
        .enumerate()
        .fold(0, |m, (i, &c)| m | (u64::from((c == a) | (c == b)) << i))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive(hay: &[u8], set: &[u8]) -> Option<usize> {
        hay.iter().position(|c| set.contains(c))
    }

    /// 境界の前後で桁借りによる誤検出を起こしやすいデータ。
    fn sample(len: usize, a: u8, b: u8, pos: usize) -> Vec<u8> {
        let mut hay: Vec<u8> = (0..len)
            .map(|k| [b'a', a.wrapping_add(1), b.wrapping_sub(1), 0x7f, 0x80][k % 5])
            .map(|c| if c == a || c == b { b'a' } else { c })
            .collect();
        if pos < len {
            hay[pos] = b;
            if pos + 1 < len {
                hay[pos + 1] = a;
            }
        }
        hay
    }

    const PAIRS: [(u8, u8); 4] = [(b'\n', b'\t'), (0, 0xff), (0x80, 0x01), (b'x', b'x')];

    #[test]
    fn find_matches_naive() {
        // 位置と長さを変えて、境界 (8・32・64 バイト) の前後をすべて調べる
        for len in 0..300 {
            for pos in 0..=len {
                for (a, b) in PAIRS {
                    let hay = sample(len, a, b, pos);
                    assert_eq!(find(a, &hay), naive(&hay, &[a]), "{len} {pos}");
                    assert_eq!(find(b, &hay), naive(&hay, &[b]), "{len} {pos}");
                }
            }
        }
    }

    #[test]
    fn scanner_matches_naive() {
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        for len in [0, 1, 63, 64, 65, 127, 128, 200, 1000] {
            for (a, b) in PAIRS {
                for _ in 0..20 {
                    let hay: Vec<u8> = (0..len)
                        .map(|_| {
                            state ^= state << 13;
                            state ^= state >> 7;
                            state ^= state << 17;
                            [a, b, b'q', 0x7f, 0x80][(state % 5) as usize]
                        })
                        .collect();
                    let expected: Vec<usize> =
                        (0..len).filter(|&i| hay[i] == a || hay[i] == b).collect();
                    let mut s = Scanner::new(&hay, a, b);
                    let got: Vec<usize> = std::iter::from_fn(|| s.next_pos()).collect();
                    assert_eq!(got, expected);
                    assert_eq!(s.next_pos(), None);
                    // 途中の位置から探し直す
                    for from in [0, 1, 5, 63, 64, 70, len] {
                        if from > len {
                            continue;
                        }
                        let mut s = Scanner::new(&hay, a, b);
                        s.seek(from);
                        let got: Vec<usize> = std::iter::from_fn(|| s.next_pos()).collect();
                        let want: Vec<usize> =
                            expected.iter().copied().filter(|&i| i >= from).collect();
                        assert_eq!(got, want, "len {len} from {from}");
                    }
                }
            }
        }
    }

    #[test]
    fn block_mask_matches_scalar() {
        for (a, b) in PAIRS {
            let block: [u8; BLOCK] =
                std::array::from_fn(|i| [a, b, b'q', 0x80, 0xff][(i * 7 + i / 3) % 5]);
            assert_eq!(mask64(&block, a, b), mask_scalar(&block, a, b));
            assert_eq!(mask64_portable(&block, a, b), mask_scalar(&block, a, b));
        }
    }

    /// SIMD を使わない版 (aarch64 などで使う) を、x86 上でも乱数のブロックで確かめる。
    #[test]
    fn portable_mask_matches_scalar_random() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        for (a, b) in PAIRS {
            for _ in 0..500 {
                let block: [u8; BLOCK] = std::array::from_fn(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    [a, b, b'q', 0x7f, 0x80, 0xff][(state % 6) as usize]
                });
                assert_eq!(mask64_portable(&block, a, b), mask_scalar(&block, a, b));
                assert_eq!(mask64(&block, a, b), mask_scalar(&block, a, b));
            }
        }
    }
}
