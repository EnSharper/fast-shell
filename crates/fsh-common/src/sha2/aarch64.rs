//! SHA-256・SHA-512 の圧縮関数 (aarch64、SHA2・SHA3 拡張の命令)。
//!
//! RustCrypto の `sha2` 0.11 の aarch64 版 (MIT / Apache-2.0。元は mbed TLS) を、MSRV (1.85) で
//! ビルドできる形 (`unsafe fn` と `unsafe` ブロック、`as_chunks` を使わない) に直したもの。
//! `sha2` 0.10 は `asm` feature が無いとこれらの命令を使わない。

use core::arch::aarch64::{
    vaddq_u32, vaddq_u64, vextq_u64, vld1q_u32, vld1q_u64, vld1q_u8, vreinterpretq_u32_u8,
    vreinterpretq_u64_u8, vrev32q_u8, vrev64q_u8, vsha256h2q_u32, vsha256hq_u32, vsha256su0q_u32,
    vsha256su1q_u32, vsha512h2q_u64, vsha512hq_u64, vsha512su0q_u64, vsha512su1q_u64, vst1q_u32,
    vst1q_u64,
};

use super::{K256, K512};

/// SHA-256 の `blocks` を順に処理する。
///
/// # Safety
///
/// CPU が SHA2 拡張に対応していること。
#[target_feature(enable = "sha2")]
pub(super) unsafe fn compress256(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
    // SAFETY: SHA2 拡張は呼び出し側が保証する (NEON は aarch64 の既定)。読み書きは `state`・`blocks`・
    // `K256` の範囲の中 (`rk` の添字は 60 以下、`block` の読み込みは 16 × 4 バイト)。
    unsafe {
        let rk = |i: usize| vld1q_u32(K256[i..i + 4].as_ptr());
        let mut abcd = vld1q_u32(state[0..4].as_ptr());
        let mut efgh = vld1q_u32(state[4..8].as_ptr());
        for block in blocks {
            let (abcd_orig, efgh_orig) = (abcd, efgh);
            let load =
                |i: usize| vreinterpretq_u32_u8(vrev32q_u8(vld1q_u8(block[16 * i..].as_ptr())));
            let [mut s0, mut s1, mut s2, mut s3] = [load(0), load(1), load(2), load(3)];

            // 4 ラウンド。`$s` はこのラウンドの語。続けて `$n1`・`$n2`・`$n3` (後の 3 語) を渡すと、
            // 先に `$s` のスケジュールを進める (ラウンド 16 以降)
            macro_rules! four {
                ($t:expr, $s:ident) => {{
                    let tmp = vaddq_u32($s, rk($t));
                    let abcd_prev = abcd;
                    abcd = vsha256hq_u32(abcd_prev, efgh, tmp);
                    efgh = vsha256h2q_u32(efgh, abcd_prev, tmp);
                }};
                ($t:expr, $s:ident, $n1:ident, $n2:ident, $n3:ident) => {{
                    $s = vsha256su1q_u32(vsha256su0q_u32($s, $n1), $n2, $n3);
                    four!($t, $s);
                }};
            }
            four!(0, s0);
            four!(4, s1);
            four!(8, s2);
            four!(12, s3);
            for t in (16..64).step_by(16) {
                four!(t, s0, s1, s2, s3);
                four!(t + 4, s1, s2, s3, s0);
                four!(t + 8, s2, s3, s0, s1);
                four!(t + 12, s3, s0, s1, s2);
            }

            abcd = vaddq_u32(abcd, abcd_orig);
            efgh = vaddq_u32(efgh, efgh_orig);
        }
        vst1q_u32(state[0..4].as_mut_ptr(), abcd);
        vst1q_u32(state[4..8].as_mut_ptr(), efgh);
    }
}

