//! バイトの集合の探索 (`memchr` / `memchr3` 相当)。
//!
//! 16 バイトずつ SIMD (x86 / x86-64 は SSE2、AArch64 は NEON) で比較し、該当する位置の
//! ビットマスクの最下位のビットから位置を求める。SIMD が無い環境では 8 バイトずつ SWAR で調べる。
//! 末尾の 16 バイトに満たない部分は 1 バイトずつ調べる。
//!
//! expand と unexpand で同じ内容のファイルを置いている (共通化の候補。fold・paste の `scan` と
//! 同じ方式で、探すバイトの集合を定数で渡せるようにしたもの)。

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
use std::arch::aarch64 as arch;
#[cfg(all(target_arch = "x86", target_feature = "sse2"))]
use std::arch::x86 as arch;
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
use std::arch::x86_64 as arch;

/// SSE2 (x86 / x86-64)。
#[cfg(all(
    any(target_arch = "x86", target_arch = "x86_64"),
    target_feature = "sse2"
))]
mod imp {
    use super::arch::*;

    pub const CHUNK: usize = 16;
    /// マスクの 1 バイトあたりのビット数。
    pub const STRIDE: u32 = 1;

    /// `chunk` のうち `set` のいずれかと等しい位置のビット。
    #[inline(always)]
    pub fn mask<const N: usize>(chunk: &[u8; CHUNK], set: [u8; N]) -> u64 {
        // SAFETY: SSE2 は target_feature で有効なことをコンパイル時に確認している。
        // 読み込みは `chunk` (16 バイト) の範囲で、境界の揃っていない読み込みの `loadu` を使う。
        unsafe {
            let v = _mm_loadu_si128(chunk.as_ptr().cast::<__m128i>());
            let mut m = _mm_setzero_si128();
            for b in set {
                m = _mm_or_si128(m, _mm_cmpeq_epi8(v, _mm_set1_epi8(b as i8)));
            }
            u64::from(_mm_movemask_epi8(m) as u16)
        }
    }
}

/// NEON (AArch64)。16 ビットの各要素を 4 ビット右シフトして 8 ビットに詰めると、
/// 1 バイトの比較結果が 4 ビットになる。
#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
mod imp {
    use super::arch::*;

    pub const CHUNK: usize = 16;
    /// マスクの 1 バイトあたりのビット数。
    pub const STRIDE: u32 = 4;

    /// `chunk` のうち `set` のいずれかと等しい位置のビット。
    #[inline(always)]
    pub fn mask<const N: usize>(chunk: &[u8; CHUNK], set: [u8; N]) -> u64 {
        // SAFETY: NEON は target_feature で有効なことをコンパイル時に確認している。
        // 読み込みは `chunk` (16 バイト) の範囲。
        unsafe {
            let v = vld1q_u8(chunk.as_ptr());
            let mut m = vdupq_n_u8(0);
            for b in set {
                m = vorrq_u8(m, vceqq_u8(v, vdupq_n_u8(b)));
            }
            let nibbles = vshrn_n_u16(vreinterpretq_u16_u8(m), 4);
            vget_lane_u64(vreinterpret_u64_u8(nibbles), 0)
        }
    }
}

/// SIMD が無い環境 (SWAR)。
#[cfg(not(any(
    all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse2"
    ),
    all(target_arch = "aarch64", target_feature = "neon")
)))]
mod imp {
    pub const CHUNK: usize = 8;
    /// マスクの 1 バイトあたりのビット数。
    pub const STRIDE: u32 = 8;

    /// `chunk` のうち `set` のいずれかと等しい位置のビット (最下位の立ったビットだけが正確)。
    #[inline(always)]
    pub fn mask<const N: usize>(chunk: &[u8; CHUNK], set: [u8; N]) -> u64 {
        super::swar_mask(u64::from_le_bytes(*chunk), set)
    }
}

const LO: u64 = 0x0101_0101_0101_0101;
const HI: u64 = 0x8080_8080_8080_8080;

