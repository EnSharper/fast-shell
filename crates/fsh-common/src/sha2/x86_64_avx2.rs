//! SHA-512 の圧縮関数 (x86_64、AVX2・BMI1・BMI2)。
//!
//! RustCrypto の `sha2` 0.10 の AVX2 版 (MIT / Apache-2.0) を元にしている。2 ブロックずつ処理し、
//! メッセージのスケジュールは 2 ブロック分を ymm でまとめて計算し (下位 128 ビットが 1 つ目、上位が 2 つ目)、
//! ラウンドはスカラーで行う。元の版から次を変えている (合わせて約 1.11 倍になる。OpenSSL 比で 0.82 倍から 0.91 倍)。
//!
//! - BMI1・BMI2 を有効にする (ローテートが `rorx`、`!e & g` が `andn` になる)。
//! - ラウンドを展開し、状態の 8 語の入れ替えを変数名の付け替えで表す (`mov` が要らない)。
//! - Maj(a, b, c) を `((a ^ b) & (b ^ c)) ^ b` で計算し、`b ^ c` に前のラウンドの `a ^ b` を使う。
//!   Ch(e, f, g) の 2 つの項 (`e & f` と `!e & g`) はビットが重ならないので和で足す。
//! - 1 つ目のブロックの W+K は、ベクトルから取り出さずメモリから読む (下の `w0_at` を参照)。
//!
//! ベクトルの補助関数には `#[inline(always)]` を付ける。インライン化されないと AVX2 を有効にしていない
//! 関数として呼ばれ、極端に遅くなる (試作で 1/10 になった)。

use core::arch::x86_64::{
    __m128i, __m256i, _mm256_add_epi64, _mm256_alignr_epi8, _mm256_castsi256_si128,
    _mm256_extracti128_si256, _mm256_set_epi64x, _mm256_set_m128i, _mm256_shuffle_epi8,
    _mm256_slli_epi64, _mm256_srli_epi64, _mm256_xor_si256, _mm_loadu_si128, _mm_storeu_si128,
};

use super::K512;

/// `blocks` を順に処理する。
///
/// # Safety
///
/// CPU が AVX2・BMI1・BMI2 に対応していること。
#[target_feature(enable = "avx2,bmi1,bmi2")]
pub(super) unsafe fn compress512(state: &mut [u64; 8], blocks: &[[u8; 128]]) {
    let mut pairs = blocks.chunks_exact(2);
    for pair in &mut pairs {
        // SAFETY: 呼び出し側が AVX2・BMI1・BMI2 を保証する。`pair` は連続した 2 ブロック (256 バイト)。
        unsafe { compress_pair(state, pair.as_ptr().cast::<u8>()) };
    }
    if let [last] = pairs.remainder() {
        // 奇数個の端の 1 ブロックは `sha2` に任せる (1 ブロックなら同じ AVX の処理になる)。
        super::portable512(state, core::slice::from_ref(last));
    }
}

/// 1 ラウンド。`$h` に新しい `a`、`$d` に新しい `e` が入る (次のラウンドは名前を 1 つずらして呼ぶ)。
/// `$bc` は前のラウンドの `a ^ b` (このラウンドの `b ^ c`)。`$w` は W+K。
macro_rules! round {
    ($a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $f:ident, $g:ident, $h:ident, $bc:ident, $w:expr) => {{
        let s1 = $e.rotate_right(14) ^ $e.rotate_right(18) ^ $e.rotate_right(41);
        let t1 = $h
            .wrapping_add($w)
            .wrapping_add($e & $f)
            .wrapping_add(!$e & $g)
            .wrapping_add(s1);
        let ab = $a ^ $b;
        let s0 = $a.rotate_right(28) ^ $a.rotate_right(34) ^ $a.rotate_right(39);
        let maj = (ab & $bc) ^ $b;
        $bc = ab;
        $d = $d.wrapping_add(t1);
        $h = t1.wrapping_add(s0).wrapping_add(maj);
    }};
}

/// `$w[$i..$i + 8]` で 8 ラウンド (名前は一巡して元に戻る)。
macro_rules! rounds8 {
    ($a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $f:ident, $g:ident, $h:ident, $bc:ident, $w:ident, $i:expr) => {{
        round!($a, $b, $c, $d, $e, $f, $g, $h, $bc, $w[$i]);
        round!($h, $a, $b, $c, $d, $e, $f, $g, $bc, $w[$i + 1]);
        round!($g, $h, $a, $b, $c, $d, $e, $f, $bc, $w[$i + 2]);
        round!($f, $g, $h, $a, $b, $c, $d, $e, $bc, $w[$i + 3]);
        round!($e, $f, $g, $h, $a, $b, $c, $d, $bc, $w[$i + 4]);
        round!($d, $e, $f, $g, $h, $a, $b, $c, $bc, $w[$i + 5]);
        round!($c, $d, $e, $f, $g, $h, $a, $b, $bc, $w[$i + 6]);
        round!($b, $c, $d, $e, $f, $g, $h, $a, $bc, $w[$i + 7]);
    }};
}

