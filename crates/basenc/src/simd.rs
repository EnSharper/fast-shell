//! base64・base32 の符号化の SIMD 版 (x86 / x86-64 の SSSE3 と AVX2。実行時に使えるか確かめる)。
//!
//! base64 は W. Muła と D. Lemire の方法 ("Faster Base64 Encoding and Decoding using AVX2
//! Instructions", 2018)。12 バイトを `pshufb` で 3 バイトずつ 4 バイトに並べ替え、
//! 乗算のシフトで 6 ビットずつの値にし、値の範囲ごとの差分を `pshufb` の表で引いて
//! ASCII にする。AVX2 が使えれば、この 12 バイトの塊を 2 つずつまとめて処理する。
//!
//! base32 (AVX2 だけ) は同じ考え方で、5 バイトを 10 ビットずつ (2 文字分) 4 つの 16 ビットの値に
//! 並べ替え、乗算のシフトで 5 ビットずつの値にする。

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
        __m128i, __m256i, _mm256_add_epi8, _mm256_and_si256, _mm256_broadcastsi128_si256,
        _mm256_castsi128_si256, _mm256_cmpgt_epi8, _mm256_inserti128_si256, _mm256_mulhi_epu16,
        _mm256_mullo_epi16, _mm256_or_si256, _mm256_set1_epi32, _mm256_set1_epi64x,
        _mm256_set1_epi8, _mm256_shuffle_epi8, _mm256_storeu_si256, _mm256_subs_epu8, _mm_add_epi8,
        _mm_and_si128, _mm_cmpgt_epi8, _mm_loadu_si128, _mm_mulhi_epu16, _mm_mullo_epi16,
        _mm_or_si128, _mm_set1_epi32, _mm_set1_epi8, _mm_setr_epi8, _mm_shuffle_epi8,
        _mm_storeu_si128, _mm_subs_epu8,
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

    /// AVX2 が使えるか ([`has_ssse3`] と同じ注意が当てはまる)。
    fn has_avx2() -> bool {
        std::arch::is_x86_feature_detected!("avx2")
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
        let done = if has_avx2() {
            // SAFETY: AVX2 が使えることを実行時に確かめている。
            unsafe { encode_base64_avx2(input, out, url) }
        } else {
            0
        };
        // AVX2 で余った 1 ブロックか、AVX2 が使えない場合の全体
        // SAFETY: SSSE3 が使えることを実行時に確かめている。
        done + unsafe { encode_base64_ssse3(&input[done..], &mut out[done / 3 * 4..], url) }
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
        if has_avx2() {
            // SAFETY: AVX2 が使えることを実行時に確かめている。
            unsafe { encode_base64_lines_avx2(input, out, layout, url) }
        } else {
            // SAFETY: SSSE3 が使えることを実行時に確かめている。
            unsafe { encode_base64_lines_ssse3(input, out, layout, url) }
        }
    }

    /// AVX2 が使えるかを調べる、base32 の入力の長さ (バイト数)。
    ///
    /// 表引きでも 1 MiB あたり 1 ms ほどなので、これより短い入力では判定 ([`has_ssse3`] を参照) の
    /// ほうが高くつく。
    const BASE32_THRESHOLD: usize = 128 << 10;

    /// 長さ `len` の入力の base32 の符号化に [`encode_base32`] が働くか。
    pub fn use_base32(len: usize) -> bool {
        len >= BASE32_THRESHOLD && has_avx2()
    }

    /// `input` の先頭から 20 バイトずつ符号化して `out` に 32 文字ずつ書く。
    /// 符号化した入力のバイト数 (20 の倍数) を返す。AVX2 が使えないか、入力が短ければ 0
    /// ([`use_base32`])。
    ///
    /// `hex` なら base32hex の文字を使う。
    pub fn encode_base32(input: &[u8], out: &mut [u8], hex: bool) -> usize {
        if !use_base32(input.len()) {
            return 0;
        }
        // SAFETY: AVX2 が使えることを実行時に確かめている。
        unsafe { encode_base32_avx2(input, out, hex) }
    }

    /// `width` 文字の行を SIMD で作るときの大きさ。
    ///
    /// `new` だけで作り、各値は `width` から計算したものなので食い違わない。
    /// `width` は 0 でない 4 の倍数で、次が成り立つ (`encode_base64_lines_*` の安全性の前提)。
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

    /// [`encode_base64_lines_ssse3`] と同じ処理を、2 ブロックずつまとめて行う。
    ///
    /// # Safety
    ///
    /// AVX2 が使える CPU でだけ呼べる。
    #[target_feature(enable = "avx2")]
    unsafe fn encode_base64_lines_avx2(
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
        let paired = blocks - blocks % 2;
        let mut i = 0;
        let mut o = 0;
        // SAFETY: AVX2 (と、それに含まれる SSSE3) は呼び出し元で確かめている。
        // ブロック `k` と `k + 1` をまとめた読み込みは `input[i + k * 12..i + (k + 1) * 12 + 16]`、
        // 書き込みは `out[o + k * 16..o + (k + 2) * 16]` で、1 ブロックずつの場合に読み書きする範囲と
        // 同じ。ループの条件も同じなので、`encode_base64_lines_ssse3` の説明がそのまま当てはまる。
        unsafe {
            let lut = shift_lut(url);
            let lut2 = _mm256_broadcastsi128_si256(lut);
            while need_in <= input.len() - i && need_out < out.len() - o {
                for k in (0..paired).step_by(2) {
                    let res = encode_2_blocks(input.as_ptr().add(i + k * 12), lut2);
                    _mm256_storeu_si256(out.as_mut_ptr().add(o + k * 16).cast::<__m256i>(), res);
                }
                if paired < blocks {
                    let src = input.as_ptr().add(i + paired * 12).cast::<__m128i>();
                    let dst = out.as_mut_ptr().add(o + paired * 16).cast::<__m128i>();
                    _mm_storeu_si128(dst, encode_block(_mm_loadu_si128(src), lut));
                }
                out[o + width] = b'\n';
                i += line_bytes;
                o += width + 1;
            }
        }
        (i, o)
    }

    /// `p` から 24 バイトを符号化した 32 文字 ([`encode_block`] を 2 つ並べたもの)。
    ///
    /// # Safety
    ///
    /// AVX2 が使える CPU でだけ呼べる。`p` から 28 バイトを読めること。
    #[target_feature(enable = "avx2")]
    #[inline]
    unsafe fn encode_2_blocks(p: *const u8, lut: __m256i) -> __m256i {
        // SAFETY: AVX2 と、読み込む範囲 `p[..16]`・`p[12..28]` は呼び出し側が保証する。
        unsafe {
            let v = load_pair(p, 12);
            let shuffle = _mm256_broadcastsi128_si256(_mm_setr_epi8(
                1, 0, 2, 1, 4, 3, 5, 4, 7, 6, 8, 7, 10, 9, 11, 10,
            ));
            let v = _mm256_shuffle_epi8(v, shuffle);
            let t0 = _mm256_and_si256(v, _mm256_set1_epi32(0x0fc0_fc00));
            let t1 = _mm256_mulhi_epu16(t0, _mm256_set1_epi32(0x0400_0040));
            let t2 = _mm256_and_si256(v, _mm256_set1_epi32(0x003f_03f0));
            let t3 = _mm256_mullo_epi16(t2, _mm256_set1_epi32(0x0100_0010));
            let idx = _mm256_or_si256(t1, t3);
            let r = _mm256_subs_epu8(idx, _mm256_set1_epi8(51));
            let less = _mm256_cmpgt_epi8(_mm256_set1_epi8(26), idx);
            let r = _mm256_or_si256(r, _mm256_and_si256(less, _mm256_set1_epi8(13)));
            _mm256_add_epi8(_mm256_shuffle_epi8(lut, r), idx)
        }
    }

    /// `p[..16]` を下位、`p[second..second + 16]` を上位に読み込む。
    ///
    /// # Safety
    ///
    /// AVX2 が使える CPU でだけ呼べる。`p` から `second + 16` バイトを読めること。
    #[target_feature(enable = "avx2")]
    #[inline]
    unsafe fn load_pair(p: *const u8, second: usize) -> __m256i {
        // SAFETY: AVX2 と読み込む範囲は呼び出し側が保証する。
        unsafe {
            _mm256_inserti128_si256::<1>(
                _mm256_castsi128_si256(_mm_loadu_si128(p.cast::<__m128i>())),
                _mm_loadu_si128(p.add(second).cast::<__m128i>()),
            )
        }
    }

    /// 24 バイトずつ符号化する。符号化した入力のバイト数 (24 の倍数) を返す。
    ///
    /// # Safety
    ///
    /// AVX2 が使える CPU でだけ呼べる。
    #[target_feature(enable = "avx2")]
    unsafe fn encode_base64_avx2(input: &[u8], out: &mut [u8], url: bool) -> usize {
        let mut i = 0;
        let mut o = 0;
        // SAFETY: AVX2 は呼び出し元で確かめている。読み込みは `input[i..i + 28]`、書き込みは
        // `out[o..o + 32]` の範囲で、ループの条件で確かめる。
        unsafe {
            let lut = _mm256_broadcastsi128_si256(shift_lut(url));
            while i + 28 <= input.len() && o + 32 <= out.len() {
                let res = encode_2_blocks(input.as_ptr().add(i), lut);
                _mm256_storeu_si256(out.as_mut_ptr().add(o).cast::<__m256i>(), res);
                i += 24;
                o += 32;
            }
        }
        i
    }

    /// # Safety
    ///
    /// AVX2 が使える CPU でだけ呼べる。
    #[target_feature(enable = "avx2")]
    unsafe fn encode_base32_avx2(input: &[u8], out: &mut [u8], hex: bool) -> usize {
        // 値 0..split は first から、split..32 は second から始まる文字
        let (first, split, second) = if hex {
            (b'0', 10, b'A')
        } else {
            (b'A', 26, b'2')
        };
        // 2 文字分の 10 ビットは、`shuffle` で上位のバイトを先にした 16 ビットの値の、上から
        // 0・2・4・6 ビット目から始まる。`k` 番目の値で、上の 5 ビットを下位のバイトへ、下の 5 ビットを
        // 上位のバイトへ動かす乗数
        let lanes = |f: fn(u32) -> u16| {
            (0..4).fold(0u64, |acc, k| acc | u64::from(f(2 * k)) << (16 * k)) as i64
        };
        let mut i = 0;
        let mut o = 0;
        // SAFETY: AVX2 は呼び出し元で確かめている。読み込みは `input[i..i + 26]`、書き込みは
        // `out[o..o + 32]` の範囲で、ループの条件で確かめる。
        unsafe {
            let shuffle = _mm256_broadcastsi128_si256(_mm_setr_epi8(
                1, 0, 2, 1, 3, 2, 4, 3, 6, 5, 7, 6, 8, 7, 9, 8,
            ));
            let upper_mask = _mm256_set1_epi64x(lanes(|at| 0xf800 >> at));
            let upper_mul = _mm256_set1_epi64x(lanes(|at| 1 << (5 + at)));
            let lower_mask = _mm256_set1_epi64x(lanes(|at| 0x07c0 >> at));
            let lower_mul = _mm256_set1_epi64x(lanes(|at| 1 << (2 + at)));
            let base = _mm256_set1_epi8(first as i8);
            let limit = _mm256_set1_epi8(split as i8 - 1);
            let delta = _mm256_set1_epi8(second.wrapping_sub(first + split) as i8);
            while i + 26 <= input.len() && o + 32 <= out.len() {
                let v = _mm256_shuffle_epi8(load_pair(input.as_ptr().add(i), 10), shuffle);
                // mulhi は 16 - (5 + at) ビットの右シフト、mullo は 2 + at ビットの左シフトになる
                let upper = _mm256_mulhi_epu16(_mm256_and_si256(v, upper_mask), upper_mul);
                let lower = _mm256_mullo_epi16(_mm256_and_si256(v, lower_mask), lower_mul);
                let idx = _mm256_or_si256(upper, lower);
                let shift = _mm256_and_si256(_mm256_cmpgt_epi8(idx, limit), delta);
                let res = _mm256_add_epi8(_mm256_add_epi8(idx, base), shift);
                _mm256_storeu_si256(out.as_mut_ptr().add(o).cast::<__m256i>(), res);
                i += 20;
                o += 32;
            }
        }
        i
    }

    /// CPU の機能ごとの版を直接呼んで確かめる (公開の関数は使える最も速い版だけを使うため)。
    #[cfg(test)]
    mod tests {
        use super::super::tests::supported;
        use super::*;

        fn data() -> Vec<u8> {
            // すべての 5・6 ビットの値がどの位置にも現れるように、周期の長い列にする
            (0..2000u32)
                .map(|i| (i.wrapping_mul(0x9e37_79b1) >> 23) as u8)
                .collect()
        }

        /// 1 文字ずつ符号化する素朴な実装 (`input` は組の倍数の長さ)。
        fn naive(input: &[u8], alphabet: &[u8], bits: usize) -> Vec<u8> {
            let bit = |i: usize| usize::from(input[i / 8] >> (7 - i % 8) & 1);
            (0..input.len() * 8 / bits)
                .map(|k| alphabet[(0..bits).fold(0, |v, j| v << 1 | bit(k * bits + j))])
                .collect()
        }

        fn base64_alphabet(url: bool) -> Vec<u8> {
            let last: [u8; 2] = if url { *b"-_" } else { *b"+/" };
            (b'A'..=b'Z')
                .chain(b'a'..=b'z')
                .chain(b'0'..=b'9')
                .chain(last)
                .collect()
        }

        #[test]
        fn base64_versions_match_naive() {
            let data = data();
            let ssse3 = supported("SSSE3", has_ssse3());
            let avx2 = supported("AVX2", has_avx2());
            for url in [false, true] {
                let alphabet = base64_alphabet(url);
                for len in (0..200).chain([1999, 2000]) {
                    let input = &data[data.len() - len..];
                    for out_len in [len.div_ceil(3) * 4, len] {
                        let mut out = vec![0; out_len];
                        let verify = |step: usize, used: usize, out: &[u8]| {
                            assert_eq!(used % step, 0);
                            let expected = naive(&input[..used], &alphabet, 6);
                            assert_eq!(out[..used / 3 * 4], expected, "{url} {len} {out_len}");
                        };
                        if ssse3 {
                            // SAFETY: SSSE3 が使えることを確かめている。
                            let used = unsafe { encode_base64_ssse3(input, &mut out, url) };
                            verify(12, used, &out);
                        }
                        out.fill(0);
                        if avx2 {
                            // SAFETY: AVX2 が使えることを確かめている。
                            let used = unsafe { encode_base64_avx2(input, &mut out, url) };
                            verify(24, used, &out);
                        }
                    }
                }
            }
        }

        #[test]
        fn base64_line_versions_match_naive() {
            let data = data();
            let ssse3 = supported("SSSE3", has_ssse3());
            let avx2 = supported("AVX2", has_avx2());
            for url in [false, true] {
                let alphabet = base64_alphabet(url);
                for width in (4..=200).step_by(4) {
                    let layout = LineLayout::new(width).unwrap();
                    for len in [layout.need_in - 1, layout.need_in, 700, 2000] {
                        let input = &data[data.len() - len..];
                        let mut expected = Vec::new();
                        for line in naive(&input[..len / 3 * 3], &alphabet, 6).chunks_exact(width) {
                            expected.extend_from_slice(line);
                            expected.push(b'\n');
                        }
                        let mut results = Vec::new();
                        if ssse3 {
                            let mut out = vec![0; len * 2];
                            // SAFETY: SSSE3 が使えることを確かめている。
                            let r =
                                unsafe { encode_base64_lines_ssse3(input, &mut out, layout, url) };
                            results.push((r, out));
                        }
                        if avx2 {
                            let mut out = vec![0; len * 2];
                            // SAFETY: AVX2 が使えることを確かめている。
                            let r =
                                unsafe { encode_base64_lines_avx2(input, &mut out, layout, url) };
                            results.push((r, out));
                        }
                        for ((used, written), out) in results {
                            assert_eq!(used > 0, len >= layout.need_in, "{width} {len}");
                            assert_eq!(written, used / layout.line_bytes * (width + 1));
                            assert_eq!(out[..written], expected[..written], "{url} {width} {len}");
                        }
                    }
                }
            }
        }

        #[test]
        fn base32_avx2_matches_naive() {
            if !supported("AVX2", has_avx2()) {
                return;
            }
            let data = data();
            for hex in [false, true] {
                let alphabet: Vec<u8> = if hex {
                    (b'0'..=b'9').chain(b'A'..=b'V').collect()
                } else {
                    (b'A'..=b'Z').chain(b'2'..=b'7').collect()
                };
                for len in (0..200).chain([1999, 2000]) {
                    let input = &data[data.len() - len..];
                    for out_len in [len.div_ceil(5) * 8, len] {
                        let mut out = vec![0; out_len];
                        // SAFETY: AVX2 が使えることを確かめている。
                        let used = unsafe { encode_base32_avx2(input, &mut out, hex) };
                        assert_eq!(used % 20, 0);
                        let expected = naive(&input[..used], &alphabet, 5);
                        assert_eq!(out[..used / 5 * 8], expected, "{hex} {len} {out_len}");
                    }
                }
            }
        }

        #[test]
        fn long_base32_uses_avx2() {
            let input = vec![0xff; BASE32_THRESHOLD];
            let mut out = vec![0; BASE32_THRESHOLD * 2];
            let used = encode_base32(&input, &mut out, false);
            assert_eq!(used > 0, supported("AVX2", has_avx2()));
            assert!(out[..used / 5 * 8].iter().all(|&c| c == b'7'));
            let short = &input[..BASE32_THRESHOLD - 1];
            assert_eq!(encode_base32(short, &mut out, false), 0);
        }
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
pub use imp::{encode_base32, encode_base64, encode_base64_lines, use_base32};

/// SIMD が使えない環境では使わない。
#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
pub fn use_base32(_len: usize) -> bool {
    false
}

/// SIMD が使えない環境では何もしない。
#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
pub fn encode_base32(_input: &[u8], _out: &mut [u8], _hex: bool) -> usize {
    0
}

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

    /// `name` の機能が使えるか (`ok`) を返す。使えなければテストを省くことを表示する。
    ///
    /// 環境変数 `FSH_REQUIRE_AVX2` が `1` なら、省かずに失敗させる (CI の x86_64 のジョブで設定する。
    /// AVX2 の使える CPU では SSSE3 も使える)。
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    #[expect(
        clippy::disallowed_macros,
        reason = "テストを省いたことの表示なので、書き込みの失敗は問題にならない"
    )]
    pub(super) fn supported(name: &str, ok: bool) -> bool {
        if !ok {
            assert!(
                std::env::var_os("FSH_REQUIRE_AVX2").is_none_or(|x| x != "1"),
                "FSH_REQUIRE_AVX2=1 だが、{name} が使えない"
            );
            eprintln!("{name} が使えないため、{name} 版のテストを省く");
        }
        ok
    }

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
        if !supported("SSSE3", std::arch::is_x86_feature_detected!("ssse3")) {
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
