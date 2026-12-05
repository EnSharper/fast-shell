//! バイトの探索 (`memchr` 相当、桁の数え方が特別なバイトの探索)。
//!
//! 16 バイトずつ SIMD (x86 / x86-64 は SSE2、AArch64 は NEON) で比較し、該当する位置の
//! ビットマスクの最下位のビットから位置を求める。SIMD が無い環境では 8 バイトずつ SWAR で調べる。
//! 探す範囲の後ろもバッファの中なら読み込みはブロック単位のまま行い (結果には含めない)、
//! 行が短い場合でも 1 バイトずつは調べない。バッファの末尾だけは該当しないバイトで埋めて調べる。
//! paste の `scan` に [`find_special`] を加えたもの (共通化の候補)。

/// 一度に調べるバイト数。
#[cfg(any(
    all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse2"
    ),
    all(target_arch = "aarch64", target_feature = "neon")
))]
const CHUNK: usize = 16;
#[cfg(not(any(
    all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse2"
    ),
    all(target_arch = "aarch64", target_feature = "neon")
)))]
const CHUNK: usize = 8;

/// マスクの 1 バイトあたりのビット数。
#[cfg(all(
    any(target_arch = "x86", target_arch = "x86_64"),
    target_feature = "sse2"
))]
const STRIDE: u32 = 1;
#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
const STRIDE: u32 = 4;
#[cfg(not(any(
    all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse2"
    ),
    all(target_arch = "aarch64", target_feature = "neon")
)))]
const STRIDE: u32 = 8;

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

/// 16 バイトのうち `eq` が真の位置のビット (SSE2 の比較結果の `movemask`)。
#[cfg(all(
    any(target_arch = "x86", target_arch = "x86_64"),
    target_feature = "sse2"
))]
#[inline(always)]
fn simd_mask<F>(chunk: &[u8; CHUNK], eq: F) -> u64
where
    F: Fn(arch::__m128i) -> arch::__m128i,
{
    // SAFETY: SSE2 は target_feature で有効なことをコンパイル時に確認している。
    // 読み込みは `chunk` (16 バイト) の範囲で、境界の揃っていない読み込みの `loadu` を使う。
    unsafe {
        let v = arch::_mm_loadu_si128(chunk.as_ptr().cast::<arch::__m128i>());
        u64::from(arch::_mm_movemask_epi8(eq(v)) as u16)
    }
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
use std::arch::aarch64 as arch;
#[cfg(all(target_arch = "x86", target_feature = "sse2"))]
use std::arch::x86 as arch;
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
use std::arch::x86_64 as arch;

/// 16 バイトのうち `eq` が真の位置に 4 ビットずつ立てる (NEON。16 ビットの各要素を
/// 4 ビット右シフトして 8 ビットに詰めると、1 バイトの比較結果が 4 ビットになる)。
#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[inline(always)]
fn simd_mask<F>(chunk: &[u8; CHUNK], eq: F) -> u64
where
    F: Fn(arch::uint8x16_t) -> arch::uint8x16_t,
{
    // SAFETY: NEON は target_feature で有効なことをコンパイル時に確認している。
    // 読み込みは `chunk` (16 バイト) の範囲。
    unsafe {
        let v = arch::vld1q_u8(chunk.as_ptr());
        let nibbles = arch::vshrn_n_u16(arch::vreinterpretq_u16_u8(eq(v)), 4);
        arch::vget_lane_u64(arch::vreinterpret_u64_u8(nibbles), 0)
    }
}

/// `CHUNK` バイトのうち `a` の位置に、1 バイトあたり `STRIDE` ビットの範囲でビットを立てる
/// (最下位の立ったビットが最初の位置を正しく表す)。
#[inline(always)]
fn eq_mask(chunk: &[u8; CHUNK], a: u8) -> u64 {
    #[cfg(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse2"
    ))]
    {
        // SAFETY: SSE2 は target_feature で有効なことをコンパイル時に確認している。
        simd_mask(chunk, |v| unsafe {
            arch::_mm_cmpeq_epi8(v, arch::_mm_set1_epi8(a as i8))
        })
    }
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    {
        // SAFETY: NEON は target_feature で有効なことをコンパイル時に確認している。
        simd_mask(chunk, |v| unsafe { arch::vceqq_u8(v, arch::vdupq_n_u8(a)) })
    }
    #[cfg(not(any(
        all(
            any(target_arch = "x86", target_arch = "x86_64"),
            target_feature = "sse2"
        ),
        all(target_arch = "aarch64", target_feature = "neon")
    )))]
    {
        zero_bytes(u64::from_le_bytes(*chunk) ^ (LO * u64::from(a)))
    }
}

