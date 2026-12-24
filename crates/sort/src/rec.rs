//! 並べ替える行の記録と、記録に読み込む比較用の値。
//!
//! 記録には、行の 1 か所 ([`Pos`]) から読んだ 2 つの値 (`pfx`・`aux`) を入れる。`pfx` は比較の
//! 順序を保ち、`aux` には `pfx` に入りきらなかった続きや、キーの残りの範囲を入れる。値が
//! 異なれば、行の内容を読まずに順序が決まる。等しければ、続きを同じ記録に読み込み直すか
//! (`refine`)、行を比べる ([`Comparator::cmp_rest`])。

use std::cmp::Ordering;

use crate::compare::{text_word, Comparator, TEXT_MORE};
use crate::key::{key_bounds, Key};

/// 並べ替える行。
#[derive(Clone, Copy, Debug, Default)]
pub struct Rec {
    /// 比較の順序を保つ値。
    pub pfx: u64,
    /// 行の開始位置 (`-u` で除いた行は [`DROPPED`])。
    pub start: usize,
    /// 行の長さ (区切りを含まない)。最上位のビットは [`EXACT`]。
    len: usize,
    /// `pfx` の続き。内容は読み込んだ位置の種類で決まる ([`Comparator::load`])。
    pub aux: u64,
}

/// `Rec::len` の印: 数値などのキー (`Key::is_special`) を `pfx` と `aux` が正確に表す。
/// 印の付いた行同士は、`pfx` と `aux` の順序がキーの順序と一致し、どちらも等しければキーも等しい。
/// 行の長さは `isize::MAX` 以下なので最上位のビットは空いている。
const EXACT: usize = 1 << (usize::BITS - 1);

/// `-u` で除いた行の `Rec::start`。
pub const DROPPED: usize = usize::MAX;

/// 並べ替えた順に行の内容を読むときに、何行先の行を先に読み込ませるか ([`Rec::prefetch`])。
pub const PREFETCH: usize = 16;

/// キーの範囲の開始・終了位置のそれぞれのビット数。
const POS_BITS: u32 = 30;
/// 範囲に使うビット。すべて 1 なら、範囲を記録できない (比較のたびに求める)。
const BOUNDS: u64 = (1 << (2 * POS_BITS)) - 1;
/// テキストのキーの `aux` のうち、`TextWord::class` を入れるビット。
const CLASS: u64 = !BOUNDS;

/// 行の 1 回の読み込みで値に入るバイト数。`aux` の最下位のバイトには残りの長さ
/// ([`LINE_MORE`] まで) を入れる。
const LINE_BYTES: usize = 15;
/// 行の続きがあることを表す、`aux` の最下位のバイトの値。
const LINE_MORE: u64 = LINE_BYTES as u64 + 1;

/// 記録に読み込む値の位置。これより前の部分は、比べる行の間で等しい。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pos {
    /// キー (番号) の先頭。
    Key(usize),
    /// テキストのキー (番号) の続き。行の中の位置は、直前に読み込んだ記録にある。
    KeyRest(usize),
    /// 行全体の、このバイト数を除いた残り。
    Line(usize),
}

/// キーの範囲 (行の先頭からの位置) を詰める。
fn pack_bounds(b: usize, l: usize) -> u64 {
    // 上限の値は使わない (開始を進めても、すべてのビットが 1 にならない)
    const LIMIT: usize = (1 << POS_BITS) - 1;
    if b < LIMIT && l < LIMIT {
        (b as u64) << POS_BITS | l as u64
    } else {
        BOUNDS
    }
}

impl Rec {
    /// まだ値を読み込んでいない行。
    pub fn new(start: usize, len: usize) -> Rec {
        Rec {
            pfx: 0,
            start,
            len,
            aux: 0,
        }
    }

