//! 入力のバッファを変換・削除・圧縮する処理 (ホットパス)。
//!
//! どれもバッファをその場で書き換え、残った長さを返す。圧縮の状態 (直前に出力したバイト) は
//! バッファをまたいで引き継ぐ。
//!
//! x86 / x86-64 で AVX2 が使える場合は 32 バイトずつ処理する。削除・圧縮では、対象のバイトの位置を
//! ビットマスクにし、8 バイトごとに `pshufb` で残すバイトを前に詰める。
//! それ以外の環境では 256 要素の表で 1 バイトずつ処理する。
//! SIMD 用の表は [`Filter::new`] で一度だけ作る。

use crate::spec::{ByteSet, Plan, N_CHARS};

/// 一度に調べるバイト数。
const BLOCK: usize = 32;

/// [`Plan`] に従ってバッファを処理する。
pub struct Filter {
    plan: Plan,
    /// 削除の集合の要素が少ない場合の要素の一覧 (比較で探す。SIMD が使えない場合だけ使う)。
    delete_few: Option<Vec<u8>>,
    /// SIMD による変換 (使えない・効果が無い場合は `None`)。
    translator: Option<simd::Translator>,
    /// SIMD による削除の集合の判定。
    delete_mask: Option<simd::SetMask>,
    /// SIMD による圧縮の集合の判定。
    squeeze_mask: Option<simd::SetMask>,
    /// 直前に出力したバイト (無ければ `None`)。圧縮で使う。
    prev: Option<u8>,
}

impl Filter {
    pub fn new(plan: Plan) -> Self {
        let (delete_set, squeeze_set, table) = match &plan {
            Plan::Translate { table, squeeze } => (None, squeeze.as_deref(), Some(&**table)),
            Plan::Delete(set) => (Some(&**set), None, None),
            Plan::DeleteSqueeze { delete, squeeze } => (Some(&**delete), Some(&**squeeze), None),
            Plan::Squeeze(set) => (None, Some(&**set), None),
        };
        let delete_mask = delete_set.and_then(simd::SetMask::new);
        let delete_few = match delete_set {
            Some(set) if delete_mask.is_none() => few_members(set),
            _ => None,
        };
        Filter {
            delete_few,
            translator: table.and_then(simd::Translator::new),
            delete_mask,
            squeeze_mask: squeeze_set.and_then(simd::SetMask::new),
            prev: None,
            plan,
        }
    }

    /// `buf` を処理し、出力する長さを返す (先頭からその長さが出力になる)。
    pub fn process(&mut self, buf: &mut [u8]) -> usize {
        let squeeze_mask = self.squeeze_mask.as_ref();
        match &self.plan {
            Plan::Translate { table, squeeze } => {
                match &self.translator {
                    Some(t) => t.translate(buf),
                    None => translate_scalar(buf, table),
                }
                match squeeze {
                    Some(set) => squeeze_repeats(buf, set, squeeze_mask, &mut self.prev),
                    None => buf.len(),
                }
            }
            Plan::Delete(set) => delete(
                buf,
                set,
                self.delete_mask.as_ref(),
                self.delete_few.as_deref(),
            ),
            Plan::DeleteSqueeze {
                delete: del,
                squeeze,
            } => {
                let n = delete(
                    buf,
                    del,
                    self.delete_mask.as_ref(),
                    self.delete_few.as_deref(),
                );
                squeeze_repeats(&mut buf[..n], squeeze, squeeze_mask, &mut self.prev)
            }
            Plan::Squeeze(set) => squeeze_repeats(buf, set, squeeze_mask, &mut self.prev),
        }
    }
}

/// 集合の要素が 4 個以下なら、その一覧を返す。
fn few_members(set: &ByteSet) -> Option<Vec<u8>> {
    let members: Vec<u8> = (0..N_CHARS).filter(|&i| set[i]).map(|i| i as u8).collect();
    (members.len() <= 4).then_some(members)
}