/// `buf[start..start + len]` の中で `mask` が示す最初の位置 (`start` からの距離)。
/// `pad` は `mask` で該当しないバイト (バッファの末尾を埋める)。
#[inline(always)]
fn scan<F: Fn(&[u8; CHUNK]) -> u64>(
    buf: &[u8],
    start: usize,
    len: usize,
    pad: u8,
    mask: F,
) -> Option<usize> {
    let stop = start + len;
    let mut i = start;
    while i < stop {
        let m = match buf.get(i..i + CHUNK) {
            Some(chunk) => mask(chunk.try_into().expect("CHUNK バイト")),
            None => {
                let mut chunk = [pad; CHUNK];
                chunk[..buf.len() - i].copy_from_slice(&buf[i..]);
                mask(&chunk)
            }
        };
        let valid = stop - i;
        let m = if valid < CHUNK {
            m & ((1u64 << (valid as u32 * STRIDE)) - 1)
        } else {
            m
        };
        if m != 0 {
            return Some(i - start + (m.trailing_zeros() / STRIDE) as usize);
        }
        i += CHUNK;
    }
    None
}

/// `buf[start..start + len]` の中で最初の `a` の位置 (`start` からの距離)。
/// `buf` の `start + len` より後ろも読むことがある (結果には含めない)。
#[inline]
pub fn find_in(a: u8, buf: &[u8], start: usize, len: usize) -> Option<usize> {
    scan(buf, start, len, a.wrapping_add(1), |c| eq_mask(c, a))
}

/// `hay` の中で最初の `a` の位置 (テスト用)。
#[cfg(test)]
fn find(a: u8, hay: &[u8]) -> Option<usize> {
    find_in(a, hay, 0, hay.len())
}

/// 桁の数え方が特別なバイト (`\b` `\t` `\n` `\r`) の位置のビット (`eq_mask` と同じ形)。
#[inline(always)]
fn special_mask(chunk: &[u8; CHUNK]) -> u64 {
    #[cfg(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse2"
    ))]
    {
        use arch::{_mm_cmpeq_epi8 as eq, _mm_or_si128 as or, _mm_set1_epi8 as splat};
        // SAFETY: SSE2 は target_feature で有効なことをコンパイル時に確認している。
        simd_mask(chunk, |v| unsafe {
            or(
                or(eq(v, splat(0x08)), eq(v, splat(0x09))),
                or(eq(v, splat(0x0a)), eq(v, splat(0x0d))),
            )
        })
    }
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    {
        use arch::{vceqq_u8 as eq, vdupq_n_u8 as splat, vorrq_u8 as or};
        // SAFETY: NEON は target_feature で有効なことをコンパイル時に確認している。
        simd_mask(chunk, |v| unsafe {
            or(
                or(eq(v, splat(0x08)), eq(v, splat(0x09))),
                or(eq(v, splat(0x0a)), eq(v, splat(0x0d))),
            )
        })
    }
    #[cfg(not(any(
        all(
            any(target_arch = "x86", target_arch = "x86_64"),
            target_feature = "sse2"
        ),
        all(target_arch = "aarch64", target_feature = "neon")
    )))]
    {
        swar_special_mask(u64::from_le_bytes(*chunk))
    }
}

/// 8 バイトのうち桁の数え方が特別なバイトの最上位ビットを立てる (最下位の立ったビットは正確)。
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
fn swar_special_mask(word: u64) -> u64 {
    zero_bytes(word ^ (LO * 0x08))
        | zero_bytes(word ^ (LO * 0x09))
        | zero_bytes(word ^ (LO * 0x0a))
        | zero_bytes(word ^ (LO * 0x0d))
}