/// `K512[i]`・`K512[i + 1]` を ymm の上下の 128 ビットに入れる。
///
/// # Safety
///
/// AVX2 に対応していること。`i + 1 < 80`。
#[inline(always)]
unsafe fn k_pair(i: usize) -> __m256i {
    debug_assert!(i + 1 < K512.len());
    // SAFETY: `i + 1 < 80` なので 16 バイトの読み込みは `K512` の中に収まる。AVX2 は呼び出し側が保証する。
    unsafe {
        let k = _mm_loadu_si128(K512.as_ptr().add(i).cast::<__m128i>());
        _mm256_set_m128i(k, k)
    }
}

/// 2 ブロック分のメッセージのスケジュールを 2 語ずつ進める。`x` は直近の 16 語 (2 語ずつ 8 個)。
/// 新しい 2 語を末尾に入れ、それに K を足したものを返す。
///
/// # Safety
///
/// AVX2 に対応していること。
#[inline(always)]
unsafe fn schedule(x: &mut [__m256i; 8], k: __m256i) -> __m256i {
    // SAFETY: レジスタ上の演算だけで、AVX2 は呼び出し側が保証する。
    unsafe {
        // w[t-15]・w[t-14]
        let w15 = _mm256_alignr_epi8(x[1], x[0], 8);
        // w[t-7]・w[t-6]
        let w7 = _mm256_alignr_epi8(x[5], x[4], 8);
        // sigma0(x) = rotr(x, 1) ^ rotr(x, 8) ^ (x >> 7)
        let s0 = _mm256_xor_si256(
            _mm256_xor_si256(
                _mm256_xor_si256(_mm256_srli_epi64(w15, 1), _mm256_slli_epi64(w15, 63)),
                _mm256_xor_si256(_mm256_srli_epi64(w15, 8), _mm256_slli_epi64(w15, 56)),
            ),
            _mm256_srli_epi64(w15, 7),
        );
        // sigma1(x) = rotr(x, 19) ^ rotr(x, 61) ^ (x >> 6) (w[t-2]・w[t-1] は x[7])
        let w2 = x[7];
        let s1 = _mm256_xor_si256(
            _mm256_xor_si256(
                _mm256_xor_si256(_mm256_srli_epi64(w2, 19), _mm256_slli_epi64(w2, 45)),
                _mm256_xor_si256(_mm256_srli_epi64(w2, 61), _mm256_slli_epi64(w2, 3)),
            ),
            _mm256_srli_epi64(w2, 6),
        );
        let new = _mm256_add_epi64(_mm256_add_epi64(x[0], w7), _mm256_add_epi64(s0, s1));
        // 配列の回転は展開後に変数名の付け替えになる (`rotate_left` だとメモリ経由になりうる)
        x[0] = x[1];
        x[1] = x[2];
        x[2] = x[3];
        x[3] = x[4];
        x[4] = x[5];
        x[5] = x[6];
        x[6] = x[7];
        x[7] = new;
        _mm256_add_epi64(new, k)
    }
}

