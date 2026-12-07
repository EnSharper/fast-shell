//! 後方参照を含むパターンの照合 (状態を記録するバックトラック)。

use std::cell::RefMut;
use std::collections::HashMap;

use super::compile::Inst;
use super::parse::MAX_REF_GROUPS;
use super::{Regex, SearchError};

/// 後方参照の照合の作業領域 (照合ごとに確保し直さない)。
#[derive(Debug, Default)]
pub(super) struct Backtrack {
    seen: StateSet,
    stack: Vec<u64>,
    t: Vec<u64>,
    reps: Vec<(usize, usize)>,
}

/// 後方参照の照合で、グループの位置が未設定であることを表す値。
const UNSET: u64 = u64::MAX;
/// 状態の記録で、グループが開いていることを表す値 (位置にはならない)。
const KEY_OPEN: u64 = u64::MAX - 1;
/// 状態の記録で、グループを中身の番号で表していることを表す値。
const KEY_CONTENT: u64 = u64::MAX - 2;
/// 閉じたグループを中身の文字列で区別する長さの上限 (長い中身は位置で区別する)。
const MAX_CONTENT_KEY: usize = 64;
/// グループの中身を代表と直接比べる種類の数の上限。
const INTERN_LINEAR: usize = 8;

/// 状態の数の上限の下限。
const MIN_BACKTRACK_STATES: usize = 1 << 20;
/// 状態の数の上限の、対象の 1 バイトあたりの数。
const BACKTRACK_STATES_PER_BYTE: usize = 8;
/// 後方参照の照合の作業領域 (状態の記録・ハッシュ表・調べ残した経路のスタック) の使用中の
/// 大きさの上限。`Vec` は倍々に確保するので、実際の確保はこの 2 倍程度まで (32 ビットの
/// Windows のユーザー空間 2 GiB にも収まる)。
pub(super) const MAX_BACKTRACK_BYTES: usize = 256 << 20;

/// 長さ `len` の対象の照合で記録する状態の数の上限 (1 つの開始位置だけで超えたら
/// [`SearchError`] にする)。
///
/// 対象の長さに比例させる (GNU が普通に処理する長い行を拒否しないため)。別に、作業領域の
/// 大きさを [`MAX_BACKTRACK_BYTES`] で抑える。
pub(super) fn backtrack_limit(len: usize) -> usize {
    len.saturating_mul(BACKTRACK_STATES_PER_BYTE)
        .max(MIN_BACKTRACK_STATES)
}

/// 1 回の検索 (`Regex::is_match` や `Regex::search_backward`) の中での後方参照の照合。
///
/// 同じ状態 (命令・位置・後方参照されるグループの値・繰り返しの本体が空かどうか) から
/// 届く一致は同じなので、一度調べた状態は記録しておき、たどり直さない
/// (`\(a*\)*b\1` のように分け方が指数個ある繰り返しでも多項式時間で終わる)。
/// 検索は一致が見つかった時点で終わるので、それまでに記録した状態からは一致に届かない。
/// よって記録は同じ検索の中のすべての開始位置で共有できる。
///
/// 閉じたグループは、短ければ位置でなく中身の文字列で区別する (後方参照の結果は中身だけで
/// 決まる)。`\(a\|b\).*\1$` のように開始位置ごとにグループの位置が違っても、中身が同じなら
/// 状態を共有できるので、対象の長さにほぼ比例する時間で終わる。
pub(super) struct Searcher<'r, 'h> {
    re: &'r Regex,
    hay: &'h [u8],
    scratch: RefMut<'r, Backtrack>,
    /// 中身の種類が多くなったときの、中身から番号への表。
    contents: Option<HashMap<&'h [u8], u64>>,
    /// グループの番号から、後方参照されるグループの詰めた番号 (されないものは `usize::MAX`)。
    slot_of: [usize; MAX_REF_GROUPS + 1],
    /// 1 つの経路の配置: [命令, 位置, 記録用のグループの値 (2 語ずつ), 印, グループの位置
    /// (2 語ずつ)]。先頭から印までが状態の記録のキーになる。
    keys_at: usize,
    marks_at: usize,
    caps_at: usize,
    width: usize,
    limit: usize,
}

impl<'r, 'h> Searcher<'r, 'h> {
    pub(super) fn new(re: &'r Regex, hay: &'h [u8]) -> Self {
        // 後方参照されるグループだけを、番号の小さい順に詰めて持つ
        let mut slot_of = [usize::MAX; MAX_REF_GROUPS + 1];
        let mut n_refs = 0;
        for (g, slot) in slot_of.iter_mut().enumerate().skip(1) {
            if re.referenced & (1 << g) != 0 {
                *slot = n_refs;
                n_refs += 1;
            }
        }
        let n_words = re.n_marks.div_ceil(64);
        let keys_at = 2;
        let marks_at = keys_at + 2 * n_refs;
        let caps_at = marks_at + n_words;
        let width = caps_at + 2 * n_refs;
        let mut scratch = re.backtrack.borrow_mut();
        let Backtrack { seen, t, reps, .. } = &mut *scratch;
        seen.reset(caps_at);
        t.clear();
        t.resize(width, 0);
        reps.clear();
        Searcher {
            re,
            hay,
            scratch,
            contents: None,
            slot_of,
            keys_at,
            marks_at,
            caps_at,
            width,
            limit: re.state_limit.unwrap_or_else(|| backtrack_limit(hay.len())),
        }
    }