/// `buf[start..start + len]` の中で最初の桁の数え方が特別なバイトの位置 (`start` からの距離)。
/// `buf` の `start + len` より後ろも読むことがある (結果には含めない)。
#[inline]
pub fn find_special(buf: &[u8], start: usize, len: usize) -> Option<usize> {
    scan(buf, start, len, b' ', special_mask)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_matches_naive_search() {
        let mut hay = vec![b'x'; 300];
        assert_eq!(find(b'\n', &hay), None);
        assert_eq!(find(b'\n', b""), None);
        for pos in [
            0, 1, 7, 8, 15, 16, 17, 31, 32, 33, 63, 64, 100, 200, 255, 299,
        ] {
            hay[pos] = b'\n';
            for start in [0, 1, 5, 40, 290] {
                let expected = hay[start..].iter().position(|&c| c == b'\n');
                assert_eq!(find(b'\n', &hay[start..]), expected, "{pos} {start}");
                for len in [0, 1, 3, 9, 15, 16, 17, 40] {
                    let len = len.min(300 - start);
                    let expected = hay[start..start + len].iter().position(|&c| c == b'\n');
                    assert_eq!(
                        find_in(b'\n', &hay, start, len),
                        expected,
                        "{pos} {start} {len}"
                    );
                }
            }
            hay[pos] = b'x';
        }
        // 0x80 以上のバイトや NUL の探索
        assert_eq!(find(0, b"ab\0c"), Some(2));
        assert_eq!(find(0xff, b"\x7f\xfe\x00\xff"), Some(3));
        assert_eq!(find(b'a', b"\x01\x80\x81\xffa"), Some(4));
        for a in 0..=255u8 {
            let mut hay = vec![a.wrapping_add(1); 40];
            hay[21] = a;
            hay[33] = a;
            assert_eq!(find(a, &hay), Some(21));
            assert_eq!(find(a, &hay[..21]), None);
        }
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

    /// 桁の数え方が特別なバイト (`\b` `\t` `\n` `\r`) か。
    fn is_special(c: u8) -> bool {
        matches!(c, 0x08 | b'\t' | b'\n' | b'\r')
    }

    #[test]
    fn special_bytes() {
        let specials: Vec<u8> = (0..=255u8).filter(|&c| is_special(c)).collect();
        assert_eq!(specials, [0x08, b'\t', b'\n', b'\r']);
        let mut hay = vec![b'x'; 200];
        assert_eq!(find_special(&hay, 0, 200), None);
        for (pos, c) in [
            (0, b'\t'),
            (63, 0x08),
            (64, b'\r'),
            (130, b'\n'),
            (199, b'\t'),
        ] {
            hay[pos] = c;
            for start in [0, 1, 5, 70, 150] {
                for len in [0, 1, 10, 63, 64, 65, 129] {
                    let len = len.min(200 - start);
                    let expected = hay[start..start + len].iter().position(|&c| is_special(c));
                    assert_eq!(
                        find_special(&hay, start, len),
                        expected,
                        "{pos} {start} {len}"
                    );
                }
            }
            hay[pos] = b'x';
        }
        assert_eq!(find_special(b"\x0b\x0c\x07\x0e\x88", 0, 5), None);
        // SWAR 版 (SIMD が無い環境で使う)
        for c in 0..=255u8 {
            for k in 0..8 {
                let mut word = [b'x'; 8];
                word[k] = c;
                let m = swar_special_mask(u64::from_le_bytes(word));
                let expected = is_special(c).then_some(k);
                assert_eq!(
                    (m != 0).then(|| (m.trailing_zeros() / 8) as usize),
                    expected
                );
            }
        }
    }

    #[test]
    fn matches_naive_search() {
        let mut hay = vec![b'x'; 300];
        assert_eq!(find(b'\n', &hay), None);
        assert_eq!(find(b'\n', b""), None);
        for pos in [0, 1, 7, 8, 31, 32, 33, 63, 64, 100, 200, 255, 299] {
            hay[pos] = b'\n';
            for start in [0, 1, 5, 40] {
                let expected = hay[start..].iter().position(|&c| c == b'\n');
                assert_eq!(find(b'\n', &hay[start..]), expected, "{pos} {start}");
            }
            hay[pos] = b'x';
        }
        // 0x80 以上のバイトや NUL の探索
        assert_eq!(find(0, b"ab\0c"), Some(2));
        assert_eq!(find(0xff, b"\x7f\xfe\x00\xff"), Some(3));
        assert_eq!(find(b'a', b"\x01\x80\x81\xffa"), Some(4));
    }
}
