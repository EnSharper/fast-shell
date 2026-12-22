//! 64 バイトの塊をまとめて分類し、単語の開始を数える処理。
//!
//! 1 バイトずつ「単語の中かどうか」の状態を更新するループは、状態の更新がループを
//! またぐ依存の鎖 (cmov) になり、1 バイトあたり 1 サイクル以上かかる。ここでは
//! 64 バイトの塊ごとに各バイトの分類をビットマスクにし (x86 は SSE2、aarch64 は NEON)、
//! 単語の開始の数をビット演算と popcount で求める。

use fsh_common::bytes::prefetch_ahead;

/// 64 バイトの塊の分類 (ビット `i` が塊の `i` バイト目に対応する)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Masks {
    /// 単語を構成するバイト (印字可能な ASCII: 0x21..=0x7e)。
    pub(crate) word: u64,
    /// 単語の区切り (` `, `\t`, `\n`, `\v`, `\f`, `\r`)。
    pub(crate) sep: u64,
    /// 0x80 以上のバイト。
    pub(crate) high: u64,
}

/// 塊の大きさ。
pub(crate) const CHUNK: usize = 64;

/// `chunk` の単語の開始の数を返し、`in_word` (直前のバイトまでで単語の中なら 1、
/// そうでなければ 0) を塊の末尾の状態に更新する。
///
/// 規則は 1 バイトずつの状態機械と同じ: 単語を構成するバイトは状態を 1 に、区切りは 0 に
/// し、どちらでもないバイト (制御文字・0x7f・0x80 以上。以下「中立」) は状態を変えない。
/// 単語の開始は、状態が 0 のときに単語を構成するバイトが来た位置。
#[inline(always)]
pub(crate) fn word_starts(m: &Masks, in_word: &mut u64) -> u32 {
    let carry = *in_word;
    let neutral = !(m.word | m.sep);
    // 単語を構成するバイト (または塊の直前の状態 1) の直後から続く中立のバイトの並びは、
    // 状態 1 を引き継ぐ。その並びの先頭のビットを足すと、桁上がりが並びの終わりまで伝わり
    // 並びのビットが 0 になるので、元の値との xor で並び全体が求まる。
    let seed = ((m.word << 1) | carry) & neutral;
    let smeared = (neutral.wrapping_add(seed) ^ neutral) & neutral;
    // 各バイトを処理した後の状態が 1 になる位置。
    let state = m.word | smeared;
    let starts = m.word & !((state << 1) | carry);
    *in_word = state >> 63;
    starts.count_ones()
}

/// C ロケールで `data` の単語の開始の数を数え、`in_word` を末尾の状態に更新する
/// ([`word_starts`] を参照)。`popcnt` が真なら popcnt 命令を使う版を使う
/// ([`popcnt_available`] で確かめた値を渡す)。
#[inline]
pub(crate) fn count_word_starts(data: &[u8], in_word: &mut u64, popcnt: bool) -> u64 {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if popcnt {
        // SAFETY: `popcnt` が真なのは、popcnt_available が cpuid で popcnt 命令が使えることを
        // 確かめた場合だけ。
        return unsafe { count_word_starts_popcnt(data, in_word) };
    }
    let _ = popcnt;
    count_word_starts_impl(data, in_word)
}

/// [`count_word_starts`] の popcnt 命令を使う版。
///
/// # Safety
///
/// popcnt 命令が使える CPU でだけ呼べる。
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "popcnt")]
unsafe fn count_word_starts_popcnt(data: &[u8], in_word: &mut u64) -> u64 {
    count_word_starts_impl(data, in_word)
}

#[inline(always)]
fn count_word_starts_impl(data: &[u8], in_word: &mut u64) -> u64 {
    let mut words = 0u64;
    let mut chunks = data.chunks_exact(CHUNK);
    for chunk in &mut chunks {
        prefetch_ahead(chunk);
        let m = classify(chunk.try_into().expect("chunks_exact の長さは CHUNK"));
        words += u64::from(word_starts(&m, in_word));
    }
    let rest = chunks.remainder();
    if !rest.is_empty() {
        // 残りは中立のバイト (NUL) で埋めて同じ処理をする (中立のバイトは状態を変えない)
        let mut last = [0u8; CHUNK];
        last[..rest.len()].copy_from_slice(rest);
        words += u64::from(word_starts(&classify(&last), in_word));
    }
    words
}