/// `word` のうち 0 のバイトに最上位ビットを立てる。最下位の立ったビットは正確
/// (それより上位のバイトには桁借りによる誤検出がありうる)。
#[cfg_attr(
    any(
        all(
            any(target_arch = "x86", target_arch = "x86_64"),
            target_feature = "sse2"
        ),
        all(target_arch = "aarch64", target_feature = "neon")
    ),
    allow(dead_code, reason = "SIMD が無い環境でだけ使う (テストでは常に使う)")
)]
#[inline(always)]
fn zero_bytes(word: u64) -> u64 {
    word.wrapping_sub(LO) & !word & HI
}

/// 8 バイトのうち `set` のいずれかと等しいバイトの最上位ビットを立てる
/// (最下位の立ったビットだけが正確)。
#[cfg_attr(
    any(
        all(
            any(target_arch = "x86", target_arch = "x86_64"),
            target_feature = "sse2"
        ),
        all(target_arch = "aarch64", target_feature = "neon")
    ),
    allow(dead_code, reason = "SIMD が無い環境でだけ使う (テストでは常に使う)")
)]
#[inline(always)]
fn swar_mask<const N: usize>(word: u64, set: [u8; N]) -> u64 {
    set.iter()
        .fold(0, |m, &b| m | zero_bytes(word ^ (LO * u64::from(b))))
}

/// `hay` の中で `set` のいずれかのバイトが最初に現れる位置。
#[inline(always)]
pub fn find<const N: usize>(hay: &[u8], set: &[u8; N]) -> Option<usize> {
    let set = *set;
    let mut chunks = hay.chunks_exact(imp::CHUNK);
    let mut base = 0;
    for chunk in &mut chunks {
        let m = imp::mask(chunk.try_into().expect("CHUNK バイト"), set);
        if m != 0 {
            return Some(base + (m.trailing_zeros() / imp::STRIDE) as usize);
        }
        base += imp::CHUNK;
    }
    chunks
        .remainder()
        .iter()
        .position(|b| set.contains(b))
        .map(|i| base + i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive<const N: usize>(hay: &[u8], set: &[u8; N]) -> Option<usize> {
        hay.iter().position(|b| set.contains(b))
    }

    #[test]
    fn matches_naive_search() {
        let mut hay = vec![b'x'; 300];
        assert_eq!(find(&hay, b"\n"), None);
        assert_eq!(find(b"", b"\n"), None);
        for (pos, c) in [
            (0, b'\t'),
            (1, b'\n'),
            (7, 0x08),
            (15, b' '),
            (16, b'\t'),
            (17, b'\n'),
            (63, b' '),
            (100, 0x08),
            (299, b'\n'),
        ] {
            hay[pos] = c;
            for start in [0, 1, 5, 40, 290] {
                for end in [start, start + 1, start + 9, start + 16, start + 33, 300] {
                    let h = &hay[start..end.min(300)];
                    assert_eq!(find(h, b"\t\x08\n"), naive(h, b"\t\x08\n"));
                    assert_eq!(find(h, b" \t\x08\n"), naive(h, b" \t\x08\n"));
                    assert_eq!(find(h, b"\n"), naive(h, b"\n"));
                }
            }
            hay[pos] = b'x';
        }
        for a in 0..=255u8 {
            let mut hay = vec![a.wrapping_add(1); 40];
            hay[21] = a;
            hay[33] = a;
            assert_eq!(find(&hay, &[a]), Some(21));
            assert_eq!(find(&hay[..21], &[a]), None);
        }
    }

    #[test]
    fn swar_set_mask() {
        let set = *b" \t\x08\n";
        for c in 0..=255u8 {
            for k in 0..8 {
                let mut word = [b'x'; 8];
                word[k] = c;
                let m = swar_mask(u64::from_le_bytes(word), set);
                let expected = set.contains(&c).then_some(k);
                assert_eq!(
                    (m != 0).then(|| (m.trailing_zeros() / 8) as usize),
                    expected
                );
            }
        }
        // 複数あれば最初の位置
        let m = swar_mask(u64::from_le_bytes(*b"ab\n\x08 \tcd"), set);
        assert_eq!(m.trailing_zeros() / 8, 2);
    }

    #[test]
    fn swar_zero_bytes() {
        for c in 0..=255u8 {
            for k in 0..8 {
                let mut word = [c.wrapping_add(1); 8];
                word[k] = c;
                let m = zero_bytes(u64::from_le_bytes(word) ^ (LO * u64::from(c)));
                assert_eq!(m.trailing_zeros() / 8, k as u32);
            }
        }
    }
}
