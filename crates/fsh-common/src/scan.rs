//! バイトの探索 (`memchr` / `memchr2` / `memchr3` 相当)。
//!
//! - [`find`] / [`find_in`]: 1 種類のバイトの最初の位置。
//! - [`find_set`] / [`find_set_in`]: バイトの集合 (定数の配列) のいずれかの最初の位置。
//! - [`PairScanner`]: 2 種類のバイトの位置を前から順に返す (短いフィールドが続く場合向け)。
//! - [`MaskFinder`]: [`find_set`] と同じ探索を、調べた結果を覚えて続ける (短い行が続く場合向け)。
//! - [`RevScanner`]: 1 バイトか 2 バイトの並びの位置を後ろから順に返す。
//!
//! [`find`] 系は 16 バイトずつ SIMD (x86 / x86-64 は SSE2、AArch64 は NEON) で比較し、該当する
//! 位置のビットマスクの最下位のビットから位置を求める。SIMD が無い環境 (SSE2 を無効にした
//! i686 など) では 8 バイトずつ SWAR で調べる ([`portable`])。`*_in` 版は探す範囲の後ろも
//! バッファの中ならブロック単位のまま読み (結果には含めない)、行が短い場合でも 1 バイトずつは
//! 調べない。バッファの末尾に届くブロックだけは一時的な配列に写して調べる。
//!
//! いずれも呼び出し側のクレートでインライン展開されるよう `#[inline]` を付けている
//! (集合の要素数はコンパイル時の定数にして、比較の回数を展開させる)。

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

    /// 一度に調べるバイト数。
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

    /// 一度に調べるバイト数。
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
    pub use super::portable::{CHUNK, STRIDE};

    /// `chunk` のうち `set` のいずれかと等しい位置のビット (最下位の立ったビットだけが正確)。
    #[inline(always)]
    pub fn mask<const N: usize>(chunk: &[u8; CHUNK], set: [u8; N]) -> u64 {
        super::portable::mask(chunk, set)
    }
}

/// `buf[start..start + len]` の中で `mask` が示す最初の位置 (`start` からの距離)。
///
/// `mask` は `C` バイトのうち該当する位置に、1 バイトあたり `stride` ビットの範囲でビットを
/// 立てる (最下位の立ったビットが最初の位置を正しく表せばよく、それより上位のビットには
/// 誤検出があってもよい)。`start + len` より後ろの位置のビットは捨てる。
#[inline(always)]
fn scan_in<const C: usize, F: Fn(&[u8; C]) -> u64>(
    buf: &[u8],
    start: usize,
    len: usize,
    stride: u32,
    mask: F,
) -> Option<usize> {
    if start > buf.len() || len > buf.len() - start {
        out_of_range(start, len, buf.len());
    }
    let stop = start + len;
    let mut i = start;
    while i < stop {
        let m = match buf.get(i..i + C) {
            Some(chunk) => mask(chunk.try_into().expect("C バイト")),
            None => {
                // バッファの末尾に届くブロック。ここでは `stop - i < C` なので、埋めた部分の
                // ビットは下で捨てられる (埋める値は何でもよい)。
                let mut chunk = [0; C];
                chunk[..buf.len() - i].copy_from_slice(&buf[i..]);
                mask(&chunk)
            }
        };
        let valid = stop - i;
        let m = if valid < C {
            m & ((1u64 << (valid as u32 * stride)) - 1)
        } else {
            m
        };
        if m != 0 {
            return Some(i - start + (m.trailing_zeros() / stride) as usize);
        }
        i += C;
    }
    None
}

/// [`scan_in`] の範囲がバッファを超える場合のパニック。
#[cold]
#[inline(never)]
#[track_caller]
fn out_of_range(start: usize, len: usize, buf_len: usize) -> ! {
    panic!("範囲 {start} + {len} がバッファの長さ {buf_len} を超える")
}

/// `hay` の中で `mask` が示す最初の位置 ([`scan_in`] の、範囲がスライス全体の場合)。
#[inline(always)]
fn scan<const C: usize, F: Fn(&[u8; C]) -> u64>(hay: &[u8], stride: u32, mask: F) -> Option<usize> {
    let mut chunks = hay.chunks_exact(C);
    let mut base = 0;
    for chunk in &mut chunks {
        let m = mask(chunk.try_into().expect("C バイト"));
        if m != 0 {
            return Some(base + (m.trailing_zeros() / stride) as usize);
        }
        base += C;
    }
    let rest = chunks.remainder();
    if rest.is_empty() {
        return None;
    }
    let mut chunk = [0; C];
    chunk[..rest.len()].copy_from_slice(rest);
    let m = mask(&chunk) & ((1u64 << (rest.len() as u32 * stride)) - 1);
    (m != 0).then(|| base + (m.trailing_zeros() / stride) as usize)
}

