//! 入力のバッファを変換・削除・圧縮する処理 (ホットパス)。
//!
//! どれもバッファをその場で書き換え、残った長さを返す。圧縮の状態 (直前に出力したバイト) は
//! バッファをまたいで引き継ぐ。
//!
//! x86 / x86-64 で AVX2 が使える場合は 32 バイトずつ処理する。削除・圧縮では、対象のバイトの位置を
//! ビットマスクにし、8 バイトごとに `pshufb` で残すバイトを前に詰める。
//! それ以外の環境では 256 要素の表で 1 バイトずつ処理する。

use crate::spec::{ByteSet, Plan, N_CHARS};

/// 一度に調べるバイト数。
const BLOCK: usize = 32;

/// [`Plan`] に従ってバッファを処理する。
pub struct Filter {
    plan: Plan,
    /// 削除の集合の要素が少ない場合の要素の一覧 (比較で探す)。
    delete_few: Option<Vec<u8>>,
    /// 直前に出力したバイト (無ければ `None`)。圧縮で使う。
    prev: Option<u8>,
}

impl Filter {
    pub fn new(plan: Plan) -> Self {
        let delete_few = match &plan {
            Plan::Delete(set) | Plan::DeleteSqueeze { delete: set, .. } => few_members(set),
            _ => None,
        };
        Filter {
            plan,
            delete_few,
            prev: None,
        }
    }

    /// `buf` を処理し、出力する長さを返す (先頭からその長さが出力になる)。
    pub fn process(&mut self, buf: &mut [u8]) -> usize {
        match &self.plan {
            Plan::Translate { table, squeeze } => {
                translate(buf, table);
                match squeeze {
                    Some(set) => squeeze_repeats(buf, set, &mut self.prev),
                    None => buf.len(),
                }
            }
            Plan::Delete(set) => delete(buf, set, self.delete_few.as_deref()),
            Plan::DeleteSqueeze {
                delete: del,
                squeeze,
            } => {
                let n = delete(buf, del, self.delete_few.as_deref());
                squeeze_repeats(&mut buf[..n], squeeze, &mut self.prev)
            }
            Plan::Squeeze(set) => squeeze_repeats(buf, set, &mut self.prev),
        }
    }
}

/// 集合の要素が 4 個以下なら、その一覧を返す。
fn few_members(set: &ByteSet) -> Option<Vec<u8>> {
    let members: Vec<u8> = (0..N_CHARS).filter(|&i| set[i]).map(|i| i as u8).collect();
    (members.len() <= 4).then_some(members)
}

/// 変換表で 1 バイトずつ置き換える。
fn translate(buf: &mut [u8], table: &[u8; N_CHARS]) {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if simd::translate(buf, table) {
        return;
    }
    translate_scalar(buf, table);
}

fn translate_scalar(buf: &mut [u8], table: &[u8; N_CHARS]) {
    for b in buf {
        *b = table[usize::from(*b)];
    }
}

/// ブロックに `members` のいずれかが含まれるか (自動ベクトル化される形で書く)。
#[inline(always)]
fn block_has_any(block: &[u8], members: &[u8]) -> bool {
    let mut found = false;
    for &m in members {
        found |= block.iter().fold(false, |acc, &b| acc | (b == m));
    }
    found
}

/// 集合に含まれるバイトを取り除き、残りを詰める。残りの長さを返す。
fn delete(buf: &mut [u8], set: &ByteSet, few: Option<&[u8]>) -> usize {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if let Some(n) = simd::delete(buf, set) {
        return n;
    }
    let len = buf.len();
    let mut w = 0;
    let mut r = 0;
    if let Some(members) = few {
        // 削除するバイトが無いブロックはまとめて移す
        while r + BLOCK <= len {
            if block_has_any(&buf[r..r + BLOCK], members) {
                w = delete_range(buf, set, r, r + BLOCK, w);
            } else {
                if w != r {
                    buf.copy_within(r..r + BLOCK, w);
                }
                w += BLOCK;
            }
            r += BLOCK;
        }
    }
    delete_range(buf, set, r, len, w)
}