    /// 位置 `s` から始まる一致の終端。`longest` なら最長の終端、そうでなければ最初に見つけた
    /// 一致の終端を返す。状態の記録が上限を超えたら [`SearchError`] (glibc の `re_search` が
    /// メモリ不足で -2 を返す場合に当たる)。
    pub(super) fn run(&mut self, s: usize, longest: bool) -> Result<Option<usize>, SearchError> {
        let re = self.re;
        let hay = self.hay;
        let (keys_at, marks_at, caps_at, width) =
            (self.keys_at, self.marks_at, self.caps_at, self.width);
        let key_len = caps_at;
        let limit = self.limit;
        let slot_of = self.slot_of;
        let Backtrack {
            seen,
            stack,
            t,
            reps,
        } = &mut *self.scratch;
        let contents = &mut self.contents;
        // この開始位置で記録した状態の数
        let mut own = 0usize;
        let mut best: Option<usize> = None;
        stack.clear();
        t[0] = 0;
        t[1] = s as u64;
        t[keys_at..marks_at].fill(UNSET);
        // ビットが立っていれば「本体に入ってから進んだ」(または記録なし)
        t[marks_at..caps_at].fill(u64::MAX);
        t[caps_at..].fill(UNSET);
        stack.extend_from_slice(t);
        while !stack.is_empty() {
            let top = stack.len() - width;
            t.copy_from_slice(&stack[top..]);
            stack.truncate(top);
            loop {
                let pc = t[0] as usize;
                let pos = t[1] as usize;
                match &re.prog[pc] {
                    Inst::Match => {
                        if !longest || pos == hay.len() {
                            return Ok(Some(best.map_or(pos, |b| b.max(pos))));
                        }
                        best = best.max(Some(pos));
                        break;
                    }
                    Inst::Jmp(x) => t[0] = *x as u64,
                    Inst::Split(x, y) => {
                        if seen.contains(&t[..key_len]) {
                            break;
                        }
                        if seen.len() >= limit
                            || seen.bytes() + stack.len() * 8 > MAX_BACKTRACK_BYTES
                        {
                            if own == seen.len() {
                                // 1 つの開始位置だけで上限を超えた
                                return Err(SearchError);
                            }
                            // 前の開始位置の記録を捨てて続ける (記録は高速化のためだけのもの)
                            seen.clear();
                            own = 0;
                        }
                        seen.insert(&t[..key_len]);
                        own += 1;
                        t[0] = *y as u64;
                        stack.extend_from_slice(t);
                        t[0] = *x as u64;
                    }
                    Inst::Save(slot) => {
                        // 後方参照されないグループの位置は結果に影響しないので記録しない
                        let i = slot_of.get(slot / 2).copied().unwrap_or(usize::MAX);
                        if i != usize::MAX {
                            let (k, c) = (keys_at + 2 * i, caps_at + 2 * i);
                            if slot % 2 == 0 {
                                // グループを開く。閉じるまでは前の値を使わない
                                // (開いたグループへの後方参照は構文エラーになる)
                                t[c] = pos as u64;
                                t[c + 1] = UNSET;
                                t[k] = pos as u64;
                                t[k + 1] = KEY_OPEN;
                            } else {
                                let a = t[c] as usize;
                                t[c + 1] = pos as u64;
                                if pos - a <= MAX_CONTENT_KEY {
                                    t[k] = intern(hay, a, pos, reps, contents);
                                    t[k + 1] = KEY_CONTENT;
                                } else {
                                    t[k] = a as u64;
                                    t[k + 1] = pos as u64;
                                }
                            }
                        }
                        t[0] += 1;
                    }
                    Inst::Mark(k) => {
                        t[marks_at + k / 64] &= !(1 << (k % 64));
                        t[0] += 1;
                    }
                    Inst::Unmark(k) => {
                        t[marks_at + k / 64] |= 1 << (k % 64);
                        t[0] += 1;
                    }
                    Inst::Check(k, exit) => {
                        if t[marks_at + k / 64] & (1 << (k % 64)) == 0 {
                            // 空の反復: 繰り返しを抜ける (グループの値は空のまま確定する)
                            t[0] = *exit as u64;
                        } else {
                            t[0] += 1;
                        }
                    }
                    Inst::Look(l) => {
                        if !re.look(*l, hay, pos) {
                            break;
                        }
                        t[0] += 1;
                    }
                    Inst::Backref(g) => {
                        let c = caps_at + 2 * slot_of[*g];
                        let (a, b) = (t[c], t[c + 1]);
                        if a == UNSET || b == UNSET {
                            break;
                        }
                        let (a, b) = (a as usize, b as usize);
                        let len = b - a;
                        if !re.backref_matches(hay, a, b, pos) {
                            break;
                        }
                        if len > 0 {
                            t[marks_at..caps_at].fill(u64::MAX);
                        }
                        t[1] += len as u64;
                        t[0] += 1;
                    }
                    inst => match re.step(inst, hay, pos) {
                        Some(n) => {
                            t[marks_at..caps_at].fill(u64::MAX);
                            t[1] += n as u64;
                            t[0] += 1;
                        }
                        None => break,
                    },
                }
            }
        }
        Ok(best)
    }
}