/// `hay` の中で最初の `a` の位置。
#[inline]
pub fn find(a: u8, hay: &[u8]) -> Option<usize> {
    find_set(hay, &[a])
}

/// `buf[start..start + len]` の中で最初の `a` の位置 (`start` からの距離)。
///
/// `buf` の `start + len` より後ろも読むことがある (結果には含めない)。
///
/// # Panics
///
/// `start + len` が `buf.len()` を超える場合 (あふれる場合を含む)。
#[inline]
pub fn find_in(a: u8, buf: &[u8], start: usize, len: usize) -> Option<usize> {
    find_set_in(buf, start, len, &[a])
}

/// `hay` の中で `set` のいずれかのバイトが最初に現れる位置。
#[inline]
pub fn find_set<const N: usize>(hay: &[u8], set: &[u8; N]) -> Option<usize> {
    let set = *set;
    scan(hay, imp::STRIDE, |c: &[u8; imp::CHUNK]| imp::mask(c, set))
}

/// `buf[start..start + len]` の中で `set` のいずれかのバイトが最初に現れる位置
/// (`start` からの距離)。
///
/// `buf` の `start + len` より後ろも読むことがある (結果には含めない)。
///
/// # Panics
///
/// `start + len` が `buf.len()` を超える場合 (あふれる場合を含む)。
#[inline]
pub fn find_set_in<const N: usize>(
    buf: &[u8],
    start: usize,
    len: usize,
    set: &[u8; N],
) -> Option<usize> {
    let set = *set;
    scan_in(buf, start, len, imp::STRIDE, |c: &[u8; imp::CHUNK]| {
        imp::mask(c, set)
    })
}

/// SIMD を使わない版 (SWAR)。
///
/// SIMD が無い環境では [`find`] 系がこれを使う。SIMD のある環境でも同じ結果を返すので、
/// テストや比較に使える。
pub mod portable {
    /// 一度に調べるバイト数。
    pub const CHUNK: usize = 8;
    /// マスクの 1 バイトあたりのビット数。
    pub const STRIDE: u32 = 8;

    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;

    /// `word` のうち 0 のバイトに最上位ビットを立てる。最下位の立ったビットは正確
    /// (それより上位のバイトには桁借りによる誤検出がありうる)。
    #[inline(always)]
    fn zero_bytes(word: u64) -> u64 {
        word.wrapping_sub(LO) & !word & HI
    }

    /// 8 バイトのうち `set` のいずれかと等しいバイトの最上位ビットを立てる
    /// (最下位の立ったビットだけが正確)。
    #[inline(always)]
    pub fn mask<const N: usize>(chunk: &[u8; CHUNK], set: [u8; N]) -> u64 {
        let word = u64::from_le_bytes(*chunk);
        set.iter()
            .fold(0, |m, &b| m | zero_bytes(word ^ (LO * u64::from(b))))
    }

    /// [`super::find_set`] の SWAR 版。
    #[inline]
    pub fn find_set<const N: usize>(hay: &[u8], set: &[u8; N]) -> Option<usize> {
        let set = *set;
        super::scan(hay, STRIDE, |c: &[u8; CHUNK]| mask(c, set))
    }

    /// [`super::find_set_in`] の SWAR 版。
    #[inline]
    pub fn find_set_in<const N: usize>(
        buf: &[u8],
        start: usize,
        len: usize,
        set: &[u8; N],
    ) -> Option<usize> {
        let set = *set;
        super::scan_in(buf, start, len, STRIDE, |c: &[u8; CHUNK]| mask(c, set))
    }

    /// 64 バイトのうち `set` のいずれかと等しいバイトの位置のビットを立てる
    /// ([`super::PairScanner`] などで SSE2 が無い環境で使う)。
    #[inline(always)]
    pub fn mask64<const N: usize>(block: &[u8; 64], set: [u8; N]) -> u64 {
        // 16 バイトずつ組み立てる (64 バイトを一度に組み立てるより速い)
        let mut m = 0u64;
        for (j, part) in block.chunks_exact(16).enumerate() {
            let mut bits = 0u16;
            for (i, &c) in part.iter().enumerate() {
                let hit = set.iter().fold(false, |hit, &b| hit | (c == b));
                bits |= u16::from(hit) << i;
            }
            m |= u64::from(bits) << (j * 16);
        }
        m
    }
}