/// `buf[start..end]` のうち集合に含まれないバイトを `buf[w..]` に詰める。新しい `w` を返す。
#[inline(always)]
fn delete_range(buf: &mut [u8], set: &ByteSet, start: usize, end: usize, mut w: usize) -> usize {
    for r in start..end {
        let b = buf[r];
        buf[w] = b;
        w += usize::from(!set[usize::from(b)]);
    }
    w
}

/// 集合に含まれるバイトが直前の出力と同じなら取り除く。残りの長さを返す。
fn squeeze_repeats(buf: &mut [u8], set: &ByteSet, prev: &mut Option<u8>) -> usize {
    let len = buf.len();
    if len == 0 {
        return 0;
    }
    let last = buf[len - 1];
    // 先頭は前のバッファの最後の出力と比べる
    let first = buf[0];
    let w = usize::from(!(Some(first) == *prev && set[usize::from(first)]));
    *prev = Some(last);
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if let Some(n) = simd::squeeze(buf, set, first, w) {
        return n;
    }
    squeeze_scalar(buf, set, first, w)
}

/// `buf[1..]` を圧縮して `buf[w..]` に詰める (`buf[0]` は処理済みで、その値が `first`)。
fn squeeze_scalar(buf: &mut [u8], set: &ByteSet, first: u8, mut w: usize) -> usize {
    let len = buf.len();
    let mut r = 1;
    let mut p = first;
    while r + BLOCK <= len {
        // 隣り合う同じバイトが無いブロックは取り除くものが無い。
        // (詰めて書き込んでも、`buf[r - 1]` は元の値のままになる)
        let any_equal = buf[r - 1..r + BLOCK - 1]
            .iter()
            .zip(&buf[r..r + BLOCK])
            .fold(false, |acc, (a, b)| acc | (a == b));
        if any_equal {
            w = squeeze_range(buf, set, r, r + BLOCK, w, p);
        } else {
            if w != r {
                buf.copy_within(r..r + BLOCK, w);
            }
            w += BLOCK;
        }
        p = buf[r + BLOCK - 1];
        r += BLOCK;
    }
    squeeze_range(buf, set, r, len, w, p)
}

/// `buf[start..end]` を圧縮して `buf[w..]` に詰める。`p` は `start` の直前のバイト。
/// 新しい `w` を返す。
#[inline(always)]
fn squeeze_range(
    buf: &mut [u8],
    set: &ByteSet,
    start: usize,
    end: usize,
    mut w: usize,
    mut p: u8,
) -> usize {
    for r in start..end {
        let b = buf[r];
        buf[w] = b;
        w += usize::from(!(b == p && set[usize::from(b)]));
        p = b;
    }
    w
}

/// x86 / x86-64 の AVX2 による実装 (実行時に AVX2 が使えるか確かめる)。
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
// Rust 1.86 以降は `target_feature` の関数内で intrinsics を unsafe ブロック無しで呼べるが、
// MSRV (1.85) では必要になる。ツールチェーンにより lint が出たり出なかったりするため
// `expect` ではなく `allow` にする
#[allow(
    unused_unsafe,
    reason = "MSRV 1.85 では intrinsics の呼び出しに unsafe が必要"
)]
mod simd {
    #[cfg(target_arch = "x86")]
    use std::arch::x86 as arch;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64 as arch;

    use arch::{
        __m128i, __m256i, _mm256_and_si256, _mm256_blendv_epi8, _mm256_cmpeq_epi8,
        _mm256_loadu_si256, _mm256_movemask_epi8, _mm256_set1_epi8, _mm256_setr_epi8,
        _mm256_shuffle_epi8, _mm256_srli_epi16, _mm256_storeu_si256, _mm_loadl_epi64,
        _mm_shuffle_epi8, _mm_storel_epi64,
    };
    use std::sync::OnceLock;