/// SHA-512 の `blocks` を順に処理する。
///
/// # Safety
///
/// CPU が SHA3 拡張 (SHA-512 の命令、FEAT_SHA512) に対応していること。
#[target_feature(enable = "sha3")]
pub(super) unsafe fn compress512(state: &mut [u64; 8], blocks: &[[u8; 128]]) {
    // SAFETY: SHA3 拡張は呼び出し側が保証する。読み書きは `state`・`blocks`・`K512` の範囲の中
    // (`rk` の添字は 78 以下、`block` の読み込みは 16 × 8 バイト)。
    unsafe {
        let rk = |i: usize| vld1q_u64(K512[i..i + 2].as_ptr());
        let mut ab = vld1q_u64(state[0..2].as_ptr());
        let mut cd = vld1q_u64(state[2..4].as_ptr());
        let mut ef = vld1q_u64(state[4..6].as_ptr());
        let mut gh = vld1q_u64(state[6..8].as_ptr());
        for block in blocks {
            let orig = [ab, cd, ef, gh];
            let load =
                |i: usize| vreinterpretq_u64_u8(vrev64q_u8(vld1q_u8(block[16 * i..].as_ptr())));
            let mut s = [
                load(0),
                load(1),
                load(2),
                load(3),
                load(4),
                load(5),
                load(6),
                load(7),
            ];

            // 2 ラウンドずつ。状態の 4 組 (ab・cd・ef・gh) の役割は 8 ラウンドで一巡する
            macro_rules! two {
                (sched, $t:expr, $i:expr, $ab:ident, $cd:ident, $ef:ident, $gh:ident) => {{
                    s[$i] = vsha512su1q_u64(
                        vsha512su0q_u64(s[$i], s[($i + 1) % 8]),
                        s[($i + 7) % 8],
                        vextq_u64(s[($i + 4) % 8], s[($i + 5) % 8], 1),
                    );
                    two!($t, $i, $ab, $cd, $ef, $gh);
                }};
                ($t:expr, $i:expr, $ab:ident, $cd:ident, $ef:ident, $gh:ident) => {{
                    let initial_sum = vaddq_u64(s[$i], rk($t));
                    let sum = vaddq_u64(vextq_u64(initial_sum, initial_sum, 1), $gh);
                    let intermed =
                        vsha512hq_u64(sum, vextq_u64($ef, $gh, 1), vextq_u64($cd, $ef, 1));
                    $gh = vsha512h2q_u64(intermed, $cd, $ab);
                    $cd = vaddq_u64($cd, intermed);
                }};
            }
            two!(0, 0, ab, cd, ef, gh);
            two!(2, 1, gh, ab, cd, ef);
            two!(4, 2, ef, gh, ab, cd);
            two!(6, 3, cd, ef, gh, ab);
            two!(8, 4, ab, cd, ef, gh);
            two!(10, 5, gh, ab, cd, ef);
            two!(12, 6, ef, gh, ab, cd);
            two!(14, 7, cd, ef, gh, ab);
            for t in (16..80).step_by(16) {
                two!(sched, t, 0, ab, cd, ef, gh);
                two!(sched, t + 2, 1, gh, ab, cd, ef);
                two!(sched, t + 4, 2, ef, gh, ab, cd);
                two!(sched, t + 6, 3, cd, ef, gh, ab);
                two!(sched, t + 8, 4, ab, cd, ef, gh);
                two!(sched, t + 10, 5, gh, ab, cd, ef);
                two!(sched, t + 12, 6, ef, gh, ab, cd);
                two!(sched, t + 14, 7, cd, ef, gh, ab);
            }

            ab = vaddq_u64(ab, orig[0]);
            cd = vaddq_u64(cd, orig[1]);
            ef = vaddq_u64(ef, orig[2]);
            gh = vaddq_u64(gh, orig[3]);
        }
        vst1q_u64(state[0..2].as_mut_ptr(), ab);
        vst1q_u64(state[2..4].as_mut_ptr(), cd);
        vst1q_u64(state[4..6].as_mut_ptr(), ef);
        vst1q_u64(state[6..8].as_mut_ptr(), gh);
    }
}