/// [`PairScanner`]・[`MaskFinder`]・[`RevScanner`] のブロックの長さ。
const BLOCK: usize = 64;

/// `a` か `b` の位置を前から順に返す。
///
/// 64 バイトごとに該当する位置のビットマスクを作り、ビットを順に取り出す。探索の結果を
/// 待たずに次のブロックを調べられるため、短いフィールドが続く場合に区切りごとに
/// [`find_set`] を呼ぶより速い (x86 / x86-64 では SSE2 でマスクを作る)。
#[derive(Debug, Clone)]
pub struct PairScanner<'a> {
    hay: &'a [u8],
    a: u8,
    b: u8,
    /// 調べているブロックの先頭。
    base: usize,
    /// ブロック内でまだ返していない位置のビット。
    mask: u64,
}

impl<'a> PairScanner<'a> {
    /// `hay` の先頭から探す。
    #[inline]
    pub fn new(hay: &'a [u8], a: u8, b: u8) -> Self {
        let mut s = PairScanner {
            hay,
            a,
            b,
            base: 0,
            mask: 0,
        };
        s.seek(0);
        s
    }

    /// 位置 `pos` 以降を探すようにする。
    #[inline]
    pub fn seek(&mut self, pos: usize) {
        self.base = pos - pos % BLOCK;
        self.mask = if self.base < self.hay.len() {
            self.block_mask() & (u64::MAX << (pos - self.base))
        } else {
            0
        };
    }

    /// 次の位置。
    #[inline]
    pub fn next_pos(&mut self) -> Option<usize> {
        loop {
            if self.mask != 0 {
                let i = self.mask.trailing_zeros() as usize;
                self.mask &= self.mask - 1;
                return Some(self.base + i);
            }
            if self.base + BLOCK >= self.hay.len() {
                return None;
            }
            self.base += BLOCK;
            self.mask = self.block_mask();
        }
    }

    #[inline(always)]
    fn block_mask(&self) -> u64 {
        match self.hay.get(self.base..self.base + BLOCK) {
            Some(block) => mask64(block.try_into().expect("ブロック"), [self.a, self.b]),
            None => pair_mask_scalar(&self.hay[self.base..], self.a, self.b),
        }
    }
}

/// [`find_set`] と同じ探索を、調べたブロックの結果を覚えて続ける。
///
/// 64 バイトごとに `set` のバイトの位置のビットマスクを作り、次の探索が同じブロックから
/// 始まるなら作り直さない。短い行や短い単語が続く場合に、行ごとに [`find_set`] を呼ぶより速い。
///
/// 調べるデータは借用せずに呼び出しごとに渡す (データを持つ構造体の中に置ける)。覚えた結果を
/// 使うので、**渡すデータの中身や長さを変えたら [`MaskFinder::reset`] を呼ぶこと**
/// (呼ばないと古い位置を返す。メモリの安全性には関わらない)。
#[derive(Debug, Clone)]
pub struct MaskFinder<const N: usize> {
    set: [u8; N],
    /// 調べたブロックの先頭 ([`NO_BLOCK`] ならまだ無い)。
    base: usize,
    /// ブロックの中で `set` のバイトがある位置のビット。
    mask: u64,
}

/// [`MaskFinder::base`] の、調べたブロックが無いことを表す値。スライスの長さは
/// `isize::MAX` 以下なので、どの位置もこのブロックには入らない。
const NO_BLOCK: usize = 1 << (usize::BITS - 1);

impl<const N: usize> MaskFinder<N> {
    /// `set` のいずれかのバイトを探す。
    #[inline]
    pub fn new(set: [u8; N]) -> Self {
        MaskFinder {
            set,
            base: NO_BLOCK,
            mask: 0,
        }
    }

    /// 覚えた結果を捨てる (渡すデータが変わったときに呼ぶ)。
    #[inline]
    pub fn reset(&mut self) {
        self.base = NO_BLOCK;
    }

    /// `hay` の `pos` 以降で最初に現れる位置 (`hay` の先頭からの距離)。
    #[inline(always)]
    pub fn find_from(&mut self, hay: &[u8], pos: usize) -> Option<usize> {
        let mut skip = pos.wrapping_sub(self.base);
        if skip >= BLOCK {
            if pos >= hay.len() {
                return None;
            }
            skip = pos % BLOCK;
            self.load(hay, pos - skip);
        }
        let mut m = self.mask & (u64::MAX << skip);
        while m == 0 {
            let next = self.base + BLOCK;
            if next >= hay.len() {
                return None;
            }
            self.load(hay, next);
            m = self.mask;
        }
        Some(self.base + m.trailing_zeros() as usize)
    }

