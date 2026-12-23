//! SHA-512 の圧縮関数 (x86_64、AVX2・BMI1・BMI2。AVX-512VL があればスケジュールに使う)。
//!
//! FIPS 180-4 の定義から書いたもので、OpenSSL などのアセンブリ実装を写していない。
//!
//! - 2 ブロックずつ処理する。メッセージのスケジュールは 2 ブロック分を ymm でまとめて計算し (下位 128 ビットが
//!   1 つ目、上位が 2 つ目。1 命令で 2 語 × 2 ブロック)、1 つ目のブロックのラウンドの間に挟む。2 つ目の
//!   ブロックはスカラーのラウンドだけになる (RustCrypto の `sha2` 0.10 の AVX2 版と同じ分け方)。
//! - スケジュールは 2 通り。AVX2 だけならローテートを 2 つのシフトと XOR で作る (8 ビットの倍数は `vpshufb`)。
//!   AVX-512VL があれば `vprorq` (ローテート) と `vpternlogq` (3 入力の XOR) を使い、2 語あたりの命令が
//!   23 個から 15 個に減る。どちらも 256 ビット幅で、周波数が下がりうる 512 ビット幅の命令は使わない。
//! - ラウンドは `asm!` で書き、LLVM によるレジスタの退避と命令の並べ替えを避ける。1 ラウンドは次の形で、
//!   状態の 8 語の入れ替えは名前の付け替えで表す (`mov` が要らない)。
//!   - Ch(e, f, g) の 2 つの項 (`e & f` と `!e & g`) はビットが重ならないので、別々に足す。
//!   - Maj(a, b, c) は `((a ^ b) & (b ^ c)) ^ b`。`b ^ c` は前のラウンドの `a ^ b` を使い回す。
//!   - 次のラウンドを待たせる `e` の連鎖 (Σ1 を求めて `h` と `d` に足す) を先に、余裕のある Σ0 と Maj を後に置く。
//! - 16 ラウンドごとのループ (`compress_first`・`compress_second`) と読み込みのループは、LLVM が完全に展開することを
//!   前提にしている。展開を止める (`-C llvm-args=-unroll-threshold=0`) と、計測では 1.5〜3% 遅くなった。ソースで
//!   明示的に並べても、通常の release では同じ機械語になり、展開を止めたときの遅れも戻らなかったので、ループのまま書く。
//!
//! この圧縮関数を変えるときは、AVX-512VL のある機械でテストすること。無い CPU では AVX-512VL の版のテストが
//! 省かれ、CI のランナーが AVX-512VL に対応しているとは限らない (`cargo test -p fsh-common sha2 -- --nocapture` の
//! `sha2 backends:` に `x86_64-avx512vl` が出れば、テストされている)。

use core::arch::asm;
use core::arch::x86_64::{
    __m128i, _mm256_add_epi64, _mm256_castsi128_si256, _mm256_inserti128_si256, _mm256_load_si256,
    _mm256_set_epi64x, _mm256_setzero_si256, _mm256_shuffle_epi8, _mm256_store_si256,
    _mm_loadu_si128,
};

use super::K512;

/// 2 語ずつの 40 組。各組は ymm の並び (下位 128 ビットが 1 つ目のブロックの 2 語、上位が 2 つ目)。
#[repr(C, align(64))]
struct Pairs([[u64; 4]; 40]);

/// `K512` を 2 ブロック分に複製したもの。
static K_PAIRS: Pairs = {
    let mut pairs = [[0; 4]; 40];
    let mut i = 0;
    while i < pairs.len() {
        let (k0, k1) = (K512[2 * i], K512[2 * i + 1]);
        pairs[i] = [k0, k1, k0, k1];
        i += 1;
    }
    Pairs(pairs)
};

// 以下のマクロは `asm!` のテンプレートの文字列を作る。オペランドの名前は次のとおり。
//
// - `a`〜`h`: 状態の 8 語。
// - `x`・`y`: 片方が前のラウンドの `a ^ b` (このラウンドの `b ^ c`)、もう片方は作業用で、ラウンドごとに入れ替わる。
// - `t`: 作業用。
// - `wk`: このブロックの、これから使う W+K の先頭。`k`: それに対応する `K_PAIRS` の位置。
// - `w0`〜`w7`: 直近の 16 語 (2 語ずつ、2 ブロック分)。`v0`〜`v2`: 作業用。`ror8`: 8 ビットの右ローテートの並べ替え。