    use crate::spec::{ByteSet, N_CHARS};

    /// 変換で書き換わる上位 4 ビットの値 (行) がこの数以下なら SIMD で変換する。
    const MAX_ROWS: usize = 12;

    fn has_avx2() -> bool {
        #[cfg(test)]
        if super::tests::SCALAR_ONLY.with(std::cell::Cell::get) {
            return false;
        }
        static AVX2: OnceLock<bool> = OnceLock::new();
        *AVX2.get_or_init(|| std::arch::is_x86_feature_detected!("avx2"))
    }

    /// 8 ビットのマスクで残すバイトを前に詰める `pshufb` の添字 (使わない位置は 0x80)。
    static COMPACT_LUT: [[u8; 8]; 256] = {
        let mut lut = [[0x80u8; 8]; 256];
        let mut m = 0;
        while m < 256 {
            let mut n = 0;
            let mut bit = 0;
            while bit < 8 {
                if m & (1 << bit) != 0 {
                    lut[m][n] = bit as u8;
                    n += 1;
                }
                bit += 1;
            }
            m += 1;
        }
        lut
    };

    /// 16 バイトの表を 256 ビットの両方のレーンに置く。
    #[target_feature(enable = "avx2")]
    unsafe fn lut16(t: &[u8; 16]) -> __m256i {
        let b = |i: usize| t[i] as i8;
        // SAFETY: AVX2 が使える (この関数の前提)。
        unsafe {
            _mm256_setr_epi8(
                b(0),
                b(1),
                b(2),
                b(3),
                b(4),
                b(5),
                b(6),
                b(7),
                b(8),
                b(9),
                b(10),
                b(11),
                b(12),
                b(13),
                b(14),
                b(15),
                b(0),
                b(1),
                b(2),
                b(3),
                b(4),
                b(5),
                b(6),
                b(7),
                b(8),
                b(9),
                b(10),
                b(11),
                b(12),
                b(13),
                b(14),
                b(15),
            )
        }
    }

    /// バイトの集合を 32 バイトずつ判定するための表。
    ///
    /// バイトの下位 4 ビットで `lo_rows*` を引くと、上位 4 ビットの各値 (0〜7 と 8〜15) が
    /// 集合に含まれるかのビット列が得られる。上位 4 ビットに対応するビットと比べる。
    struct SetMask {
        lo_rows_low: __m256i,
        lo_rows_high: __m256i,
        bits: __m256i,
        nibble: __m256i,
    }

    impl SetMask {
        #[target_feature(enable = "avx2")]
        unsafe fn new(set: &ByteSet) -> Self {
            let mut low = [0u8; 16];
            let mut high = [0u8; 16];
            for (c, _) in set.iter().enumerate().filter(|&(_, &m)| m) {
                let (hi, lo) = (c >> 4, c & 15);
                if hi < 8 {
                    low[lo] |= 1 << hi;
                } else {
                    high[lo] |= 1 << (hi - 8);
                }
            }
            let bits = [1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128];
            // SAFETY: AVX2 が使える (この関数の前提)。
            unsafe {
                SetMask {
                    lo_rows_low: lut16(&low),
                    lo_rows_high: lut16(&high),
                    bits: lut16(&bits),
                    nibble: _mm256_set1_epi8(0x0f),
                }
            }
        }