/// グループの中身 `hay[a..b]` の番号 (同じ中身には同じ番号を返す)。
///
/// 中身の種類が少ないうちは代表 `reps` と直接比べ、多くなったらハッシュ表 `map` を作って引く。
fn intern<'h>(
    hay: &'h [u8],
    a: usize,
    b: usize,
    reps: &mut Vec<(usize, usize)>,
    map: &mut Option<HashMap<&'h [u8], u64>>,
) -> u64 {
    let s = &hay[a..b];
    if let Some(map) = map {
        let next = map.len() as u64;
        return *map.entry(s).or_insert(next);
    }
    if let Some(i) = reps.iter().position(|&(x, y)| hay[x..y] == *s) {
        return i as u64;
    }
    reps.push((a, b));
    if reps.len() > INTERN_LINEAR {
        *map = Some(
            reps.iter()
                .enumerate()
                .map(|(i, &(x, y))| (&hay[x..y], i as u64))
                .collect(),
        );
    }
    (reps.len() - 1) as u64
}

/// 状態の集合のハッシュ表の最初の大きさ。
const STATE_SET_INITIAL: usize = 64;

/// 後方参照の照合で調べた状態の集合 (同じ長さの `u64` の列を並べて持つ開番地法のハッシュ表)。
///
/// 状態は数百万個になりうるので、1 個ずつ確保せずに 1 本の配列に詰める。
#[derive(Debug, Default)]
pub(super) struct StateSet {
    /// 1 個の状態の語数。
    width: usize,
    /// 状態を `width` 語ずつ並べたもの。
    keys: Vec<u64>,
    /// ハッシュ表。0 は空き、それ以外は `keys` の中の番号 + 1。
    table: Vec<u32>,
    len: usize,
}

impl StateSet {
    /// 空にして、状態の語数を `width` にする。
    pub(super) fn reset(&mut self, width: usize) {
        self.width = width;
        self.clear();
    }

    pub(super) fn len(&self) -> usize {
        self.len
    }

    /// 使用中の大きさ (バイト)。
    pub(super) fn bytes(&self) -> usize {
        self.keys.len() * 8 + self.table.len() * 4
    }

    pub(super) fn clear(&mut self) {
        self.keys.clear();
        if self.table.len() != STATE_SET_INITIAL {
            self.table.clear();
            self.table.resize(STATE_SET_INITIAL, 0);
        } else if self.len > 0 {
            self.table.fill(0);
        }
        self.len = 0;
    }

    fn hash(key: &[u64]) -> u64 {
        let mut h = 0u64;
        for &w in key {
            h = (h.rotate_left(5) ^ w).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
        }
        h ^ (h >> 29)
    }

    /// `key` の入るべき位置 (同じ状態があればその位置、無ければ空きの位置)。
    fn find(&self, key: &[u64]) -> usize {
        let mask = self.table.len() - 1;
        let mut i = Self::hash(key) as usize & mask;
        loop {
            let e = self.table[i] as usize;
            if e == 0 || self.keys[(e - 1) * self.width..e * self.width] == *key {
                return i;
            }
            i = (i + 1) & mask;
        }
    }

    pub(super) fn contains(&self, key: &[u64]) -> bool {
        self.table[self.find(key)] != 0
    }

    /// 無い状態 `key` を加える。
    pub(super) fn insert(&mut self, key: &[u64]) {
        if (self.len + 1) * 2 > self.table.len() {
            self.grow();
        }
        let i = self.find(key);
        self.keys.extend_from_slice(key);
        self.len += 1;
        self.table[i] = self.len as u32;
    }

    fn grow(&mut self) {
        let n = self.table.len() * 2;
        self.table.clear();
        self.table.resize(n, 0);
        for e in 1..=self.len {
            let key = &self.keys[(e - 1) * self.width..e * self.width];
            let mut i = Self::hash(key) as usize & (n - 1);
            while self.table[i] != 0 {
                i = (i + 1) & (n - 1);
            }
            self.table[i] = e as u32;
        }
    }
}