/// 1 ラウンドの 4 分の 1 ずつ。4 つを続けると、`$h` に新しい `a`、`$d` に新しい `e` が入る。
/// `$bc` は前のラウンドの `a ^ b` で、終わると作業用になる。`$ab` には次のラウンドの `$bc` が入る。
/// `$wk` は W+K の `wk` からのバイト位置 (アセンブラが計算する式)。
macro_rules! round {
    (1, $a:literal $b:literal $c:literal $d:literal $e:literal $f:literal $g:literal $h:literal,
        $bc:literal $ab:literal, $wk:expr) => {
        concat! {
            // h += W+K, h += !e & g
            "add {", $h, "}, qword ptr [{wk} + ", $wk, "]\n",
            "andn {t}, {", $e, "}, {", $g, "}\n",
            "rorx {", $ab, "}, {", $e, "}, 14\n",
            "add {", $h, "}, {t}\n",
            "mov {t}, {", $e, "}\n",
            "and {t}, {", $f, "}\n",
        }
    };
    (2, $a:literal $b:literal $c:literal $d:literal $e:literal $f:literal $g:literal $h:literal,
        $bc:literal $ab:literal, $wk:expr) => {
        concat! {
            // h += e & f, ab = Σ1(e)
            "add {", $h, "}, {t}\n",
            "rorx {t}, {", $e, "}, 18\n",
            "xor {", $ab, "}, {t}\n",
            "rorx {t}, {", $e, "}, 41\n",
            "xor {", $ab, "}, {t}\n",
            "rorx {t}, {", $a, "}, 28\n",
        }
    };
    (3, $a:literal $b:literal $c:literal $d:literal $e:literal $f:literal $g:literal $h:literal,
        $bc:literal $ab:literal, $wk:expr) => {
        concat! {
            // h += Σ1(e), d += h, ab = a ^ b, bc = Maj(a, b, c)
            "add {", $h, "}, {", $ab, "}\n",
            "mov {", $ab, "}, {", $a, "}\n",
            "add {", $d, "}, {", $h, "}\n",
            "xor {", $ab, "}, {", $b, "}\n",
            "and {", $bc, "}, {", $ab, "}\n",
            "xor {", $bc, "}, {", $b, "}\n",
        }
    };
    (4, $a:literal $b:literal $c:literal $d:literal $e:literal $f:literal $g:literal $h:literal,
        $bc:literal $ab:literal, $wk:expr) => {
        concat! {
            // h += Maj(a, b, c), h += Σ0(a)
            "add {", $h, "}, {", $bc, "}\n",
            "rorx {", $bc, "}, {", $a, "}, 34\n",
            "xor {t}, {", $bc, "}\n",
            "rorx {", $bc, "}, {", $a, "}, 39\n",
            "xor {t}, {", $bc, "}\n",
            "add {", $h, "}, {t}\n",
        }
    };
}