/// popcnt 命令を使う版に切り替える入力の大きさ (バイト数)。
///
/// popcnt 命令は x86-64 の基本の命令セットに含まれないため、使えるかを cpuid で調べる。
/// VM では cpuid が 1 回 5〜10 µs かかるため、小さな入力では調べない
/// (popcnt 命令による短縮は 1 MiB あたり十数 µs 程度)。
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
const POPCNT_THRESHOLD: u64 = 4 << 20;

/// これまでに `processed` バイトを処理した入力で、popcnt 命令を使う版を使うかを返す。
///
/// 入力が [`POPCNT_THRESHOLD`] 以上になったときに 1 度だけ cpuid で調べ、結果を覚えておく。
#[inline]
pub(crate) fn popcnt_available(processed: u64) -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        use std::sync::atomic::{AtomicU8, Ordering};
        /// 0: 未確認、1: 使えない、2: 使える。
        static STATE: AtomicU8 = AtomicU8::new(0);
        if processed < POPCNT_THRESHOLD {
            return false;
        }
        match STATE.load(Ordering::Relaxed) {
            0 => {
                let ok = has_popcnt();
                STATE.store(if ok { 2 } else { 1 }, Ordering::Relaxed);
                ok
            }
            state => state == 2,
        }
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        let _ = processed;
        false
    }
}

/// cpuid (leaf 1, ECX の bit 23) で popcnt 命令が使えるかを調べる。
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[cold]
fn has_popcnt() -> bool {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::__cpuid;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::__cpuid;
    // `__cpuid` は Rust 1.85 (MSRV) では unsafe fn、新しい Rust では安全な関数のため、
    // 新しい Rust では unsafe ブロックが不要という警告になる。
    #[allow(unused_unsafe, reason = "MSRV の Rust 1.85 では __cpuid が unsafe fn")]
    // SAFETY: cpuid 命令は x86-64 と i686 以降のすべての CPU にある (i686 のターゲットが前提)。
    let info = unsafe { __cpuid(1) };
    info.ecx & (1 << 23) != 0
}

/// 64 バイトの塊を分類する。
#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "x86", target_feature = "sse2")
))]
#[inline(always)]
pub(crate) fn classify(chunk: &[u8; CHUNK]) -> Masks {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::{
        __m128i, _mm_add_epi8, _mm_cmpeq_epi8, _mm_cmplt_epi8, _mm_loadu_si128, _mm_movemask_epi8,
        _mm_or_si128, _mm_set1_epi8,
    };
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::{
        __m128i, _mm_add_epi8, _mm_cmpeq_epi8, _mm_cmplt_epi8, _mm_loadu_si128, _mm_movemask_epi8,
        _mm_or_si128, _mm_set1_epi8,
    };
    let mut m = Masks {
        word: 0,
        sep: 0,
        high: 0,
    };
    // SAFETY: SSE2 はこのターゲットで常に使える (x86_64 の基本命令、x86 は cfg で確認)。
    // 読み込みは `chunk` (64 バイト) の範囲内の 16 バイトずつで、境界の揃っていない
    // 読み込み (`loadu`) を使う。
    unsafe {
        // 範囲の判定は、範囲の下端が -128 になるようにずらしてから符号付きで比較する
        // (SSE2 には符号無しの大小比較が無いため)。
        // 0x21..=0x7e → -128..=-35
        let word_off = _mm_set1_epi8(0x5f);
        let word_lim = _mm_set1_epi8(-34);
        // 0x09..=0x0d → -128..=-124
        let ctl_off = _mm_set1_epi8(0x77);
        let ctl_lim = _mm_set1_epi8(-123);
        let space = _mm_set1_epi8(b' ' as i8);
        for i in 0..4 {
            let v = _mm_loadu_si128(chunk.as_ptr().add(i * 16).cast::<__m128i>());
            let word = _mm_cmplt_epi8(_mm_add_epi8(v, word_off), word_lim);
            let sep = _mm_or_si128(
                _mm_cmplt_epi8(_mm_add_epi8(v, ctl_off), ctl_lim),
                _mm_cmpeq_epi8(v, space),
            );
            let shift = i * 16;
            m.word |= u64::from(_mm_movemask_epi8(word) as u16) << shift;
            m.sep |= u64::from(_mm_movemask_epi8(sep) as u16) << shift;
            m.high |= u64::from(_mm_movemask_epi8(v) as u16) << shift;
        }
    }
    m
}