/// 変換表で 1 バイトずつ置き換える。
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
fn delete(
    buf: &mut [u8],
    set: &ByteSet,
    mask: Option<&simd::SetMask>,
    few: Option<&[u8]>,
) -> usize {
    if let Some(mask) = mask {
        return mask.delete(buf);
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
fn squeeze_repeats(
    buf: &mut [u8],
    set: &ByteSet,
    mask: Option<&simd::SetMask>,
    prev: &mut Option<u8>,
) -> usize {
    let len = buf.len();
    if len == 0 {
        return 0;
    }
    let last = buf[len - 1];
    // 先頭は前のバッファの最後の出力と比べる
    let first = buf[0];
    let keep_first = !(Some(first) == *prev && set[usize::from(first)]);
    *prev = Some(last);
    match mask {
        Some(mask) => mask.squeeze(buf, keep_first),
        None => squeeze_scalar(buf, set, keep_first),
    }
}

/// 空でない `buf` の `buf[1..]` を圧縮して詰め、残りの長さを返す。
/// 先頭のバイトは前のバッファとの比較で決めた `keep_first` に従って残すか取り除く。
fn squeeze_scalar(buf: &mut [u8], set: &ByteSet, keep_first: bool) -> usize {
    let len = buf.len();
    let mut w = usize::from(keep_first);
    let mut r = 1;
    let mut p = buf[0];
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

/// x86 / x86-64 の AVX2 による実装 (実行時に AVX2 と POPCNT が使えるか確かめる)。
///
/// [`Translator`]・[`SetMask`] は AVX2 と POPCNT が使える場合にだけ作られる。
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
// Rust 1.87 以降は `target_feature` の関数内で intrinsics を unsafe ブロック無しで呼べるが、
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
        // 削除・圧縮の `compact` はバイト数を `count_ones` で数える。`popcnt` を有効にしないと
        // ソフトウェアの実装になって遅いので、`popcnt` も合わせて確認する
        // (AVX2 を持つ CPU は `popcnt` も持つ)。
        *AVX2.get_or_init(|| {
            std::arch::is_x86_feature_detected!("avx2")
                && std::arch::is_x86_feature_detected!("popcnt")
        })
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
    ///
    /// # Safety
    ///
    /// AVX2 が使えること。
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

    /// バイトの集合を 32 バイトずつ判定するための表。AVX2 が使える場合にだけ作られる。
    ///
    /// バイトの下位 4 ビットで `lo_rows*` を引くと、上位 4 ビットの各値 (0〜7 と 8〜15) が
    /// 集合に含まれるかのビット列が得られる。上位 4 ビットに対応するビットと比べる。
    pub struct SetMask {
        /// 元の集合 (32 バイトに満たない末尾と、先頭のバイトの判定に使う)。
        set: Box<ByteSet>,
        lo_rows_low: __m256i,
        lo_rows_high: __m256i,
        bits: __m256i,
        nibble: __m256i,
    }

    impl SetMask {
        /// AVX2 と POPCNT が使えれば作る。
        pub fn new(set: &ByteSet) -> Option<Self> {
            // SAFETY: AVX2 と POPCNT が使えることを確認した (`delete`・`squeeze` はこれを前提にする)。
            has_avx2().then(|| unsafe { Self::new_avx2(set) })
        }

        /// # Safety
        ///
        /// AVX2 が使えること。
        #[target_feature(enable = "avx2")]
        unsafe fn new_avx2(set: &ByteSet) -> Self {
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
                    set: Box::new(*set),
                    lo_rows_low: lut16(&low),
                    lo_rows_high: lut16(&high),
                    bits: lut16(&bits),
                    nibble: _mm256_set1_epi8(0x0f),
                }
            }
        }

        /// `v` の各バイトが集合に含まれれば 0xff、含まれなければ 0。
        ///
        /// # Safety
        ///
        /// AVX2 が使えること。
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

        /// 集合に含まれるバイトを取り除いて残りの長さを返す。
        pub fn delete(&self, buf: &mut [u8]) -> usize {
            // SAFETY: `SetMask` は AVX2 と POPCNT が使える場合にだけ作られる。
            unsafe { self.delete_avx2(buf) }
        }

        /// # Safety
        ///
        /// AVX2 と POPCNT が使えること。
        #[target_feature(enable = "avx2,popcnt")]
        unsafe fn delete_avx2(&self, buf: &mut [u8]) -> usize {
            let len = buf.len();
            let ptr = buf.as_mut_ptr();
            let (mut r, mut w) = (0, 0);
            while r + 32 <= len {
                // SAFETY: `r + 32 <= len` なので読み込みは範囲内。書き込みは `w <= r` から
                // 32 バイト以内 (`compact` の書き込みも `w + 32 <= r + 32`) で範囲内。
                // 読み込んだあとに書くので、未処理の部分を壊さない。
                unsafe {
                    let v = _mm256_loadu_si256(ptr.add(r).cast());
                    let del = _mm256_movemask_epi8(self.test(v)) as u32;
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
            super::delete_range(buf, &self.set, r, len, w)
        }

        /// `buf[1..]` を圧縮して詰め、残りの長さを返す。先頭のバイトは前のバッファとの
        /// 比較で決めた `keep_first` に従って残すか取り除く。
        pub fn squeeze(&self, buf: &mut [u8], keep_first: bool) -> usize {
            if buf.is_empty() {
                return 0;
            }
            // SAFETY: `SetMask` は AVX2 と POPCNT が使える場合にだけ作られる。
            // 書き込みの開始位置は `usize::from(keep_first) <= 1` で、`buf` は空でない。
            unsafe { self.squeeze_avx2(buf, usize::from(keep_first)) }
        }

        /// # Safety
        ///
        /// AVX2 と POPCNT が使えること。`buf` が空でなく、`w <= 1` であること
        /// (書き込みが読み込みの位置を追い越さないことに依存している)。
        #[target_feature(enable = "avx2,popcnt")]
        unsafe fn squeeze_avx2(&self, buf: &mut [u8], mut w: usize) -> usize {
            let set = &*self.set;
            let len = buf.len();
            let ptr = buf.as_mut_ptr();
            let mut r = 1;
            let mut p = buf[0];
            while r + 32 <= len {
                // SAFETY: `r >= 1` かつ `r + 32 <= len` なので読み込みは範囲内。書き込みは
                // `w <= r` から 32 バイト以内で範囲内。`buf[r - 1]` は前の書き込みで
                // 壊れている場合があるため、比較の先頭のバイトは `p` で正しく判定し直す。
                unsafe {
                    let v = _mm256_loadu_si256(ptr.add(r).cast());
                    let before = _mm256_loadu_si256(ptr.add(r - 1).cast());
                    let dup = _mm256_and_si256(_mm256_cmpeq_epi8(v, before), self.test(v));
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
    }

    /// `v` (32 バイト) のうち `keep` のビットが立っているバイトを `dst` に詰めて書き、
    /// 書いたバイト数を返す。
    ///
    /// # Safety
    ///
    /// AVX2 と POPCNT が使えること。`dst` から 32 バイトが書き込み可能であること。
    #[target_feature(enable = "avx2,popcnt")]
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

    /// SIMD による変換の表。AVX2 が使える場合にだけ作られる。
    ///
    /// 上位 4 ビットが `h` のバイト (16 個) の変換先を 16 バイトの表にし、
    /// `pshufb` (下位 4 ビットで表を引く) の結果を上位 4 ビットが `h` の位置にだけ混ぜる。
    /// 恒等変換の行は飛ばすので、英字の大文字・小文字の変換なら 2〜4 行で済む。
    pub struct Translator {
        /// 書き換わる行ごとの (表, 上位 4 ビットの値)。
        luts: Vec<(__m256i, __m256i)>,
        /// 元の変換表 (32 バイトに満たない末尾の変換に使う)。
        table: Box<[u8; N_CHARS]>,
        nibble: __m256i,
    }

    impl Translator {
        /// AVX2 が使えて、書き換わる行が [`MAX_ROWS`] 以下なら作る。
        pub fn new(table: &[u8; N_CHARS]) -> Option<Self> {
            if !has_avx2() {
                return None;
            }
            let rows: Vec<usize> = (0..16)
                .filter(|&h| (0..16).any(|l| usize::from(table[h * 16 + l]) != h * 16 + l))
                .collect();
            if rows.len() > MAX_ROWS {
                return None;
            }
            // SAFETY: AVX2 が使えることを確認した。
            Some(unsafe { Self::new_avx2(table, &rows) })
        }

        /// # Safety
        ///
        /// AVX2 が使えること。
        #[target_feature(enable = "avx2")]
        unsafe fn new_avx2(table: &[u8; N_CHARS], rows: &[usize]) -> Self {
            let mut luts = Vec::with_capacity(rows.len());
            for &h in rows {
                let mut row = [0u8; 16];
                row.copy_from_slice(&table[h * 16..h * 16 + 16]);
                // SAFETY: AVX2 が使える (この関数の前提)。
                luts.push(unsafe { (lut16(&row), _mm256_set1_epi8(h as i8)) });
            }
            // SAFETY: AVX2 が使える (この関数の前提)。
            let nibble = unsafe { _mm256_set1_epi8(0x0f) };
            Translator {
                luts,
                table: Box::new(*table),
                nibble,
            }
        }

        /// `buf` を変換する。
        pub fn translate(&self, buf: &mut [u8]) {
            // SAFETY: `Translator` は AVX2 が使える場合にだけ作られる。
            unsafe { self.translate_avx2(buf) }
        }

        /// # Safety
        ///
        /// AVX2 が使えること。
        #[target_feature(enable = "avx2")]
        unsafe fn translate_avx2(&self, buf: &mut [u8]) {
            let len = buf.len();
            let ptr = buf.as_mut_ptr();
            let mut i = 0;
            while i + 32 <= len {
                // SAFETY: `i + 32 <= len` なので 32 バイトの読み書きは `buf` の範囲内。
                unsafe {
                    let p = ptr.add(i).cast::<__m256i>();
                    let v = _mm256_loadu_si256(p);
                    let lo = _mm256_and_si256(v, self.nibble);
                    let hi = _mm256_and_si256(_mm256_srli_epi16(v, 4), self.nibble);
                    let mut out = v;
                    for &(lut, h) in &self.luts {
                        let sel = _mm256_cmpeq_epi8(hi, h);
                        out = _mm256_blendv_epi8(out, _mm256_shuffle_epi8(lut, lo), sel);
                    }
                    _mm256_storeu_si256(p, out);
                }
                i += 32;
            }
            // 32 バイトに満たない末尾は表で変換する
            super::translate_scalar(&mut buf[i..], &self.table);
        }
    }
}

/// SIMD が無いアーキテクチャ用の代わり (値を作れない型にして、常にスカラーで処理する)。
#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
mod simd {
    use crate::spec::{ByteSet, N_CHARS};

    pub enum SetMask {}

    impl SetMask {
        pub fn new(_set: &ByteSet) -> Option<Self> {
            None
        }

        pub fn delete(&self, _buf: &mut [u8]) -> usize {
            match *self {}
        }

        pub fn squeeze(&self, _buf: &mut [u8], _keep_first: bool) -> usize {
            match *self {}
        }
    }

    pub enum Translator {}

    impl Translator {
        pub fn new(_table: &[u8; N_CHARS]) -> Option<Self> {
            None
        }

        pub fn translate(&self, _buf: &mut [u8]) {
            match *self {}
        }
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

    /// xorshift64 (シード固定)。
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    fn rand_set(r: &mut Rng) -> Box<ByteSet> {
        let mut s = Box::new([false; N_CHARS]);
        match r.below(4) {
            0 => {
                for _ in 0..r.below(6) {
                    s[r.below(256) as usize] = true;
                }
            }
            1 => {
                for i in 0..N_CHARS {
                    s[i] = r.below(2) == 0;
                }
            }
            2 => {
                for i in 0..N_CHARS {
                    s[i] = r.below(8) != 0;
                }
            }
            _ => {
                let a = r.below(256) as usize;
                let b = r.below(256) as usize;
                for i in a.min(b)..=a.max(b) {
                    s[i] = true;
                }
            }
        }
        s
    }
    fn rand_table(r: &mut Rng) -> Box<[u8; N_CHARS]> {
        let mut t = Box::new([0u8; N_CHARS]);
        for i in 0..N_CHARS {
            t[i] = i as u8;
        }
        let rows = r.below(17);
        for _ in 0..rows {
            let h = r.below(16) as usize;
            for l in 0..16 {
                if r.below(2) == 0 {
                    t[h * 16 + l] = r.below(256) as u8;
                }
            }
        }
        t
    }
    fn rand_input(r: &mut Rng, set: &ByteSet) -> Vec<u8> {
        let n = r.below(3000) as usize;
        let alpha: Vec<u8> = match r.below(3) {
            0 => (0..=255).collect(),
            1 => (0..=255u8)
                .filter(|&b| set[b as usize])
                .chain([b'x', 0xff])
                .collect(),
            _ => (0..4).map(|_| r.below(256) as u8).collect(),
        };
        let mut v = Vec::with_capacity(n);
        while v.len() < n {
            let b = alpha[r.below(alpha.len() as u64) as usize];
            let run = if r.below(3) == 0 { r.below(40) + 1 } else { 1 };
            for _ in 0..run {
                v.push(b);
            }
        }
        v.truncate(n);
        v
    }
    fn run(plan: &Plan, input: &[u8], chunks: &[usize], scalar: bool) -> Vec<u8> {
        SCALAR_ONLY.with(|c| c.set(scalar));
        let mut f = Filter::new(plan.clone());
        let mut out = Vec::new();
        let mut pos = 0;
        let mut k = 0;
        while pos < input.len() {
            let n = chunks[k % chunks.len()].min(input.len() - pos);
            k += 1;
            // 前後に番兵を置き、範囲外の書き込みを検出する
            let mut buf = vec![0xAAu8; n + 64];
            buf[32..32 + n].copy_from_slice(&input[pos..pos + n]);
            let m = f.process(&mut buf[32..32 + n]);
            assert!(
                buf[..32].iter().all(|&b| b == 0xAA) && buf[32 + n..].iter().all(|&b| b == 0xAA)
            );
            out.extend_from_slice(&buf[32..32 + m]);
            pos += n;
        }
        SCALAR_ONLY.with(|c| c.set(false));
        out
    }

    /// SIMD とスカラーの実装を乱数の入力で比べる (変換する行数 0〜16、0x80 以上を含む集合、
    /// ランダムな区切り。前後に番兵を置いて範囲外への書き込みも調べる)。
    #[test]
    fn fuzz_simd_vs_scalar() {
        let mut r = Rng(0x9E37_79B9_7F4A_7C15);
        for iter in 0..20000 {
            let set = rand_set(&mut r);
            let plan = match r.below(5) {
                0 => Plan::Delete(set.clone()),
                1 => Plan::Squeeze(set.clone()),
                2 => Plan::DeleteSqueeze {
                    delete: set.clone(),
                    squeeze: rand_set(&mut r),
                },
                3 => Plan::Translate {
                    table: rand_table(&mut r),
                    squeeze: None,
                },
                _ => Plan::Translate {
                    table: rand_table(&mut r),
                    squeeze: Some(set.clone()),
                },
            };
            let input = rand_input(&mut r, &set);
            let chunks: Vec<usize> = (0..1 + r.below(4))
                .map(|_| match r.below(3) {
                    0 => 1 + r.below(40) as usize,
                    1 => 32 + r.below(100) as usize,
                    _ => 1 + r.below(3000) as usize,
                })
                .collect();
            let a = run(&plan, &input, &chunks, false);
            let b = run(&plan, &input, &chunks, true);
            assert_eq!(a, b, "iter {iter} {plan:?} chunks {chunks:?}");
        }
    }
}