/// スケジュールの 2 語 (2 ブロック分) の 8 分の 1 ずつ (AVX2)。`$w0`〜`$w7` は直近の 16 語で、
/// `$w0` に新しい 2 語が入る。`$i` は `wk` から数えた組の番号で、新しい W+K を 8 組先に書く。
macro_rules! schedule_avx2 {
    (1, $w0:literal $w1:literal $w4:literal $w5:literal $w7:literal, $i:literal) => {
        concat! {
            // v0 = W[t-15], w0 (W[t-16]) += W[t-7]
            "vpalignr {v0}, {", $w1, "}, {", $w0, "}, 8\n",
            "vpalignr {v1}, {", $w5, "}, {", $w4, "}, 8\n",
            "vpaddq {", $w0, "}, {", $w0, "}, {v1}\n",
        }
    };
    (2, $w0:literal $w1:literal $w4:literal $w5:literal $w7:literal, $i:literal) => {
        // σ0 = rotr(v0, 1) ^ rotr(v0, 8) ^ (v0 >> 7)
        "vpsrlq {v2}, {v0}, 1
         vpsllq {v1}, {v0}, 63
         vpxor {v1}, {v1}, {v2}
        "
    };
    (3, $w0:literal $w1:literal $w4:literal $w5:literal $w7:literal, $i:literal) => {
        "vpshufb {v2}, {v0}, {ror8}
         vpsrlq {v0}, {v0}, 7
         vpxor {v1}, {v1}, {v2}
        "
    };
    (4, $w0:literal $w1:literal $w4:literal $w5:literal $w7:literal, $i:literal) => {
        concat! {
            // w0 += σ0。σ1 = rotr(w7, 19) ^ rotr(w7, 61) ^ (w7 >> 6) (w7 は W[t-2])
            "vpxor {v0}, {v0}, {v1}\n",
            "vpsrlq {v1}, {", $w7, "}, 19\n",
            "vpaddq {", $w0, "}, {", $w0, "}, {v0}\n",
        }
    };
    (5, $w0:literal $w1:literal $w4:literal $w5:literal $w7:literal, $i:literal) => {
        concat! {
            "vpsllq {v2}, {", $w7, "}, 45\n",
            "vpxor {v1}, {v1}, {v2}\n",
            "vpsrlq {v0}, {", $w7, "}, 61\n",
        }
    };
    (6, $w0:literal $w1:literal $w4:literal $w5:literal $w7:literal, $i:literal) => {
        concat! {
            "vpsllq {v2}, {", $w7, "}, 3\n",
            "vpxor {v0}, {v0}, {v2}\n",
            "vpsrlq {v2}, {", $w7, "}, 6\n",
        }
    };
    (7, $w0:literal $w1:literal $w4:literal $w5:literal $w7:literal, $i:literal) => {
        concat! {
            // w0 += σ1
            "vpxor {v0}, {v0}, {v1}\n",
            "vpxor {v0}, {v0}, {v2}\n",
            "vpaddq {", $w0, "}, {", $w0, "}, {v0}\n",
        }
    };
    (8, $w0:literal $w1:literal $w4:literal $w5:literal $w7:literal, $i:literal) => {
        concat! {
            "vpaddq {v0}, {", $w0, "}, ymmword ptr [{k} + 256 + 32*", $i, "]\n",
            "vmovdqa ymmword ptr [{wk} + 256 + 32*", $i, "], {v0}\n",
        }
    };
}

/// [`schedule_avx2`] と同じ計算を、AVX-512VL の `vprorq` と `vpternlogq` (0x96 は 3 入力の XOR) で行う。
macro_rules! schedule_avx512vl {
    (1, $w0:literal $w1:literal $w4:literal $w5:literal $w7:literal, $i:literal) => {
        concat! {
            // v0 = W[t-15], v1 = W[t-7]
            "vpalignr {v0}, {", $w1, "}, {", $w0, "}, 8\n",
            "vpalignr {v1}, {", $w5, "}, {", $w4, "}, 8\n",
        }
    };
    (2, $w0:literal $w1:literal $w4:literal $w5:literal $w7:literal, $i:literal) => {
        concat! {
            // w0 (W[t-16]) += W[t-7]。σ0 = rotr(v0, 1) ^ rotr(v0, 8) ^ (v0 >> 7)
            "vprorq {v2}, {v0}, 1\n",
            "vpaddq {", $w0, "}, {", $w0, "}, {v1}\n",
        }
    };
    (3, $w0:literal $w1:literal $w4:literal $w5:literal $w7:literal, $i:literal) => {
        "vprorq {v1}, {v0}, 8
         vpsrlq {v0}, {v0}, 7
        "
    };
    (4, $w0:literal $w1:literal $w4:literal $w5:literal $w7:literal, $i:literal) => {
        concat! {
            "vpternlogq {v0}, {v1}, {v2}, 0x96\n",
            "vprorq {v1}, {", $w7, "}, 19\n",
        }
    };
    (5, $w0:literal $w1:literal $w4:literal $w5:literal $w7:literal, $i:literal) => {
        concat! {
            // w0 += σ0。σ1 = rotr(w7, 19) ^ rotr(w7, 61) ^ (w7 >> 6) (w7 は W[t-2])
            "vpaddq {", $w0, "}, {", $w0, "}, {v0}\n",
            "vprorq {v2}, {", $w7, "}, 61\n",
        }
    };
    (6, $w0:literal $w1:literal $w4:literal $w5:literal $w7:literal, $i:literal) => {
        concat! {
            "vpsrlq {v0}, {", $w7, "}, 6\n",
            "vpternlogq {v0}, {v1}, {v2}, 0x96\n",
        }
    };
    (7, $w0:literal $w1:literal $w4:literal $w5:literal $w7:literal, $i:literal) => {
        // w0 += σ1
        concat! {
            "vpaddq {", $w0, "}, {", $w0, "}, {v0}\n",
        }
    };
    (8, $w0:literal $w1:literal $w4:literal $w5:literal $w7:literal, $i:literal) => {
        concat! {
            "vpaddq {v0}, {", $w0, "}, ymmword ptr [{k} + 256 + 32*", $i, "]\n",
            "vmovdqa ymmword ptr [{wk} + 256 + 32*", $i, "], {v0}\n",
        }
    };
}