/// 64 バイトの塊を分類する。
#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[inline(always)]
pub(crate) fn classify(chunk: &[u8; CHUNK]) -> Masks {
    use std::arch::aarch64::{
        uint8x16_t, vandq_u8, vceqq_u8, vcgeq_u8, vcleq_u8, vdupq_n_u8, vgetq_lane_u64, vld1q_u8,
        vorrq_u8, vpaddq_u8, vreinterpretq_u64_u8, vsubq_u8,
    };

    /// 16 バイトずつの比較結果 (各バイト 0 か 0xff) 4 つを 64 ビットのマスクにする。
    #[inline(always)]
    unsafe fn to_bits(v: [uint8x16_t; 4], weight: uint8x16_t) -> u64 {
        // SAFETY: NEON はこのターゲットで常に使える (cfg で確認)。レジスタ上の演算のみ。
        unsafe {
            let a = vpaddq_u8(vandq_u8(v[0], weight), vandq_u8(v[1], weight));
            let b = vpaddq_u8(vandq_u8(v[2], weight), vandq_u8(v[3], weight));
            let s = vpaddq_u8(a, b);
            let s = vpaddq_u8(s, s);
            vgetq_lane_u64::<0>(vreinterpretq_u64_u8(s))
        }
    }

    // SAFETY: NEON はこのターゲットで常に使える (cfg で確認)。読み込みは `chunk`
    // (64 バイト) の範囲内の 16 バイトずつ (`vld1q_u8` は境界の揃っていないアドレスも読める)。
    unsafe {
        const WEIGHTS: [u8; 16] = [1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128];
        let weight = vld1q_u8(WEIGHTS.as_ptr());
        let p = chunk.as_ptr();
        let v = [
            vld1q_u8(p),
            vld1q_u8(p.add(16)),
            vld1q_u8(p.add(32)),
            vld1q_u8(p.add(48)),
        ];
        let word = v.map(|x| vcleq_u8(vsubq_u8(x, vdupq_n_u8(0x21)), vdupq_n_u8(0x5d)));
        let sep = v.map(|x| {
            vorrq_u8(
                vcleq_u8(vsubq_u8(x, vdupq_n_u8(0x09)), vdupq_n_u8(4)),
                vceqq_u8(x, vdupq_n_u8(b' ')),
            )
        });
        let high = v.map(|x| vcgeq_u8(x, vdupq_n_u8(0x80)));
        Masks {
            word: to_bits(word, weight),
            sep: to_bits(sep, weight),
            high: to_bits(high, weight),
        }
    }
}

/// 64 バイトの塊を分類する (SIMD を使わない版)。
#[cfg(not(any(
    target_arch = "x86_64",
    all(target_arch = "x86", target_feature = "sse2"),
    all(target_arch = "aarch64", target_feature = "neon")
)))]
#[inline(always)]
pub(crate) fn classify(chunk: &[u8; CHUNK]) -> Masks {
    classify_scalar(chunk)
}

