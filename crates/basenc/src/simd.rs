//! base64 の符号化の SIMD 版 (x86 / x86-64 の SSSE3。実行時に使えるか確かめる)。
//!
//! W. Muła と D. Lemire の方法 ("Faster Base64 Encoding and Decoding using AVX2
//! Instructions", 2018) の SSSE3 版。12 バイトを `pshufb` で 3 バイトずつ 4 バイトに並べ替え、
//! 乗算のシフトで 6 ビットずつの値にし、値の範囲ごとの差分を `pshufb` の表で引いて
//! ASCII にする。

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
// Rust 1.87 以降は `target_feature` の関数内で intrinsics を unsafe ブロック無しで呼べるが、
// MSRV (1.85) では必要になる。ツールチェーンにより lint が出たり出なかったりするため
// `expect` ではなく `allow` にする
#[allow(
    unused_unsafe,
    reason = "MSRV 1.85 では intrinsics の呼び出しに unsafe が必要"
)]
mod imp {
    #[cfg(target_arch = "x86")]
    use std::arch::x86 as arch;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64 as arch;

    use arch::{
        __m128i, _mm_add_epi8, _mm_and_si128, _mm_cmpgt_epi8, _mm_loadu_si128, _mm_mulhi_epu16,
        _mm_mullo_epi16, _mm_or_si128, _mm_set1_epi32, _mm_set1_epi8, _mm_setr_epi8,
        _mm_shuffle_epi8, _mm_storeu_si128, _mm_subs_epu8,
    };

    /// SSSE3 が使えるか (`is_x86_feature_detected!` は結果をキャッシュする)。
    ///
    /// 初回の判定は std_detect が `cpuid` を 8 回実行する。VM (Firecracker など) では `cpuid` が
    /// 1 回 5〜10 µs かかり、短い入力では処理の全体より高くつく。そのため、呼び出し側は
    /// SIMD のループが 1 回も回らない入力 (下の各関数のループの条件と同じ条件で判定する) では
    /// これを呼ばずに 0 を返し、判定を SIMD の経路を実際に使うときまで遅らせる。
    fn has_ssse3() -> bool {
        std::arch::is_x86_feature_detected!("ssse3")
    }

    /// `input` の先頭から 12 バイトずつ符号化して `out` に 16 文字ずつ書く。
    /// 符号化した入力のバイト数 (12 の倍数) を返す。SSSE3 が使えなければ 0。
    ///
    /// `url` なら base64url の文字 (`-` と `_`) を使う。読み込みは 16 バイト単位のため、
    /// 入力の最後の 4 バイト未満は扱わない (呼び出し側で通常の方法で符号化する)。
    pub fn encode_base64(input: &[u8], out: &mut [u8], url: bool) -> usize {
        // 1 ブロック (16 バイトの読み込み・書き込み) も処理できなければ、SIMD のループは
        // 回らず結果は 0 なので、CPU の機能を判定しない (`encode_base64_ssse3` の条件と同じ)
        if input.len() < 16 || out.len() < 16 || !has_ssse3() {
            return 0;
        }
        // SAFETY: SSSE3 が使えることを実行時に確かめている。
        unsafe { encode_base64_ssse3(input, out, url) }
    }

    /// `width` 文字 (4 の倍数) の行を、行ごとに改行を付けて `out` に書く。
    /// 符号化した入力のバイト数と書いたバイト数を返す。SSSE3 が使えなければ `(0, 0)`。
    ///
    /// 行の最後の 12 バイト未満も 12 バイトとして符号化し (余分な文字は改行と次の行で
    /// 上書きする)、1 行を 16 文字単位の書き込みだけで作る。そのため、入力は行の後ろに
    /// 最大 15 バイト、出力は行の後ろに最大 16 バイトの余裕がある行だけを処理する。
    pub fn encode_base64_lines(
        input: &[u8],
        out: &mut [u8],
        width: usize,
        url: bool,
    ) -> (usize, usize) {
        debug_assert!(width % 4 == 0 && width > 0);
        let Some(layout) = LineLayout::new(width) else {
            return (0, 0);
        };
        // 1 行も処理できなければ (既定の -w 76 では入力 64 バイト未満)、SIMD のループは
        // 回らず結果は `(0, 0)` なので、CPU の機能を判定しない
        // (`encode_base64_lines_ssse3` のループの条件と同じ)
        if layout.need_in > input.len() || layout.need_out >= out.len() || !has_ssse3() {
            return (0, 0);
        }
        // SAFETY: SSSE3 が使えることを実行時に確かめている。
        unsafe { encode_base64_lines_ssse3(input, out, layout, url) }
    }