/// スケジュールを計算しない (計算済みの W+K を使うラウンド用)。
macro_rules! no_schedule {
    ($($t:tt)*) => {
        ""
    };
}

/// 2 ラウンド。間に `$sched` (スケジュールの 2 語) を挟む。
macro_rules! two_rounds {
    ($sched:ident, $a:literal $b:literal $c:literal $d:literal $e:literal $f:literal $g:literal $h:literal,
        $w0:literal $w1:literal $w4:literal $w5:literal $w7:literal, $i:literal) => {
        concat!(
            round!(1, $a $b $c $d $e $f $g $h, "x" "y", concat!("32*", $i)),
            $sched!(1, $w0 $w1 $w4 $w5 $w7, $i),
            round!(2, $a $b $c $d $e $f $g $h, "x" "y", concat!("32*", $i)),
            $sched!(2, $w0 $w1 $w4 $w5 $w7, $i),
            round!(3, $a $b $c $d $e $f $g $h, "x" "y", concat!("32*", $i)),
            $sched!(3, $w0 $w1 $w4 $w5 $w7, $i),
            round!(4, $a $b $c $d $e $f $g $h, "x" "y", concat!("32*", $i)),
            $sched!(4, $w0 $w1 $w4 $w5 $w7, $i),
            round!(1, $h $a $b $c $d $e $f $g, "y" "x", concat!("32*", $i, " + 8")),
            $sched!(5, $w0 $w1 $w4 $w5 $w7, $i),
            round!(2, $h $a $b $c $d $e $f $g, "y" "x", concat!("32*", $i, " + 8")),
            $sched!(6, $w0 $w1 $w4 $w5 $w7, $i),
            round!(3, $h $a $b $c $d $e $f $g, "y" "x", concat!("32*", $i, " + 8")),
            $sched!(7, $w0 $w1 $w4 $w5 $w7, $i),
            round!(4, $h $a $b $c $d $e $f $g, "y" "x", concat!("32*", $i, " + 8")),
            $sched!(8, $w0 $w1 $w4 $w5 $w7, $i),
        )
    };
}

/// 16 ラウンド (状態と `w0`〜`w7` の名前は一巡して元に戻る)。
macro_rules! rounds16 {
    ($sched:ident) => {
        concat!(
            two_rounds!($sched, "a" "b" "c" "d" "e" "f" "g" "h", "w0" "w1" "w4" "w5" "w7", 0),
            two_rounds!($sched, "g" "h" "a" "b" "c" "d" "e" "f", "w1" "w2" "w5" "w6" "w0", 1),
            two_rounds!($sched, "e" "f" "g" "h" "a" "b" "c" "d", "w2" "w3" "w6" "w7" "w1", 2),
            two_rounds!($sched, "c" "d" "e" "f" "g" "h" "a" "b", "w3" "w4" "w7" "w0" "w2", 3),
            two_rounds!($sched, "a" "b" "c" "d" "e" "f" "g" "h", "w4" "w5" "w0" "w1" "w3", 4),
            two_rounds!($sched, "g" "h" "a" "b" "c" "d" "e" "f", "w5" "w6" "w1" "w2" "w4", 5),
            two_rounds!($sched, "e" "f" "g" "h" "a" "b" "c" "d", "w6" "w7" "w2" "w3" "w5", 6),
            two_rounds!($sched, "c" "d" "e" "f" "g" "h" "a" "b", "w7" "w0" "w3" "w4" "w6", 7),
        )
    };
}