        /// `v` の各バイトが集合に含まれれば 0xff、含まれなければ 0。
        #[target_feature(enable = "avx2")]
        #[inline]
        unsafe fn test(&self, v: __m256i) -> __m256i {
            // SAFETY: AVX2 が使える (この関数の前提)。レジスタ上の演算だけ。
            unsafe {
                let lo = _mm256_and_si256(v, self.nibble);
                let hi = _mm256_and_si256(_mm256_srli_epi16(v, 4), self.nibble);
                let row_low = _mm256_shuffle_epi8(self.lo_rows_low, lo);
                let row_high = _mm256_shuffle_epi8(self.lo_rows_high, lo);
                // 最上位ビットが立っている (上位 4 ビットが 8 以上の) バイトは high の行を使う
                let row = _mm256_blendv_epi8(row_low, row_high, v);
                let bit = _mm256_shuffle_epi8(self.bits, hi);
                _mm256_cmpeq_epi8(_mm256_and_si256(row, bit), bit)
            }
        }
    }

    /// `v` (32 バイト) のうち `keep` のビットが立っているバイトを `dst` に詰めて書き、
    /// 書いたバイト数を返す。
    ///
    /// # Safety
    ///
    /// AVX2 が使えること。`dst` から 32 バイトが書き込み可能であること。
    #[target_feature(enable = "avx2")]
    #[inline]
    unsafe fn compact(v: __m256i, keep: u32, dst: *mut u8) -> usize {
        let mut tmp = [0u8; 32];
        // SAFETY: `tmp` は 32 バイト。8 バイトずつの読み込みも `tmp` の範囲内。
        // 書き込みは `w + 8 <= 8 * (k + 1) <= 32` バイト目までで、呼び出し側が保証する範囲内。
        unsafe {
            _mm256_storeu_si256(tmp.as_mut_ptr().cast(), v);
            let mut w = 0;
            for k in 0..4 {
                let m = ((keep >> (8 * k)) & 0xff) as usize;
                let group = _mm_loadl_epi64(tmp.as_ptr().add(8 * k).cast::<__m128i>());
                let shuffle = _mm_loadl_epi64(COMPACT_LUT[m].as_ptr().cast::<__m128i>());
                _mm_storel_epi64(dst.add(w).cast(), _mm_shuffle_epi8(group, shuffle));
                w += m.count_ones() as usize;
            }
            w
        }
    }

    /// AVX2 が使えれば、集合に含まれるバイトを取り除いて残りの長さを返す。
    pub fn delete(buf: &mut [u8], set: &ByteSet) -> Option<usize> {
        if !has_avx2() {
            return None;
        }
        // SAFETY: AVX2 が使えることを確認した。
        Some(unsafe { delete_avx2(buf, set) })
    }

    #[target_feature(enable = "avx2")]
    unsafe fn delete_avx2(buf: &mut [u8], set: &ByteSet) -> usize {
        // SAFETY: AVX2 が使える (この関数の前提)。
        let mask = unsafe { SetMask::new(set) };
        let len = buf.len();
        let ptr = buf.as_mut_ptr();
        let (mut r, mut w) = (0, 0);
        while r + 32 <= len {
            // SAFETY: `r + 32 <= len` なので読み込みは範囲内。書き込みは `w <= r` から
            // 32 バイト以内 (`compact` の書き込みも `w + 32 <= r + 32`) で範囲内。
            // 読み込んだあとに書くので、未処理の部分を壊さない。
            unsafe {
                let v = _mm256_loadu_si256(ptr.add(r).cast());
                let del = _mm256_movemask_epi8(mask.test(v)) as u32;
                if del == 0 {
                    if w != r {
                        _mm256_storeu_si256(ptr.add(w).cast(), v);
                    }
                    w += 32;
                } else if del != u32::MAX {
                    w += compact(v, !del, ptr.add(w));
                }
            }
            r += 32;
        }
        super::delete_range(buf, set, r, len, w)
    }

    /// AVX2 が使えれば `buf[1..]` を圧縮して残りの長さを返す
    /// (`buf[0]` は処理済みで、その値が `first`、出力の位置が `w`)。
    pub fn squeeze(buf: &mut [u8], set: &ByteSet, first: u8, w: usize) -> Option<usize> {
        if !has_avx2() {
            return None;
        }
        // SAFETY: AVX2 が使えることを確認した。
        Some(unsafe { squeeze_avx2(buf, set, first, w) })
    }

