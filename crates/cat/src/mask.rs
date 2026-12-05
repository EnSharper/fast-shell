//! 64 バイトのブロックから、特別な処理が要るバイトの位置をビットマスクにする。
//!
//! x86 / x86-64 では SSE2、aarch64 では NEON を使う (どちらも各ターゲットの標準の命令セット)。
//! それ以外ではスカラーで求める。ビット k がブロックの k バイト目に対応する。

/// 特別な処理が要るバイトの種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// 改行だけ (`-n -b -s -E`)。
    Newline,
    /// 改行とタブ (`-T`)。
    NewlineTab,
    /// 0x20〜0x7E 以外のすべて (`-v`)。改行・タブも含む。
    NonPrintable,
}

impl Class {
    /// `b` がこの種類に当てはまるか。
    #[inline(always)]
    pub fn matches(self, b: u8) -> bool {
        match self {
            Class::Newline => b == b'\n',
            Class::NewlineTab => b == b'\n' || b == b'\t',
            Class::NonPrintable => b.wrapping_sub(0x20) >= 0x5f,
        }
    }

    /// 64 バイト以下の `block` のビットマスク。
    #[inline(always)]
    pub fn mask(self, block: &[u8]) -> u64 {
        match <&[u8; 64]>::try_from(block) {
            Ok(full) => self.mask64(full),
            Err(_) => self.mask_scalar(block),
        }
    }

    #[inline(always)]
    fn mask_scalar(self, block: &[u8]) -> u64 {
        debug_assert!(block.len() <= 64);
        block
            .iter()
            .enumerate()
            .fold(0, |m, (k, &b)| m | (u64::from(self.matches(b)) << k))
    }

    #[cfg(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse2"
    ))]
    #[inline(always)]
    fn mask64(self, block: &[u8; 64]) -> u64 {
        #[cfg(target_arch = "x86")]
        use std::arch::x86::*;
        #[cfg(target_arch = "x86_64")]
        use std::arch::x86_64::*;

        let mut mask = 0u64;
        for k in 0..4 {
            // SAFETY: SSE2 はコンパイル時に有効 (cfg で確認済み)。読み込みは `block` の
            // 範囲内 (16 * k + 16 <= 64) で、loadu は境界揃えを要求しない。
            let bits = unsafe {
                let v = _mm_loadu_si128(block.as_ptr().add(16 * k).cast());
                let hit = match self {
                    Class::Newline => _mm_cmpeq_epi8(v, _mm_set1_epi8(b'\n' as i8)),
                    Class::NewlineTab => _mm_or_si128(
                        _mm_cmpeq_epi8(v, _mm_set1_epi8(b'\n' as i8)),
                        _mm_cmpeq_epi8(v, _mm_set1_epi8(b'\t' as i8)),
                    ),
                    Class::NonPrintable => {
                        // (b - 0x20) を符号無しで 0x5F 以上か比べる (max(x, 0x5F) == x)
                        let x = _mm_sub_epi8(v, _mm_set1_epi8(0x20));
                        _mm_cmpeq_epi8(_mm_max_epu8(x, _mm_set1_epi8(0x5f)), x)
                    }
                };
                _mm_movemask_epi8(hit)
            };
            mask |= u64::from(bits as u16) << (16 * k);
        }
        mask
    }

    #[cfg(target_arch = "aarch64")]
    #[inline(always)]
    fn mask64(self, block: &[u8; 64]) -> u64 {
        use std::arch::aarch64::*;

        const BITS: [u8; 16] = [1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128];
        // SAFETY: NEON は aarch64 の標準の命令セット。読み込みはすべて `block` と `BITS` の範囲内。
        unsafe {
            let bits = vld1q_u8(BITS.as_ptr());
            let lanes = |k: usize| {
                let v = vld1q_u8(block.as_ptr().add(16 * k));
                let hit = match self {
                    Class::Newline => vceqq_u8(v, vdupq_n_u8(b'\n')),
                    Class::NewlineTab => vorrq_u8(
                        vceqq_u8(v, vdupq_n_u8(b'\n')),
                        vceqq_u8(v, vdupq_n_u8(b'\t')),
                    ),
                    Class::NonPrintable => {
                        vcgeq_u8(vsubq_u8(v, vdupq_n_u8(0x20)), vdupq_n_u8(0x5f))
                    }
                };
                // 各バイトに自分の位置のビットだけを残す
                vandq_u8(hit, bits)
            };
            // 隣り合うバイトの和を 3 段階取ると、8 バイトごとのビットが 1 バイトに集まる
            let s01 = vpaddq_u8(lanes(0), lanes(1));
            let s23 = vpaddq_u8(lanes(2), lanes(3));
            let s = vpaddq_u8(s01, s23);
            let s = vpaddq_u8(s, s);
            vgetq_lane_u64::<0>(vreinterpretq_u64_u8(s))
        }
    }

    #[cfg(not(any(
        all(
            any(target_arch = "x86", target_arch = "x86_64"),
            target_feature = "sse2"
        ),
        target_arch = "aarch64"
    )))]
    #[inline(always)]
    fn mask64(self, block: &[u8; 64]) -> u64 {
        self.mask_scalar(block)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLASSES: [Class; 3] = [Class::Newline, Class::NewlineTab, Class::NonPrintable];

    #[test]
    fn matches_definition() {
        for b in 0..=255u8 {
            assert_eq!(Class::Newline.matches(b), b == b'\n');
            assert_eq!(Class::NewlineTab.matches(b), b == b'\n' || b == b'\t');
            assert_eq!(Class::NonPrintable.matches(b), !(0x20..=0x7e).contains(&b));
        }
    }

    #[test]
    fn simd_mask_matches_scalar() {
        for class in CLASSES {
            for b in 0..=255u8 {
                for pos in [0, 1, 15, 16, 31, 32, 47, 48, 63] {
                    let mut block = [b'a'; 64];
                    block[pos] = b;
                    block[(pos + 17) % 64] = b'\n';
                    block[(pos + 33) % 64] = b'\t';
                    block[(pos + 50) % 64] = 0xff - b;
                    assert_eq!(
                        class.mask(&block),
                        class.mask_scalar(&block),
                        "{class:?} b={b} pos={pos}"
                    );
                }
            }
        }
    }

    #[test]
    fn short_block() {
        assert_eq!(Class::Newline.mask(b"a\nb\n"), 0b1010);
        assert_eq!(Class::Newline.mask(b""), 0);
    }
}
