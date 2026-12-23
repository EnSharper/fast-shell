//! 非 ASCII を含む 64 バイトの塊を、UTF-8 としてまとめて検証・分類する処理 (x86-64 の AVX2)。
//!
//! 1 文字ずつデコードすると、文字の長さと分類の分岐の予測が外れて時間がかかる。ここでは隣り合う
//! 2 バイトの組を表で調べて正しい UTF-8 かを確かめ、文字数と単語の判定に要るビットマスクを作る。
//!
//! # 隣り合う 2 バイトの組の判定
//!
//! UTF-8 の誤りは、継続バイトの数の過不足と、2 バイト目の範囲の制限 (冗長・サロゲート・U+10FFFF を
//! 超える値) で、どれも隣り合う 2 バイトの 4 ビットずつの組み合わせで表せる。[`PairRule`] ごとに
//! 1 ビットを割り当て、4 ビットの値から「その規則に当てはまるビット」を引く表を作り、`pshufb` で
//! 引いた結果の AND をとると、32 個の組をまとめて調べられる (J. Keiser と D. Lemire の
//! "Validating UTF-8 In Less Than One Instruction Per Byte" (2021) の方法)。同じ方法で、単語の判定が
//! 特別な文字 (空白・印字できない文字) の候補も探す。
//!
//! # 1 文字ずつの処理に任せるもの
//!
//! まとめて扱うのは、すべての文字が正しい塊だけ。それ以外 (不正なバイト、glibc が受け付ける
//! U+10FFFF を超える並び) は、呼び出し側が 1 文字ずつ調べる。判定が特別な文字も、ここでは候補の位置を
//! 示すだけにして、分類の規則は [`crate::count`] の 1 か所だけに置く。

use std::arch::x86_64::{
    __m128i, __m256i, _mm256_add_epi8, _mm256_alignr_epi8, _mm256_and_si256,
    _mm256_broadcastsi128_si256, _mm256_cmpeq_epi8, _mm256_cmpgt_epi8, _mm256_loadu_si256,
    _mm256_movemask_epi8, _mm256_or_si256, _mm256_permute2x128_si256, _mm256_set1_epi8,
    _mm256_setzero_si256, _mm256_shuffle_epi8, _mm256_srli_epi16, _mm256_subs_epu8,
    _mm256_testz_si256, _mm256_xor_si256, _mm_loadu_si128,
};

use crate::classify::{Masks, CHUNK};

/// 64 バイトの塊の分類。ビット `i` が塊の `i` バイト目に対応する。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Utf8Block {
    /// 調べ終えたバイト数。塊の末尾で切れている文字を含まない (61〜64)。
    pub(crate) len: usize,
    /// 文字の先頭のバイト (`len` より前だけ)。
    pub(crate) starts: u64,
    /// 単語の判定に使う分類 (`len` より前だけ)。非 ASCII の文字は、すべてのバイトを単語を
    /// 構成するものとしている ([`Self::check`] の文字は呼び出し側で直す)。
    pub(crate) masks: Masks,
    /// 空白か印字できない文字かもしれない文字の、2 バイト目以降のどれか (`len` より前だけ)。
    /// これが立たない非 ASCII の文字は必ず単語を構成する。
    pub(crate) check: u64,
}

/// 隣り合う 2 バイト (前のバイト・後のバイト) の組の規則。
///
/// 前のバイトの上位・下位、後のバイトの上位・下位の 4 ビットの値の集合で表し、4 つとも当てはまる
/// 組が規則に合う。集合は 16 ビットの値で、ビット `n` が値 `n` を表す。
struct PairRule {
    first_hi: u16,
    first_lo: u16,
    second_hi: u16,
    second_lo: u16,
}

/// 4 ビットの値 `from..=to` の集合。
const fn nibbles(from: u32, to: u32) -> u16 {
    ((1u32 << (to + 1)) - (1u32 << from)) as u16
}

/// すべての 4 ビットの値。
const ANY: u16 = nibbles(0, 15);
/// 継続バイト (0x80..=0xbf) の上位 4 ビット。
const CONT: u16 = nibbles(0x8, 0xb);