    /// `base` から始まるブロックを調べる。
    #[inline(always)]
    fn load(&mut self, hay: &[u8], base: usize) {
        self.base = base;
        self.mask = match hay.get(base..base + BLOCK) {
            Some(block) => mask64(block.try_into().expect("ブロック"), self.set),
            None => mask_tail(&hay[base..], self.set),
        };
    }
}

/// 64 バイト未満の末尾の部分のマスク ([`mask64`] と同じ)。
#[inline(never)]
fn mask_tail<const N: usize>(part: &[u8], set: [u8; N]) -> u64 {
    let mut block = [0; BLOCK];
    block[..part.len()].copy_from_slice(part);
    mask64(&block, set) & ((1 << part.len()) - 1)
}

/// `a` (`b` があれば `a` の直後に `b` が続くところ) の位置を後ろから順に返す。
///
/// [`PairScanner`] と同じく 64 バイトごとのビットマスクから取り出すので、短い行が続く場合に
/// 1 つずつ `memrchr` で探すより速い。
#[derive(Debug, Clone)]
pub struct RevScanner<'a> {
    hay: &'a [u8],
    a: u8,
    b: Option<u8>,
    /// 調べているブロックの先頭 (これより前はまだ調べていない)。
    base: usize,
    /// ブロック内でまだ返していない位置のビット。
    mask: u64,
}

impl<'a> RevScanner<'a> {
    /// `hay` の末尾から探す。
    #[inline]
    pub fn new(hay: &'a [u8], a: u8, b: Option<u8>) -> Self {
        // `b` を探すときは、`a` の位置の 1 つ後ろも `hay` の中でなければならない
        let len = hay.len().saturating_sub(usize::from(b.is_some()));
        let base = len - len % BLOCK;
        let mut mask = mask_tail(&hay[base..len], [a]);
        if let Some(b) = b {
            mask &= mask_tail(&hay[(base + 1).min(hay.len())..], [b]);
        }
        RevScanner {
            hay,
            a,
            b,
            base,
            mask,
        }
    }
}

impl Iterator for RevScanner<'_> {
    type Item = usize;

    #[inline(always)]
    fn next(&mut self) -> Option<usize> {
        while self.mask == 0 {
            self.base = self.base.checked_sub(BLOCK)?;
            // ブロックの後ろに 1 バイト以上ある (`new` を参照) か、`b` が無い
            let block = |at: usize| -> &[u8; BLOCK] {
                self.hay[at..at + BLOCK].try_into().expect("ブロック")
            };
            self.mask = mask64(block(self.base), [self.a]);
            if let Some(b) = self.b {
                self.mask &= mask64(block(self.base + 1), [b]);
            }
        }
        let i = (BLOCK - 1) - self.mask.leading_zeros() as usize;
        self.mask ^= 1 << i;
        Some(self.base + i)
    }
}

/// `block` のうち `set` のいずれかと等しいバイトの位置のビットを立てる。
#[cfg(all(
    any(target_arch = "x86", target_arch = "x86_64"),
    target_feature = "sse2"
))]
#[inline(always)]
pub fn mask64<const N: usize>(block: &[u8; BLOCK], set: [u8; N]) -> u64 {
    let mut m = 0u64;
    for (j, chunk) in block.chunks_exact(imp::CHUNK).enumerate() {
        m |= imp::mask(chunk.try_into().expect("CHUNK バイト"), set) << (j * imp::CHUNK);
    }
    m
}

/// `block` のうち `set` のいずれかと等しいバイトの位置のビットを立てる。
#[cfg(not(all(
    any(target_arch = "x86", target_arch = "x86_64"),
    target_feature = "sse2"
)))]
#[inline(always)]
pub fn mask64<const N: usize>(block: &[u8; BLOCK], set: [u8; N]) -> u64 {
    portable::mask64(block, set)
}