    #[inline]
    pub fn line<'d>(&self, data: &'d [u8]) -> &'d [u8] {
        &data[self.start..self.start + (self.len & !EXACT)]
    }

    /// 行の先頭をキャッシュに読み込ませ始める (x86-64 だけ。結果には影響しない)。
    #[inline]
    pub fn prefetch(&self, data: &[u8]) {
        #[cfg(target_arch = "x86_64")]
        // SAFETY: SSE は x86-64 で常に使える。プリフェッチはどのアドレスでも失敗せず、
        // メモリの内容にも影響しない (`-u` で除いた行の位置は範囲の外を指す)。
        unsafe {
            use std::arch::x86_64::{_mm_prefetch, _MM_HINT_T0};
            _mm_prefetch::<_MM_HINT_T0>(data.as_ptr().wrapping_add(self.start).cast());
        }
        #[cfg(not(target_arch = "x86_64"))]
        let _ = data;
    }

    #[inline]
    pub fn is_exact(&self) -> bool {
        self.len & EXACT != 0
    }

    /// 記録したキーの範囲。テキストのキーでは値に入れた部分を除いた残り。
    /// [`EXACT`] の行と、記録できなかった行では `None`。
    #[inline]
    pub fn bounds(&self) -> Option<(usize, usize)> {
        if self.is_exact() || self.aux & BOUNDS == BOUNDS {
            None
        } else {
            let mask = (1 << POS_BITS) - 1;
            Some((
                (self.aux >> POS_BITS & mask) as usize,
                (self.aux & mask) as usize,
            ))
        }
    }

    /// 範囲の先頭から `n` バイトを除く。
    pub fn advance_bounds(&mut self, n: usize) {
        if let Some((b, l)) = self.bounds() {
            self.aux = pack_bounds(b + n, l);
        }
    }
}

/// 逆順なら、値の全ビットを反転するためのマスク。
#[inline]
fn inversion(reverse: bool) -> u64 {
    if reverse {
        !0
    } else {
        0
    }
}

/// `s` の先頭 15 バイト (足りなければ 0 で埋める) と残りの長さを 2 つの値にする。
#[inline]
fn line_words(s: &[u8]) -> (u64, u64) {
    let mut buf = [0u8; 16];
    match s.first_chunk::<16>() {
        Some(head) => buf = *head,
        None => buf[..s.len()].copy_from_slice(s),
    }
    let v = u128::from_be_bytes(buf);
    let more = s.len().min(LINE_BYTES + 1) as u64;
    ((v >> 64) as u64, v as u64 & !0xff | more)
}

impl Comparator {
    /// 最初に比べる位置。
    pub fn first_pos(&self) -> Pos {
        if self.keys.is_empty() {
            Pos::Line(0)
        } else {
            Pos::Key(0)
        }
    }

    /// `k` 番目のキーの次に比べる位置。無ければ `None` (行は等しい)。
    pub fn after_key(&self, k: usize) -> Option<Pos> {
        if k + 1 < self.keys.len() {
            Some(Pos::Key(k + 1))
        } else if self.stable || self.unique {
            None
        } else {
            Some(Pos::Line(0))
        }
    }

    /// `pos` から読み込んだ値が等しい行 (その 1 つが `r`) の、次に比べる位置。数値などの
    /// キーでは、値が正確な行だけに使える。
    pub fn next_pos(&self, pos: Pos, r: &Rec) -> Option<Pos> {
        match pos {
            Pos::Line(off) => self.line_has_more(r).then_some(Pos::Line(off + LINE_BYTES)),
            Pos::Key(k) | Pos::KeyRest(k) => {
                if !self.keys[k].is_special() && key_has_more(&self.keys[k], r) {
                    Some(Pos::KeyRest(k))
                } else {
                    self.after_key(k)
                }
            }
        }
    }

    /// `pos` から読み込んだ `aux` のうち、`pfx` に続けて比べてよいビット。数値などのキーでは、
    /// 値が正確な行同士でだけ比べてよい。
    pub fn aux_mask(&self, pos: Pos) -> u64 {
        match pos {
            Pos::Key(k) | Pos::KeyRest(k) if !self.keys[k].is_special() => CLASS,
            _ => !0,
        }
    }

    fn line_has_more(&self, r: &Rec) -> bool {
        (r.aux ^ inversion(self.reverse)) & 0xff == LINE_MORE
    }

    /// 行 `line` の `pos` からの値を記録に読み込む。
    ///
    /// 数値などのキーを値が正確に表せない場合 (`EXACT` を付けない場合) だけ偽を返す。
    #[inline]
    pub fn load(&self, line: &[u8], pos: Pos, r: &mut Rec) -> bool {
        let (k, b, l) = match pos {
            Pos::Line(off) => {
                let inv = inversion(self.reverse);
                let (a, b) = line_words(&line[off..]);
                r.len = line.len();
                (r.pfx, r.aux) = (a ^ inv, b ^ inv);
                return true;
            }
            Pos::Key(k) => {
                let (b, l) = key_bounds(line, &self.keys[k], self.tab);
                // 終了位置が開始位置より前なら空のキー
                (k, b, l.max(b))
            }
            Pos::KeyRest(k) => {
                let (b, l) = r.bounds().expect("範囲を記録できる行だけを読み込む");
                (k, b, l)
            }
        };
        let key = &self.keys[k];
        let text = &line[b..l];
        r.len = line.len();
        if key.is_special() {
            let p = self.special_prefix(key, text);
            r.pfx = p.code;
            if p.exact {
                r.len |= EXACT;
                r.aux = p.rest;
                if self.after_key(k) == Some(Pos::Line(0)) {
                    // 余ったビットには、続けて比べる行全体の先頭を入れる
                    r.aux |= (line_words(line).0 ^ inversion(self.reverse)) >> p.rest_bits;
                }
            } else {
                r.aux = pack_bounds(b, l);
            }
            p.exact
        } else {
            let w = text_word(text, key);
            let inv = inversion(key.reverse);
            let class = u64::from(w.class) << (2 * POS_BITS);
            r.pfx = w.word ^ inv;
            r.aux = (class ^ inv) & CLASS | pack_bounds(b + w.used, l);
            true
        }
    }