    #[target_feature(enable = "avx2")]
    unsafe fn squeeze_avx2(buf: &mut [u8], set: &ByteSet, first: u8, mut w: usize) -> usize {
        // SAFETY: AVX2 が使える (この関数の前提)。
        let mask = unsafe { SetMask::new(set) };
        let len = buf.len();
        let ptr = buf.as_mut_ptr();
        let mut r = 1;
        let mut p = first;
        while r + 32 <= len {
            // SAFETY: `r >= 1` かつ `r + 32 <= len` なので読み込みは範囲内。書き込みは
            // `w <= r` から 32 バイト以内で範囲内。`buf[r - 1]` は前の書き込みで
            // 壊れている場合があるため、比較の先頭のバイトは `p` で正しく判定し直す。
            unsafe {
                let v = _mm256_loadu_si256(ptr.add(r).cast());
                let before = _mm256_loadu_si256(ptr.add(r - 1).cast());
                let dup = _mm256_and_si256(_mm256_cmpeq_epi8(v, before), mask.test(v));
                let b0 = *ptr.add(r);
                let mut drop = (_mm256_movemask_epi8(dup) as u32) & !1;
                drop |= u32::from(b0 == p && set[usize::from(b0)]);
                p = *ptr.add(r + 31);
                if drop == 0 {
                    if w != r {
                        _mm256_storeu_si256(ptr.add(w).cast(), v);
                    }
                    w += 32;
                } else {
                    w += compact(v, !drop, ptr.add(w));
                }
            }
            r += 32;
        }
        super::squeeze_range(buf, set, r, len, w, p)
    }

    /// AVX2 が使えて変換する行が少なければ SIMD で変換し、`true` を返す。
    ///
    /// 上位 4 ビットが `h` のバイト (16 個) の変換先を 16 バイトの表にし、
    /// `pshufb` (下位 4 ビットで表を引く) の結果を上位 4 ビットが `h` の位置にだけ混ぜる。
    /// 恒等変換の行は飛ばすので、英字の大文字・小文字の変換なら 2〜4 行で済む。
    pub fn translate(buf: &mut [u8], table: &[u8; N_CHARS]) -> bool {
        if buf.len() < 64 || !has_avx2() {
            return false;
        }
        let rows: Vec<usize> = (0..16)
            .filter(|&h| (0..16).any(|l| usize::from(table[h * 16 + l]) != h * 16 + l))
            .collect();
        if rows.len() > MAX_ROWS {
            return false;
        }
        // SAFETY: AVX2 が使えることを上で確認した。
        unsafe { translate_avx2(buf, table, &rows) };
        true
    }