/// `blocks` を順に処理する。`AVX512VL` ならスケジュールに AVX-512VL の命令を使う。
///
/// # Safety
///
/// CPU が AVX2・BMI1・BMI2 に対応していること。`AVX512VL` なら AVX-512F・AVX-512VL にも対応していること。
// AVX-512 の `target_feature` は MSRV (1.85) では安定していないので有効にしない (`asm!` の中だけで使う)。
#[target_feature(enable = "avx2,bmi1,bmi2")]
pub(super) unsafe fn compress512<const AVX512VL: bool>(state: &mut [u64; 8], blocks: &[[u8; 128]]) {
    let mut wk = Pairs([[0; 4]; 40]);
    for pair in blocks.chunks(2) {
        // 奇数個の端では、2 つ目の代わりに同じブロックを入れる (その結果は使わない)
        let (first, second) = (&pair[0], &pair[pair.len() - 1]);
        // SAFETY: CPU の機能は呼び出し側が保証する。
        unsafe {
            compress_first::<AVX512VL>(state, first, second, &mut wk);
            if pair.len() == 2 {
                compress_second(state, &wk);
            }
        }
    }
}

/// `first` を処理し、`second` の W+K を `wk` の上位 128 ビットに残す。
///
/// # Safety
///
/// [`compress512`] と同じ。
#[inline]
#[target_feature(enable = "avx2,bmi1,bmi2")]
unsafe fn compress_first<const AVX512VL: bool>(
    state: &mut [u64; 8],
    first: &[u8; 128],
    second: &[u8; 128],
    wk: &mut Pairs,
) {
    // SAFETY: AVX2 は呼び出し側が保証する。読み込みは `first`・`second` の 128 バイトと `K_PAIRS` の中、
    // 書き込みは `wk` の中 (どちらも `i < 8`)。`Pairs` は 64 バイト境界にある。
    let (mut w, ror8) = unsafe {
        let bswap = _mm256_set_epi64x(
            0x0809_0a0b_0c0d_0e0f,
            0x0001_0203_0405_0607,
            0x0809_0a0b_0c0d_0e0f,
            0x0001_0203_0405_0607,
        );
        let mut w = [_mm256_setzero_si256(); 8];
        for (i, w) in w.iter_mut().enumerate() {
            let lo = _mm_loadu_si128(first.as_ptr().add(16 * i).cast::<__m128i>());
            let hi = _mm_loadu_si128(second.as_ptr().add(16 * i).cast::<__m128i>());
            let both = _mm256_inserti128_si256::<1>(_mm256_castsi128_si256(lo), hi);
            *w = _mm256_shuffle_epi8(both, bswap);
            let k = _mm256_load_si256(K_PAIRS.0[i].as_ptr().cast());
            _mm256_store_si256(wk.0[i].as_mut_ptr().cast(), _mm256_add_epi64(*w, k));
        }
        let ror8 = _mm256_set_epi64x(
            0x080f_0e0d_0c0b_0a09,
            0x0007_0605_0403_0201,
            0x080f_0e0d_0c0b_0a09,
            0x0007_0605_0403_0201,
        );
        (w, ror8)
    };
    let mut s = *state;
    let mut bc = s[1] ^ s[2];

    /// `$sched` で 16 語先のスケジュールを計算しながら 16 ラウンド進める。
    macro_rules! scheduled_rounds16 {
        ($sched:ident, $wk:expr, $k:expr, $($extra:tt)*) => {
            asm!(
                rounds16!($sched),
                a = inout(reg) s[0], b = inout(reg) s[1], c = inout(reg) s[2], d = inout(reg) s[3],
                e = inout(reg) s[4], f = inout(reg) s[5], g = inout(reg) s[6], h = inout(reg) s[7],
                x = inout(reg) bc, y = out(reg) _, t = out(reg) _,
                wk = in(reg) $wk, k = in(reg) $k,
                w0 = inout(ymm_reg) w[0], w1 = inout(ymm_reg) w[1],
                w2 = inout(ymm_reg) w[2], w3 = inout(ymm_reg) w[3],
                w4 = inout(ymm_reg) w[4], w5 = inout(ymm_reg) w[5],
                w6 = inout(ymm_reg) w[6], w7 = inout(ymm_reg) w[7],
                v0 = out(ymm_reg) _, v1 = out(ymm_reg) _, v2 = out(ymm_reg) _,
                $($extra)*
                options(nostack),
            )
        };
    }
    let wk_base = wk.0.as_mut_ptr();
    for i in 0..4 {
        // SAFETY: 使う命令の機能は呼び出し側が保証する (AVX-512VL は `AVX512VL` のときだけ使う)。
        // `asm!` は `wk[8 * i..8 * i + 8]` を読み、`K_PAIRS[8 * i + 8..8 * i + 16]` を読んで
        // `wk[8 * i + 8..8 * i + 16]` に書く。`i < 4` なので、どれも 40 組の中に収まる。境界は 32 バイトに
        // 合っている。スタックは使わず、変更するレジスタはすべてオペランドで、フラグは変更する前提の既定のまま。
        unsafe {
            let wk = wk_base.add(8 * i);
            let k = K_PAIRS.0.as_ptr().add(8 * i);
            if AVX512VL {
                scheduled_rounds16!(schedule_avx512vl, wk, k,);
            } else {
                scheduled_rounds16!(schedule_avx2, wk, k, ror8 = in(ymm_reg) ror8,);
            }
        }
    }
    // SAFETY: CPU の機能は呼び出し側が保証する。読むのは `wk` の最後の 8 組。
    unsafe { plain_rounds16(&mut s, &mut bc, wk_base.add(32).cast::<u64>()) };
    for (o, v) in state.iter_mut().zip(s) {
        *o = o.wrapping_add(v);
    }
}