/// 連続した 2 ブロック (`data` から 256 バイト) を処理する。
///
/// # Safety
///
/// AVX2・BMI1・BMI2 に対応していること。`data` から 256 バイトを読めること。
#[inline(always)]
#[expect(
    unused_assignments,
    reason = "最後のラウンドで更新する `bc` (次のラウンドの `b ^ c`) は読まれない"
)]
unsafe fn compress_pair(state: &mut [u64; 8], data: *const u8) {
    // 1 つ目のブロックの W+K (直近の 16 語を循環して使う) と、2 つ目のブロックの W+K (80 語すべて)。
    let mut w0 = [0u64; 16];
    let mut w1 = [0u64; 80];
    // SAFETY: AVX2 は呼び出し側が保証する。読み込みは `data` からの 256 バイトの中、書き込みは
    // `w0`・`w1` の中 (添字は下の各所で範囲内に収まる)。
    unsafe {
        let bswap = _mm256_set_epi64x(
            0x0809_0a0b_0c0d_0e0f,
            0x0001_0203_0405_0607,
            0x0809_0a0b_0c0d_0e0f,
            0x0001_0203_0405_0607,
        );
        let mut x = [_mm256_set_epi64x(0, 0, 0, 0); 8];
        for (i, xi) in x.iter_mut().enumerate() {
            let lo = _mm_loadu_si128(data.add(16 * i).cast::<__m128i>());
            let hi = _mm_loadu_si128(data.add(128 + 16 * i).cast::<__m128i>());
            *xi = _mm256_shuffle_epi8(_mm256_set_m128i(hi, lo), bswap);
            let wk = _mm256_add_epi64(*xi, k_pair(2 * i));
            store_pair(&mut w0, &mut w1, 2 * i, 2 * i, wk);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        let mut bc = b ^ c;

        // ラウンド 0〜63: 2 ラウンドごとに次の 2 語 (2 ブロック分) のスケジュールを計算する
        for t in (16..80).step_by(16) {
            macro_rules! two {
                ($a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $f:ident, $g:ident, $h:ident, $j:expr) => {{
                    let wk = schedule(&mut x, k_pair(t + 2 * $j));
                    round!($a, $b, $c, $d, $e, $f, $g, $h, bc, w0_at(&w0, 2 * $j));
                    round!($h, $a, $b, $c, $d, $e, $f, $g, bc, w0_at(&w0, 2 * $j + 1));
                    store_pair(&mut w0, &mut w1, 2 * $j, t + 2 * $j, wk);
                }};
            }
            two!(a, b, c, d, e, f, g, h, 0);
            two!(g, h, a, b, c, d, e, f, 1);
            two!(e, f, g, h, a, b, c, d, 2);
            two!(c, d, e, f, g, h, a, b, 3);
            two!(a, b, c, d, e, f, g, h, 4);
            two!(g, h, a, b, c, d, e, f, 5);
            two!(e, f, g, h, a, b, c, d, 6);
            two!(c, d, e, f, g, h, a, b, 7);
        }
        // ラウンド 64〜79
        rounds8!(a, b, c, d, e, f, g, h, bc, w0, 0);
        rounds8!(a, b, c, d, e, f, g, h, bc, w0, 8);
        for (s, v) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *s = s.wrapping_add(v);
        }

        // 2 つ目のブロック (スケジュールは計算済み)
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        let mut bc = b ^ c;
        rounds8!(a, b, c, d, e, f, g, h, bc, w1, 0);
        rounds8!(a, b, c, d, e, f, g, h, bc, w1, 8);
        rounds8!(a, b, c, d, e, f, g, h, bc, w1, 16);
        rounds8!(a, b, c, d, e, f, g, h, bc, w1, 24);
        rounds8!(a, b, c, d, e, f, g, h, bc, w1, 32);
        rounds8!(a, b, c, d, e, f, g, h, bc, w1, 40);
        rounds8!(a, b, c, d, e, f, g, h, bc, w1, 48);
        rounds8!(a, b, c, d, e, f, g, h, bc, w1, 56);
        rounds8!(a, b, c, d, e, f, g, h, bc, w1, 64);
        rounds8!(a, b, c, d, e, f, g, h, bc, w1, 72);
        for (s, v) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *s = s.wrapping_add(v);
        }
    }
}

/// `wk` の下位 128 ビット (1 つ目のブロックの 2 語) を `w0[i0..]` に、上位 (2 つ目) を `w1[i1..]` に書く。
///
/// # Safety
///
/// AVX2 に対応していること。
#[inline(always)]
unsafe fn store_pair(w0: &mut [u64; 16], w1: &mut [u64; 80], i0: usize, i1: usize, wk: __m256i) {
    let (d0, d1) = (&mut w0[i0..i0 + 2], &mut w1[i1..i1 + 2]);
    // SAFETY: 書き込み先はそれぞれ 2 語 (16 バイト) の範囲 (上の添字で検査済み)。AVX2 は呼び出し側が保証する。
    unsafe {
        _mm_storeu_si128(
            d0.as_mut_ptr().cast::<__m128i>(),
            _mm256_castsi256_si128(wk),
        );
        _mm_storeu_si128(
            d1.as_mut_ptr().cast::<__m128i>(),
            _mm256_extracti128_si256(wk, 1),
        );
    }
}

/// 1 つ目のブロックの W+K の `i` 番目をメモリから読む。
///
/// 普通に読むと LLVM は直前に書いたベクトルのレジスタから `vpextrq`・`vmovq` で取り出すが、
/// その方がメモリから読むより遅い (試作で約 1 割)。`read_volatile` で必ずメモリから読ませる。
#[inline(always)]
fn w0_at(w0: &[u64; 16], i: usize) -> u64 {
    // SAFETY: `&w0[i]` は範囲を検査した有効な参照で、境界も u64 に合っている。
    unsafe { core::ptr::read_volatile(&w0[i]) }
}