    #[target_feature(enable = "avx2")]
    unsafe fn translate_avx2(buf: &mut [u8], table: &[u8; N_CHARS], rows: &[usize]) {
        let mut luts: Vec<(__m256i, __m256i)> = Vec::with_capacity(rows.len());
        for &h in rows {
            let mut row = [0u8; 16];
            row.copy_from_slice(&table[h * 16..h * 16 + 16]);
            // SAFETY: AVX2 が使える (この関数の前提)。
            luts.push(unsafe { (lut16(&row), _mm256_set1_epi8(h as i8)) });
        }
        // SAFETY: AVX2 が使える (この関数の前提)。
        let nibble = unsafe { _mm256_set1_epi8(0x0f) };
        let len = buf.len();
        let ptr = buf.as_mut_ptr();
        let mut i = 0;
        while i + 32 <= len {
            // SAFETY: `i + 32 <= len` なので 32 バイトの読み書きは `buf` の範囲内。
            unsafe {
                let p = ptr.add(i).cast::<__m256i>();
                let v = _mm256_loadu_si256(p);
                let lo = _mm256_and_si256(v, nibble);
                let hi = _mm256_and_si256(_mm256_srli_epi16(v, 4), nibble);
                let mut out = v;
                for &(lut, h) in &luts {
                    let sel = _mm256_cmpeq_epi8(hi, h);
                    out = _mm256_blendv_epi8(out, _mm256_shuffle_epi8(lut, lo), sel);
                }
                _mm256_storeu_si256(p, out);
            }
            i += 32;
        }
        // 32 バイトに満たない末尾は表で変換する
        super::translate_scalar(&mut buf[i..], table);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// 真なら SIMD を使わない (スカラーの実装を確かめる)。
        pub static SCALAR_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn set_of(members: &[u8]) -> Box<ByteSet> {
        let mut set = Box::new([false; N_CHARS]);
        for &m in members {
            set[usize::from(m)] = true;
        }
        set
    }

    /// 単純な実装 (1 バイトずつ) との比較用。
    fn reference(plan: &Plan, input: &[u8]) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::new();
        for &b in input {
            let (b, squeeze) = match plan {
                Plan::Translate { table, squeeze } => {
                    (Some(table[usize::from(b)]), squeeze.as_deref())
                }
                Plan::Delete(set) => ((!set[usize::from(b)]).then_some(b), None),
                Plan::DeleteSqueeze { delete, squeeze } => {
                    ((!delete[usize::from(b)]).then_some(b), Some(&**squeeze))
                }
                Plan::Squeeze(set) => (Some(b), Some(&**set)),
            };
            let Some(b) = b else { continue };
            if let Some(set) = squeeze {
                if set[usize::from(b)] && out.last() == Some(&b) {
                    continue;
                }
            }
            out.push(b);
        }
        out
    }

    fn run_chunks(plan: Plan, input: &[u8], chunk: usize) -> Vec<u8> {
        let mut filter = Filter::new(plan);
        let mut out = Vec::new();
        for c in input.chunks(chunk) {
            let mut buf = c.to_vec();
            let n = filter.process(&mut buf);
            out.extend_from_slice(&buf[..n]);
        }
        out
    }

    fn sample() -> Vec<u8> {
        let mut x: u32 = 12345;
        (0..5000)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                // 同じバイトが続きやすい分布にする
                b"aab  \n\nxyz\0\xff"[(x >> 16) as usize % 12]
            })
            .collect()
    }

    fn plans() -> Vec<Plan> {
        let mut upper = Box::new([0u8; N_CHARS]);
        let mut wide = Box::new([0u8; N_CHARS]);
        for i in 0..N_CHARS {
            upper[i] = (i as u8).to_ascii_uppercase();
            wide[i] = (i as u8).wrapping_add(1);
        }
        vec![
            Plan::Translate {
                table: upper.clone(),
                squeeze: None,
            },
            Plan::Translate {
                table: wide,
                squeeze: None,
            },
            Plan::Translate {
                table: upper,
                squeeze: Some(set_of(b"A \n")),
            },
            Plan::Delete(set_of(b"a")),
            Plan::Delete(set_of(b"abxyz\n")),
            Plan::DeleteSqueeze {
                delete: set_of(b"x"),
                squeeze: set_of(b"a\n\0"),
            },
            Plan::Squeeze(set_of(b"ab \n\xff")),
        ]
    }

    #[test]
    fn scalar_matches_reference() {
        SCALAR_ONLY.with(|c| c.set(true));
        matches_reference_for_any_chunking();
        SCALAR_ONLY.with(|c| c.set(false));
    }

    #[test]
    fn matches_reference_for_any_chunking() {
        let input = sample();
        for plan in plans() {
            let expected = reference(&plan, &input);
            for chunk in [1, 2, 31, 32, 33, 100, 4096, 10000] {
                let p = plan.clone();
                assert_eq!(run_chunks(p, &input, chunk), expected, "{plan:?} {chunk}");
            }
        }
    }
}