/// 正しい UTF-8 には現れない組。最後の規則だけは、3 バイト目・4 バイト目なら正しい。
const INVALID: [PairRule; 8] = [
    // ASCII の後の継続バイト
    PairRule::new(nibbles(0, 7), ANY, CONT, ANY),
    // 先頭のバイトの後に継続バイトが無い
    PairRule::new(nibbles(0xc, 0xf), ANY, !CONT, ANY),
    // 0xc0・0xc1: 冗長な 2 バイト
    PairRule::new(1 << 0xc, nibbles(0, 1), CONT, ANY),
    // 0xe0 0x80..=0x9f: 冗長な 3 バイト
    PairRule::new(1 << 0xe, 1 << 0, nibbles(0x8, 0x9), ANY),
    // 0xed 0xa0..=0xbf: サロゲート
    PairRule::new(1 << 0xe, 1 << 0xd, nibbles(0xa, 0xb), ANY),
    // 0xf0 0x80..=0x8f: 冗長な 4 バイト。0xf5 以上: 大きすぎる値と使われないバイト
    PairRule::new(1 << 0xf, 1 << 0 | nibbles(5, 0xf), 1 << 0x8, ANY),
    // 0xf4 0x90 以上: U+10FFFF を超える値。0xf5 以上も同じ
    PairRule::new(1 << 0xf, nibbles(4, 0xf), nibbles(0x9, 0xb), ANY),
    // 継続バイトの後の継続バイト ([`CONT_PAIR`] のビット)
    PairRule::new(CONT, ANY, CONT, ANY),
];

/// [`INVALID`] の最後の規則のビット。
const CONT_PAIR: u8 = 0x80;

/// 空白か印字できない文字 (`classify_wide` が `Print` 以外を返す文字) かもしれない組。
/// 当てはまる文字が単語を構成することもある。
///
/// 最初の 3 つは U+2000..=U+207F (0xe2 0x80・0xe2 0x81 で始まる文字) の 2・3 バイト目で、2 バイト前が
/// 0xe2 のときだけ使う ([`AFTER_E2`])。引用符やダッシュは英文にもよく現れるので、当てはまらないように
/// 細かく分けている。
const SPECIAL: [PairRule; 8] = [
    // U+2000..=U+200A と U+2040..=U+204A
    PairRule::new(1 << 0x8, nibbles(0, 1), 1 << 0x8, nibbles(0, 0xa)),
    // U+2028・U+2029・U+202F・U+2060 (と U+2020・U+2068 など)
    PairRule::new(
        1 << 0x8,
        nibbles(0, 1),
        1 << 0xa,
        1 << 0 | 1 << 8 | 1 << 9 | 1 << 0xf,
    ),
    // U+205F (と U+201F)
    PairRule::new(1 << 0x8, nibbles(0, 1), 1 << 0x9, 1 << 0xf),
    // U+0080..=U+009F と U+00A0
    PairRule::new(1 << 0xc, 1 << 2, nibbles(0x8, 0x9), ANY),
    PairRule::new(1 << 0xc, 1 << 2, 1 << 0xa, 1 << 0),
    // U+1680 (と U+16BF まで)
    PairRule::new(1 << 0xe, 1 << 1, 1 << 0x9, 1 << 0xa),
    // U+3000 (と、最後の 2 バイトが 0x80 0x80 の他の文字)
    PairRule::new(1 << 0x8, 1 << 0, 1 << 0x8, 1 << 0),
    // U+FDD0..=U+FDEF (0xef 0xb7) と、下位 16 ビットが 0xfffe・0xffff の文字 (最後の 2 バイトが
    // 0xbf 0xbe・0xbf 0xbf)
    PairRule::new(
        1 << 0xb | 1 << 0xe,
        1 << 0xf,
        1 << 0xb,
        1 << 7 | 1 << 0xe | 1 << 0xf,
    ),
];

/// [`SPECIAL`] のうち、2 バイト前が 0xe2 のときだけ使う規則のビット。
const AFTER_E2: u8 = 0b111;

impl PairRule {
    const fn new(first_hi: u16, first_lo: u16, second_hi: u16, second_lo: u16) -> Self {
        PairRule {
            first_hi,
            first_lo,
            second_hi,
            second_lo,
        }
    }
}

/// 規則の組を `pshufb` の表にしたもの。各表の `n` 番目は、4 ビットの値 `n` が当てはまる規則のビット。
struct PairTables {
    first_hi: [u8; 16],
    first_lo: [u8; 16],
    second_hi: [u8; 16],
    second_lo: [u8; 16],
}