    /// `width` 文字の行を SIMD で作るときの大きさ。
    ///
    /// `new` だけで作り、各値は `width` から計算したものなので食い違わない。
    /// `width` は 0 でない 4 の倍数で、次が成り立つ (`encode_base64_lines_ssse3` の安全性の前提)。
    /// - `need_in == blocks * 12 + 4`・`need_out == blocks * 16` (溢れない)
    /// - `line_bytes <= blocks * 12 < need_in`・`width <= need_out`
    ///   (`width == line_bytes / 3 * 4` かつ `line_bytes <= blocks * 12` より)
    #[derive(Clone, Copy)]
    struct LineLayout {
        /// 1 行の文字数 (改行を除く)
        width: usize,
        /// 1 行の入力のバイト数
        line_bytes: usize,
        /// 1 行の 12 バイト単位のブロックの数
        blocks: usize,
        /// 1 行で読むバイト数 (最後のブロックの 16 バイトの読み込みの末尾)
        need_in: usize,
        /// 1 行で SIMD で書くバイト数 (最後のブロックの 16 バイトの書き込みの末尾)
        need_out: usize,
    }

    impl LineLayout {
        /// `width` が 0 か 4 の倍数でない場合と、溢れるほど大きな幅は扱わない (`None`)。
        fn new(width: usize) -> Option<Self> {
            if width == 0 || width % 4 != 0 {
                return None;
            }
            let line_bytes = width / 4 * 3;
            let blocks = line_bytes.div_ceil(12);
            let need_in = blocks.checked_mul(12)?.checked_add(4)?;
            let need_out = blocks.checked_mul(16)?;
            Some(Self {
                width,
                line_bytes,
                blocks,
                need_in,
                need_out,
            })
        }
    }

    #[target_feature(enable = "ssse3")]
    unsafe fn encode_base64_lines_ssse3(
        input: &[u8],
        out: &mut [u8],
        layout: LineLayout,
        url: bool,
    ) -> (usize, usize) {
        let LineLayout {
            width,
            line_bytes,
            blocks,
            need_in,
            need_out,
        } = layout;
        let mut i = 0;
        let mut o = 0;
        // SAFETY: SSSE3 は呼び出し元で確かめている。
        // 不変条件: ループの各回の始めで `i <= input.len()` かつ `o <= out.len()`
        // (最初は 0。下のとおり各回の後も保たれる) なので、ループの条件の引き算は負にならない。
        // ループの中では `need_in <= input.len() - i` と `need_out < out.len() - o` が成り立つ。
        // - 読み込み: ブロック `k < blocks` の `loadu` は `input[i + k * 12..i + k * 12 + 16]` で、
        //   末尾は最大 `i + (blocks - 1) * 12 + 16 == i + need_in <= input.len()`。
        // - 書き込み: ブロック `k` の `storeu` は `out[o + k * 16..o + k * 16 + 16]` で、末尾は最大
        //   `o + blocks * 16 == o + need_out < out.len()`。
        // - 改行の `out[o + width]` は境界を確かめる添字で書く (`width <= need_out` なので範囲内)。
        // - 回の後: `i + line_bytes < i + need_in <= input.len()`、
        //   `o + width + 1 <= o + need_out + 1 <= out.len()` なので不変条件が保たれる。
        unsafe {
            let lut = shift_lut(url);
            while need_in <= input.len() - i && need_out < out.len() - o {
                for k in 0..blocks {
                    let v = _mm_loadu_si128(input.as_ptr().add(i + k * 12).cast::<__m128i>());
                    let res = encode_block(v, lut);
                    _mm_storeu_si128(out.as_mut_ptr().add(o + k * 16).cast::<__m128i>(), res);
                }
                out[o + width] = b'\n';
                i += line_bytes;
                o += width + 1;
            }
        }
        (i, o)
    }

    /// 値の範囲 (0-25, 26-51, 52-61, 62, 63) ごとに足す差分の表。
    #[target_feature(enable = "ssse3")]
    unsafe fn shift_lut(url: bool) -> __m128i {
        let (c62, c63) = if url { (b'-', b'_') } else { (b'+', b'/') };
        // SAFETY: SSSE3 は呼び出し元で確かめている。
        unsafe {
            _mm_setr_epi8(
                (b'a' as i8).wrapping_sub(26),
                (b'0' as i8).wrapping_sub(52),
                (b'0' as i8).wrapping_sub(52),
                (b'0' as i8).wrapping_sub(52),
                (b'0' as i8).wrapping_sub(52),
                (b'0' as i8).wrapping_sub(52),
                (b'0' as i8).wrapping_sub(52),
                (b'0' as i8).wrapping_sub(52),
                (b'0' as i8).wrapping_sub(52),
                (b'0' as i8).wrapping_sub(52),
                (b'0' as i8).wrapping_sub(52),
                (c62 as i8).wrapping_sub(62),
                (c63 as i8).wrapping_sub(63),
                b'A' as i8,
                0,
                0,
            )
        }
    }