/// [`compress_first`] が `wk` の上位 128 ビットに残した W+K で、2 つ目のブロックを処理する。
///
/// # Safety
///
/// CPU が AVX2・BMI1・BMI2 に対応していること。
#[inline]
#[target_feature(enable = "avx2,bmi1,bmi2")]
unsafe fn compress_second(state: &mut [u64; 8], wk: &Pairs) {
    let mut s = *state;
    let mut bc = s[1] ^ s[2];
    for eight in wk.0.chunks_exact(8) {
        // SAFETY: CPU の機能は呼び出し側が保証する。上位 128 ビット (3 語目) から始めても、
        // 読むのは `eight` の 8 組の中。
        unsafe { plain_rounds16(&mut s, &mut bc, eight.as_ptr().cast::<u64>().add(2)) };
    }
    for (o, v) in state.iter_mut().zip(s) {
        *o = o.wrapping_add(v);
    }
}

/// 計算済みの W+K で 16 ラウンド進める。`bc` は次のラウンドの `b ^ c`。
///
/// # Safety
///
/// CPU が AVX2・BMI1・BMI2 に対応していること。`wk + 4 * i`・`wk + 4 * i + 1` (`i < 8`) を読めること。
#[inline]
#[target_feature(enable = "avx2,bmi1,bmi2")]
unsafe fn plain_rounds16(s: &mut [u64; 8], bc: &mut u64, wk: *const u64) {
    // SAFETY: 命令と読み込みの条件は呼び出し側が保証する。メモリには書かず、スタックも使わない。
    // 変更するレジスタはすべてオペランドで、フラグは変更する前提の既定のまま。
    unsafe {
        asm!(
            rounds16!(no_schedule),
            a = inout(reg) s[0], b = inout(reg) s[1], c = inout(reg) s[2], d = inout(reg) s[3],
            e = inout(reg) s[4], f = inout(reg) s[5], g = inout(reg) s[6], h = inout(reg) s[7],
            x = inout(reg) *bc, y = out(reg) _, t = out(reg) _,
            wk = in(reg) wk,
            options(nostack, readonly),
        );
    }
}