/// 64 バイトの塊を 1 バイトずつ分類する (SIMD の無いターゲット用。テストでは比較の基準)。
#[cfg_attr(
    any(
        target_arch = "x86_64",
        all(target_arch = "x86", target_feature = "sse2"),
        all(target_arch = "aarch64", target_feature = "neon")
    ),
    allow(dead_code, reason = "SIMD のあるターゲットではテストでだけ使う")
)]
#[inline(always)]
fn classify_scalar(chunk: &[u8; CHUNK]) -> Masks {
    let mut m = Masks {
        word: 0,
        sep: 0,
        high: 0,
    };
    for (i, &b) in chunk.iter().enumerate() {
        m.word |= u64::from(b.wrapping_sub(0x21) < 0x5e) << i;
        m.sep |= u64::from(b == b' ' || b.wrapping_sub(0x09) < 5) << i;
        m.high |= u64::from(b >= 0x80) << i;
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 バイトずつの状態機械 (基準)。
    fn naive(data: &[u8], mut in_word: bool) -> (u64, bool) {
        let mut words = 0;
        for &b in data {
            match b {
                0x21..=0x7e => {
                    words += u64::from(!in_word);
                    in_word = true;
                }
                b' ' | 0x09..=0x0d => in_word = false,
                _ => {}
            }
        }
        (words, in_word)
    }

    /// 簡単な擬似乱数 (xorshift)。
    fn rng(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    #[test]
    fn classify_matches_scalar_for_all_bytes() {
        for start in (0..256).step_by(CHUNK) {
            let chunk: [u8; CHUNK] = std::array::from_fn(|i| (start + i) as u8);
            assert_eq!(classify(&chunk), classify_scalar(&chunk), "start={start}");
        }
    }

    #[test]
    fn word_starts_matches_naive() {
        // 区切り・単語・中立のバイトを偏りを変えて混ぜる
        let alphabets: [&[u8]; 4] = [
            b" \t\n\x0b\x0c\rab~!",
            b" a\x00\x01\x7f\x80\xff",
            b"a\x00\x00\x00\x00 ",
            b"\x00\x80 \nzz",
        ];
        let mut seed = 0x1234_5678_9abc_def1u64;
        for alphabet in alphabets {
            for _ in 0..2000 {
                let chunk: [u8; CHUNK] = std::array::from_fn(|_| {
                    alphabet[(rng(&mut seed) % alphabet.len() as u64) as usize]
                });
                assert_eq!(classify(&chunk), classify_scalar(&chunk));
                for carry in [false, true] {
                    let mut in_word = u64::from(carry);
                    let n = word_starts(&classify(&chunk), &mut in_word);
                    let (words, state) = naive(&chunk, carry);
                    assert_eq!(
                        (u64::from(n), in_word),
                        (words, u64::from(state)),
                        "chunk={chunk:?} carry={carry}"
                    );
                }
            }
        }
    }

    #[test]
    fn count_word_starts_with_and_without_popcnt() {
        let mut seed = 0x0fed_cba9_8765_4321u64;
        let alphabet = b" \ta\x00\x80z\n";
        let data: Vec<u8> = (0..10_000)
            .map(|_| alphabet[(rng(&mut seed) % alphabet.len() as u64) as usize])
            .collect();
        for len in [0, 1, 63, 64, 65, 1000, data.len()] {
            let data = &data[..len];
            let expected = naive(data, true);
            let mut in_word = 1;
            let words = count_word_starts(data, &mut in_word, false);
            assert_eq!((words, in_word), (expected.0, u64::from(expected.1)));
            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            if has_popcnt() {
                let mut in_word = 1;
                let words = count_word_starts(data, &mut in_word, true);
                assert_eq!((words, in_word), (expected.0, u64::from(expected.1)));
            }
        }
    }

    #[test]
    fn word_starts_edge_cases() {
        let all_neutral = [0u8; CHUNK];
        for carry in [0, 1] {
            let mut in_word = carry;
            assert_eq!(word_starts(&classify(&all_neutral), &mut in_word), 0);
            assert_eq!(in_word, carry);
        }
        let all_word = [b'x'; CHUNK];
        let mut in_word = 0;
        assert_eq!(word_starts(&classify(&all_word), &mut in_word), 1);
        assert_eq!(in_word, 1);
        assert_eq!(word_starts(&classify(&all_word), &mut in_word), 0);
        let alternating: [u8; CHUNK] =
            std::array::from_fn(|i| if i % 2 == 0 { b'x' } else { b' ' });
        let mut in_word = 1;
        assert_eq!(word_starts(&classify(&alternating), &mut in_word), 31);
        assert_eq!(in_word, 0);
    }
}