    /// 16 バイトのうち先頭の 12 バイトを符号化した 16 文字。
    #[target_feature(enable = "ssse3")]
    unsafe fn encode_block(v: __m128i, lut: __m128i) -> __m128i {
        // SAFETY: SSSE3 は呼び出し元で確かめている。
        unsafe {
            let shuffle = _mm_setr_epi8(1, 0, 2, 1, 4, 3, 5, 4, 7, 6, 8, 7, 10, 9, 11, 10);
            let v = _mm_shuffle_epi8(v, shuffle);
            // 6 ビットずつの値を各バイトに取り出す
            let t0 = _mm_and_si128(v, _mm_set1_epi32(0x0fc0_fc00));
            let t1 = _mm_mulhi_epu16(t0, _mm_set1_epi32(0x0400_0040));
            let t2 = _mm_and_si128(v, _mm_set1_epi32(0x003f_03f0));
            let t3 = _mm_mullo_epi16(t2, _mm_set1_epi32(0x0100_0010));
            let idx = _mm_or_si128(t1, t3);
            // 値の範囲の番号: 0-25 は 13、26-51 は 0、52-63 は 1-12
            let mut r = _mm_subs_epu8(idx, _mm_set1_epi8(51));
            let less = _mm_cmpgt_epi8(_mm_set1_epi8(26), idx);
            r = _mm_or_si128(r, _mm_and_si128(less, _mm_set1_epi8(13)));
            _mm_add_epi8(_mm_shuffle_epi8(lut, r), idx)
        }
    }

    #[target_feature(enable = "ssse3")]
    unsafe fn encode_base64_ssse3(input: &[u8], out: &mut [u8], url: bool) -> usize {
        let mut i = 0;
        let mut o = 0;
        // SAFETY: SSSE3 は呼び出し元で確かめている。読み込みは `input[i..i + 16]`、書き込みは
        // `out[o..o + 16]` の範囲で (ループの条件で確かめる)、境界の揃っていない
        // `loadu` / `storeu` を使う。
        unsafe {
            let lut = shift_lut(url);
            while i + 16 <= input.len() && o + 16 <= out.len() {
                let v = _mm_loadu_si128(input.as_ptr().add(i).cast::<__m128i>());
                _mm_storeu_si128(
                    out.as_mut_ptr().add(o).cast::<__m128i>(),
                    encode_block(v, lut),
                );
                i += 12;
                o += 16;
            }
        }
        i
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
pub use imp::{encode_base64, encode_base64_lines};

/// SIMD が使えない環境では何もしない。
#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
pub fn encode_base64(_input: &[u8], _out: &mut [u8], _url: bool) -> usize {
    0
}

/// SIMD が使えない環境では何もしない。
#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
pub fn encode_base64_lines(
    _input: &[u8],
    _out: &mut [u8],
    _width: usize,
    _url: bool,
) -> (usize, usize) {
    (0, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 ブロック・1 行に満たない入力では SIMD の経路を使わない (CPU の機能を判定しない)。
    #[test]
    fn short_input_does_nothing() {
        let input = [0u8; 64];
        let mut out = [0u8; 128];
        for n in 0..16 {
            assert_eq!(encode_base64(&input[..n], &mut out, false), 0);
        }
        assert_eq!(encode_base64(&input, &mut out[..15], false), 0);
        // -w 76 は 1 行に 57 バイトを使い、64 バイト (5 ブロック + 4) を読む
        assert_eq!(
            encode_base64_lines(&input[..63], &mut out, 76, false),
            (0, 0)
        );
        assert_eq!(
            encode_base64_lines(&input, &mut out[..80], 76, false),
            (0, 0)
        );
    }

    /// 境界のちょうどの長さでは SIMD の経路に入る (SSSE3 がある環境だけ確かめる)。
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    #[test]
    fn exact_boundary_uses_simd() {
        if !std::arch::is_x86_feature_detected!("ssse3") {
            return;
        }
        let input = [0u8; 64];
        let mut out = [0u8; 128];
        // 16 バイトを読み 16 文字を書く 1 ブロックで、12 バイトを符号化する
        assert_eq!(encode_base64(&input[..16], &mut out[..16], false), 12);
        // -w 76: 64 バイトを読み、行の 76 文字と改行を書く (出力は 80 バイト + 1 が必要)
        assert_eq!(
            encode_base64_lines(&input, &mut out[..81], 76, false),
            (57, 77)
        );
        assert_eq!(&out[..76], [b'A'; 76].as_slice());
        assert_eq!(out[76], b'\n');
    }

    #[test]
    fn huge_width_does_nothing() {
        let input = [0u8; 64];
        let mut out = [0u8; 128];
        for width in [usize::MAX - 3, usize::MAX / 16 * 4, usize::MAX / 12 * 4] {
            assert_eq!(encode_base64_lines(&input, &mut out, width, false), (0, 0));
        }
    }
}