/// 64 バイト未満の末尾の部分のマスク。
fn pair_mask_scalar(part: &[u8], a: u8, b: u8) -> u64 {
    part.iter()
        .enumerate()
        .fold(0, |m, (i, &c)| m | (u64::from((c == a) | (c == b)) << i))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive(hay: &[u8], set: &[u8]) -> Option<usize> {
        hay.iter().position(|c| set.contains(c))
    }

    /// xorshift の乱数。
    fn rng(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    /// SIMD 版と SWAR 版の `find_set_in` を、素朴な探索と比べる。
    fn check_set_in<const N: usize>(buf: &[u8], start: usize, len: usize, set: &[u8; N]) {
        let want = naive(&buf[start..start + len], set);
        let ctx = || format!("set {set:?} start {start} len {len} buf {buf:?}");
        assert_eq!(find_set_in(buf, start, len, set), want, "{}", ctx());
        assert_eq!(
            portable::find_set_in(buf, start, len, set),
            want,
            "{}",
            ctx()
        );
        if start + len == buf.len() {
            assert_eq!(find_set(&buf[start..], set), want, "{}", ctx());
            assert_eq!(portable::find_set(&buf[start..], set), want, "{}", ctx());
        }
        assert_eq!(find_set(&buf[start..start + len], set), want, "{}", ctx());
        assert_eq!(
            portable::find_set(&buf[start..start + len], set),
            want,
            "{}",
            ctx()
        );
        if N == 1 {
            assert_eq!(find_in(set[0], buf, start, len), want, "{}", ctx());
            assert_eq!(find(set[0], &buf[start..start + len]), want, "{}", ctx());
        }
    }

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
                for len in [0, 1, 3, 7, 8, 9, 15, 16, 17, 40, 300] {
                    let len = len.min(300 - start);
                    check_set_in(&hay, start, len, b"\n");
                    check_set_in(&hay, start, len, b"\t\x08\n");
                    check_set_in(&hay, start, len, b" \t\x08\n");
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
            check_set_in(&hay, 0, 40, &[a]);
            check_set_in(&hay, 3, 18, &[a]);
            check_set_in(&hay, 22, 18, &[a]);
        }
    }

    /// 桁借りによる誤検出を起こしやすいバイト (探すバイトの前後と 0x00・0x7f・0x80・0xff) を
    /// 並べた乱数のデータで、長さと範囲を変えて調べる。
    #[test]
    fn find_matches_naive_random() {
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let sets: [[u8; 2]; 4] = [*b"\n\t", [0, 0xff], [0x80, 0x01], *b"xx"];
        for set in sets {
            let alphabet = [
                set[0],
                set[1],
                set[0].wrapping_add(1),
                set[1].wrapping_sub(1),
                0,
                0x7f,
                0x80,
                0xff,
                b'q',
            ];
            for len in 0..80 {
                for _ in 0..30 {
                    let buf: Vec<u8> = (0..len)
                        .map(|_| {
                            let r = rng(&mut state);
                            // 探すバイトは少なめにする
                            if r % 4 == 0 {
                                alphabet[(r / 4 % 2) as usize]
                            } else {
                                alphabet[2 + (r / 4 % 7) as usize]
                            }
                        })
                        .collect();
                    for start in 0..=len.min(9) {
                        for end in [start, start + 1, start + 8, start + 17, len] {
                            let end = end.min(len);
                            check_set_in(&buf, start, end - start, &set);
                            check_set_in(&buf, start, end - start, &[set[0]]);
                        }
                    }
                }
            }
        }
    }

    #[test]
    #[should_panic(expected = "バッファの長さ")]
    fn find_in_out_of_range_panics() {
        find_in(0, &[1u8; 10], 0, 20);
    }

    #[test]
    #[should_panic(expected = "バッファの長さ")]
    fn find_set_in_overflow_panics() {
        find_set_in(&[1u8; 10], 5, usize::MAX, b"ab");
    }

    #[test]
    #[should_panic(expected = "バッファの長さ")]
    fn portable_find_set_in_out_of_range_panics() {
        portable::find_set_in(&[1u8; 10], 3, 8, b"a");
    }

    #[test]
    fn swar_set_mask() {
        let set = *b" \t\x08\n";
        for c in 0..=255u8 {
            for k in 0..8 {
                let mut word = [b'x'; 8];
                word[k] = c;
                let m = portable::mask(&word, set);
                let expected = set.contains(&c).then_some(k);
                assert_eq!(
                    (m != 0).then(|| (m.trailing_zeros() / 8) as usize),
                    expected
                );
                // 最下位の位置は、前後のバイトによらず正確
                let mut word = [c.wrapping_add(1); 8];
                word[k] = c;
                let m = portable::mask(&word, [c]);
                assert_eq!(m.trailing_zeros() / 8, k as u32);
            }
        }
        // 複数あれば最初の位置
        let m = portable::mask(b"ab\n\x08 \tcd", set);
        assert_eq!(m.trailing_zeros() / 8, 2);
    }

    const PAIRS: [(u8, u8); 4] = [(b'\n', b'\t'), (0, 0xff), (0x80, 0x01), (b'x', b'x')];

    #[test]
    fn pair_scanner_matches_naive() {
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        for len in [0, 1, 63, 64, 65, 127, 128, 200, 1000] {
            for (a, b) in PAIRS {
                for _ in 0..20 {
                    let hay: Vec<u8> = (0..len)
                        .map(|_| [a, b, b'q', 0x7f, 0x80][(rng(&mut state) % 5) as usize])
                        .collect();
                    let expected: Vec<usize> =
                        (0..len).filter(|&i| hay[i] == a || hay[i] == b).collect();
                    let mut s = PairScanner::new(&hay, a, b);
                    let got: Vec<usize> = std::iter::from_fn(|| s.next_pos()).collect();
                    assert_eq!(got, expected);
                    assert_eq!(s.next_pos(), None);
                    // 途中の位置から探し直す
                    for from in [0, 1, 5, 63, 64, 70, len] {
                        if from > len {
                            continue;
                        }
                        let mut s = PairScanner::new(&hay, a, b);
                        s.seek(from);
                        let got: Vec<usize> = std::iter::from_fn(|| s.next_pos()).collect();
                        let want: Vec<usize> =
                            expected.iter().copied().filter(|&i| i >= from).collect();
                        assert_eq!(got, want, "len {len} from {from}");
                    }
                }
            }
        }
    }

    /// SIMD 版と SWAR 版のマスクを、乱数のブロックで 1 バイトずつの版と比べる。
    #[test]
    fn pair_mask_matches_scalar() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        for (a, b) in PAIRS {
            for _ in 0..500 {
                let block: [u8; BLOCK] = std::array::from_fn(|_| {
                    [a, b, b'q', 0x7f, 0x80, 0xff][(rng(&mut state) % 6) as usize]
                });
                let want = pair_mask_scalar(&block, a, b);
                assert_eq!(portable::mask64(&block, [a, b]), want);
                assert_eq!(mask64(&block, [a, b]), want);
            }
        }
    }

    /// `MaskFinder` を、前に進む・戻る・データを変える場合を含めて素朴な探索と比べる。
    fn check_finder<const N: usize>(state: &mut u64, set: [u8; N]) {
        let mut finder = MaskFinder::new(set);
        for len in [0, 1, 63, 64, 65, 127, 128, 200, 1000] {
            for sparse in [2, 100] {
                let hay: Vec<u8> = (0..len)
                    .map(|_| match rng(state) as usize % (N * sparse) {
                        k if k < N => set[k],
                        k => [b'q', 0, 0x7f, 0x80, 0xff][k % 5],
                    })
                    .collect();
                let want = |pos: usize| naive(&hay[pos..], &set).map(|i| pos + i);
                finder.reset();
                for pos in 0..=len {
                    assert_eq!(
                        finder.find_from(&hay, pos),
                        want(pos),
                        "len {len} pos {pos}"
                    );
                }
                for _ in 0..200 {
                    let pos = rng(state) as usize % (len + 1);
                    assert_eq!(
                        finder.find_from(&hay, pos),
                        want(pos),
                        "len {len} pos {pos}"
                    );
                }
            }
        }
    }

    #[test]
    fn mask_finder_matches_naive() {
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        check_finder(&mut state, *b"\n");
        check_finder(&mut state, *b"\t\x08\n");
        check_finder(&mut state, [0xfe, b'\t', b'\n', b'\r']);
    }

    #[test]
    fn rev_scanner_matches_naive() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        for len in (0..200).chain([1000]) {
            for (a, b) in PAIRS {
                let hay: Vec<u8> = (0..len)
                    .map(|_| [a, b, a, b, b'q', 0][(rng(&mut state) % 6) as usize])
                    .collect();
                let single: Vec<usize> = (0..len).rev().filter(|&i| hay[i] == a).collect();
                let pair: Vec<usize> = single
                    .iter()
                    .copied()
                    .filter(|&i| hay.get(i + 1) == Some(&b))
                    .collect();
                let got: Vec<usize> = RevScanner::new(&hay, a, None).collect();
                assert_eq!(got, single, "len {len}");
                let got: Vec<usize> = RevScanner::new(&hay, a, Some(b)).collect();
                assert_eq!(got, pair, "len {len}");
            }
        }
    }
}