    /// 行 `line` の、最初に比べる位置の値を読み込んだ記録。
    pub fn first_rec(&self, line: &[u8]) -> Rec {
        let mut r = Rec::new(0, line.len());
        self.load(line, self.first_pos(), &mut r);
        r
    }

    /// `pos` から読み込んだ `pfx` が等しい行の、残りを比べる (`-s`・`-u` では行全体の比較をしない)。
    #[inline]
    pub fn cmp_rest(&self, pos: Pos, la: &[u8], ra: &Rec, lb: &[u8], rb: &Rec) -> Ordering {
        let k = match pos {
            Pos::Line(off) => {
                let o = ra.aux.cmp(&rb.aux);
                if o != Ordering::Equal || !self.line_has_more(ra) {
                    return o;
                }
                let off = off + LINE_BYTES;
                return self.compare_lines(&la[off..], &lb[off..]);
            }
            Pos::Key(k) | Pos::KeyRest(k) => k,
        };
        let key = &self.keys[k];
        if key.is_special() {
            if !(ra.is_exact() && rb.is_exact()) {
                return self.compare_from(la, lb, k, (ra.bounds(), rb.bounds()));
            }
            ra.aux
                .cmp(&rb.aux)
                .then_with(|| self.compare_from(la, lb, k + 1, (None, None)))
        } else {
            let o = (ra.aux & CLASS).cmp(&(rb.aux & CLASS));
            if o != Ordering::Equal {
                return o;
            }
            if !key_has_more(key, ra) {
                return self.compare_from(la, lb, k + 1, (None, None));
            }
            // 残りの範囲だけを比べる。どちらかを記録できなければ、どちらもキーの先頭から比べる
            let first = match (ra.bounds(), rb.bounds()) {
                (Some(a), Some(b)) => (Some(a), Some(b)),
                _ => (None, None),
            };
            self.compare_from(la, lb, k, first)
        }
    }

    /// `pfx` から順に、行 `la`・`lb` を比べる (値は最初に比べる位置のもの)。
    #[inline]
    pub fn cmp_recs(&self, la: &[u8], ra: &Rec, lb: &[u8], rb: &Rec) -> Ordering {
        match ra.pfx.cmp(&rb.pfx) {
            Ordering::Equal => self.cmp_rest(self.first_pos(), la, ra, lb, rb),
            o => o,
        }
    }
}

/// テキストのキー `key` に、`r` の値に入れた部分の続きがあるか。
fn key_has_more(key: &Key, r: &Rec) -> bool {
    (r.aux ^ inversion(key.reverse)) >> (2 * POS_BITS) == u64::from(TEXT_MORE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_round_trip() {
        let limit = (1 << POS_BITS) - 1;
        for (b, l) in [(0, 0), (0, 8), (5, 5), (limit - 2, limit - 1)] {
            let mut r = Rec::new(0, 0);
            r.aux = pack_bounds(b, l) | 9 << (2 * POS_BITS);
            assert_eq!(r.bounds(), Some((b, l)));
            r.aux = pack_bounds(b, l);
            r.advance_bounds(l - b);
            assert_eq!(r.bounds(), Some((l, l)));
        }
        let mut r = Rec::new(0, 0);
        r.aux = pack_bounds(0, limit);
        assert_eq!(r.bounds(), None);
    }

    #[test]
    fn line_words_are_ordered() {
        let lines: [&[u8]; 9] = [
            b"",
            b"\0",
            b"\0\0",
            b"12345678",
            b"12345678\0",
            b"123456789012345",
            b"123456789012345\0",
            b"123456789012346",
            b"2",
        ];
        for w in lines.windows(2) {
            assert!(line_words(w[0]) < line_words(w[1]), "{w:?}");
        }
    }
}