impl PairTables {
    const fn new(rules: &[PairRule; 8]) -> Self {
        let mut t = PairTables {
            first_hi: [0; 16],
            first_lo: [0; 16],
            second_hi: [0; 16],
            second_lo: [0; 16],
        };
        let mut r = 0;
        while r < 8 {
            let mut n = 0;
            while n < 16 {
                t.first_hi[n] |= ((rules[r].first_hi >> n & 1) as u8) << r;
                t.first_lo[n] |= ((rules[r].first_lo >> n & 1) as u8) << r;
                t.second_hi[n] |= ((rules[r].second_hi >> n & 1) as u8) << r;
                t.second_lo[n] |= ((rules[r].second_lo >> n & 1) as u8) << r;
                n += 1;
            }
            r += 1;
        }
        t
    }
}

static INVALID_TABLES: PairTables = PairTables::new(&INVALID);
static SPECIAL_TABLES: PairTables = PairTables::new(&SPECIAL);

/// 文字の境目から始まる 64 バイトの塊を調べる。正しい UTF-8 でなければ `None`。
///
/// 塊の末尾で切れている文字は、塊の中にある部分が正しければよい (その文字の手前までを `len` と
/// して返すので、残りは次の塊で確かめられる)。`WORDS` が偽なら文字数だけが要るものとして、
/// `masks` と `check` は求めない (0 にする)。
///
/// # Safety
///
/// AVX2 が使える CPU でだけ呼べる。
#[target_feature(enable = "avx2")]
#[inline]
// Rust 1.87 以降は `target_feature` の関数内で intrinsics を unsafe ブロック無しで呼べるが、
// MSRV (1.85) では必要になる
#[allow(
    unused_unsafe,
    reason = "MSRV 1.85 では intrinsics の呼び出しに unsafe が必要"
)]
pub(crate) unsafe fn scan_block<const WORDS: bool>(chunk: &[u8; CHUNK]) -> Option<Utf8Block> {
    // SAFETY: AVX2 が使えることは呼び出し側が保証する。読み込みは境界の
    // 揃っていない `loadu` で、塊からは `chunk[at..at + 32]` (`at` は 0・29・30・31・32) だけを読み、
    // 表からは 16 バイトの配列の全体を読む。
    unsafe {
        let p = chunk.as_ptr();
        let load = |at: usize| _mm256_loadu_si256(p.add(at).cast::<__m256i>());
        let set = |b: u8| _mm256_set1_epi8(b as i8);
        let v = [load(0), load(32)];
        let to_bits = |m: [__m256i; 2]| {
            u64::from(_mm256_movemask_epi8(m[0]) as u32)
                | u64::from(_mm256_movemask_epi8(m[1]) as u32) << 32
        };
        // 印字可能な ASCII と区切り (`classify` と同じ分類)。符号付きの比較を使うので、範囲の
        // 下端が -128 になるようにずらす
        let word = v.map(|x| _mm256_cmpgt_epi8(set(0xde), _mm256_add_epi8(x, set(0x5f))));
        let sep = v.map(|x| {
            _mm256_or_si256(
                _mm256_cmpgt_epi8(set(0x85), _mm256_add_epi8(x, set(0x77))),
                _mm256_cmpeq_epi8(x, set(b' ')),
            )
        });
        if _mm256_testz_si256(_mm256_or_si256(v[0], v[1]), set(0x80)) != 0 {
            let masks = if WORDS {
                Masks {
                    word: to_bits(word),
                    sep: to_bits(sep),
                    high: 0,
                }
            } else {
                NO_MASKS
            };
            return Some(Utf8Block {
                len: CHUNK,
                starts: u64::MAX,
                masks,
                check: 0,
            });
        }

        // 1・2・3 バイト前のバイトの列。塊の先頭は文字の境目なので、その前は 0 (ASCII) とみなせる
        let zero_low = _mm256_permute2x128_si256::<0x08>(v[0], v[0]);
        let prev1 = [_mm256_alignr_epi8::<15>(v[0], zero_low), load(31)];
        let prev2 = [_mm256_alignr_epi8::<14>(v[0], zero_low), load(30)];
        let prev3 = [_mm256_alignr_epi8::<13>(v[0], zero_low), load(29)];

        let low4 = set(0x0f);
        let lo = |x| _mm256_and_si256(x, low4);
        let hi = |x| _mm256_and_si256(_mm256_srli_epi16::<4>(x), low4);
        let table = |t: &[u8; 16]| {
            _mm256_broadcastsi128_si256(_mm_loadu_si128(t.as_ptr().cast::<__m128i>()))
        };
        let and3 = |a, b, c| _mm256_and_si256(_mm256_and_si256(a, b), c);

        let t = &INVALID_TABLES;
        let (first_hi, first_lo, second_hi) =
            (table(&t.first_hi), table(&t.first_lo), table(&t.second_hi));
        let mut wrong = _mm256_setzero_si256();
        for i in 0..2 {
            // INVALID は後のバイトの下位 4 ビットによらない
            let pair = and3(
                _mm256_shuffle_epi8(first_hi, hi(prev1[i])),
                _mm256_shuffle_epi8(first_lo, lo(prev1[i])),
                _mm256_shuffle_epi8(second_hi, hi(v[i])),
            );
            // 3 バイト目・4 バイト目 (2 バイト前が 0xe0 以上か 3 バイト前が 0xf0 以上) では、
            // 「継続バイトの後の継続バイト」が誤りではなく必須になる。飽和減算の結果の
            // 最上位ビットは、元の値が 0xe0 (0xf0) 以上のときだけ立つ
            let third_or_fourth = _mm256_or_si256(
                _mm256_subs_epu8(prev2[i], set(0xe0 - 0x80)),
                _mm256_subs_epu8(prev3[i], set(0xf0 - 0x80)),
            );
            let expected = _mm256_and_si256(third_or_fourth, set(CONT_PAIR));
            wrong = _mm256_or_si256(wrong, _mm256_xor_si256(pair, expected));
        }
        if _mm256_testz_si256(wrong, wrong) == 0 {
            return None;
        }

        // 末尾で切れている文字を除く (正しい塊では、当てはまるのは多くても 1 つ)。
        // `chunk` が写像したファイルなら、`load` で読んだ後に内容が変わっていて、2 つ以上当てはまる
        // こともある。その場合も `cut` は 6 以下なので、`len` は 58 以上で、シフトの量も 64 未満になる
        let cut = 3 * usize::from(chunk[61] >= 0xf0)
            + 2 * usize::from(chunk[62] >= 0xe0)
            + usize::from(chunk[63] >= 0xc0);
        let keep = u64::MAX >> cut;
        // 継続バイト (符号付きで -64 未満) 以外
        let starts = to_bits(v.map(|x| _mm256_cmpgt_epi8(x, set(0xbf)))) & keep;
        if !WORDS {
            return Some(Utf8Block {
                len: CHUNK - cut,
                starts,
                masks: NO_MASKS,
                check: 0,
            });
        }

        let t = &SPECIAL_TABLES;
        let (first_hi, first_lo, second_hi, second_lo) = (
            table(&t.first_hi),
            table(&t.first_lo),
            table(&t.second_hi),
            table(&t.second_lo),
        );
        let ordinary = std::array::from_fn(|i| {
            let special = and3(
                _mm256_shuffle_epi8(first_hi, hi(prev1[i])),
                _mm256_shuffle_epi8(first_lo, lo(prev1[i])),
                _mm256_and_si256(
                    _mm256_shuffle_epi8(second_hi, hi(v[i])),
                    _mm256_shuffle_epi8(second_lo, lo(v[i])),
                ),
            );
            let applicable =
                _mm256_or_si256(_mm256_cmpeq_epi8(prev2[i], set(0xe2)), set(!AFTER_E2));
            // 当てはまる規則が無ければ 0xff
            _mm256_cmpeq_epi8(
                _mm256_and_si256(special, applicable),
                _mm256_setzero_si256(),
            )
        });
        let high = to_bits(v) & keep;
        Some(Utf8Block {
            len: CHUNK - cut,
            starts,
            masks: Masks {
                word: (to_bits(word) & keep) | high,
                sep: to_bits(sep) & keep,
                high,
            },
            check: !to_bits(ordinary) & keep,
        })
    }
}

/// `WORDS` が偽のときの分類。
const NO_MASKS: Masks = Masks {
    word: 0,
    sep: 0,
    high: 0,
};
