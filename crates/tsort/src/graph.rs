//! トークンの読み取りとトポロジカルソート (GNU coreutils 9.4 の tsort.c と同じ順序)。
//!
//! GNU は文字列を AVL 木に入れ、木を中順 (strcmp の順) にたどって「先行する要素が無いもの」を
//! 探し、Knuth の Algorithm T で出力する。ループがあれば木をたどって 1 つ見つけ、その要素を
//! 標準エラーに出力し、辺を 1 本取り除いてから続ける。出力の順序は木の形によらず、
//! 文字列の順・辺の追加の順・後続のリスト (先頭に追加するので追加の逆順) だけで決まる。
//!
//! 本実装は次のように置き換える (順序は GNU と同じ)。
//!
//! - AVL 木の代わりにハッシュ表で文字列に番号を振り、読み終えてから文字列の順に並べ替えて
//!   番号を付け直す (中順にたどることは番号の順に回すことになる)。
//! - 後続のリスト (連結リスト) の代わりに、辺を始点ごとにまとめた配列 (CSR) を追加の逆順に
//!   作る。ループを壊すために取り除く辺は [`REMOVED`] にして読み飛ばす。
//! - 文字列はコピーせず、入力のバッファの範囲として持つ。

use std::collections::TryReserveError;

/// トークンの区切り (GNU の `DELIM`)。
const DELIM: [u8; 3] = *b" \t\n";

/// 番号が無いことを表す値。
const NONE: u32 = u32::MAX;

/// 取り除いた辺の終点。
const REMOVED: u32 = u32::MAX;

/// バイトの種類 (区切り・NUL・それ以外)。
const CLASS_DELIM: u8 = 1;
const CLASS_NUL: u8 = 2;

static CLASS: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < DELIM.len() {
        t[DELIM[i] as usize] = CLASS_DELIM;
        i += 1;
    }
    t[0] = CLASS_NUL;
    t
};

/// 読み取りの結果。
#[derive(Debug)]
pub enum ParseError {
    /// トークンの数が奇数。
    OddTokens,
    /// 文字列・辺の数が扱える上限 (`u32`) を超えたか、表のメモリを確保できない。
    TooLarge,
}

impl From<TryReserveError> for ParseError {
    fn from(_: TryReserveError) -> Self {
        ParseError::TooLarge
    }
}

/// `value` を `n` 個並べた配列。
fn filled<T: Clone>(value: T, n: usize) -> Result<Vec<T>, TryReserveError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n)?;
    v.resize(n, value);
    Ok(v)
}

/// `v` の末尾に加える。
#[inline]
fn push<T>(v: &mut Vec<T>, value: T) -> Result<(), TryReserveError> {
    if v.len() == v.capacity() {
        v.try_reserve(1)?;
    }
    v.push(value);
    Ok(())
}

/// 入力から作ったグラフ。番号は文字列の順 (GNU の木の中順) に振り直してある。
#[derive(Debug)]
pub struct Graph<'a> {
    /// 番号ごとの文字列 (NUL より前の部分)。
    keys: Vec<&'a [u8]>,
    /// 番号ごとの先行する要素の数 (GNU の `count`)。
    count: Vec<u32>,
    /// 番号 `i` の後続は `succ[off[i]..off[i + 1]]` (追加の逆順)。
    off: Vec<usize>,
    succ: Vec<u32>,
}

/// 出力先。
pub trait Sink {
    /// 出力する要素 (標準出力の 1 行)。
    fn output(&mut self, key: &[u8]);
    /// ループを見つけた (`input contains a loop:`)。
    fn loop_found(&mut self);
    /// ループの要素 (標準エラーの 1 行)。
    fn loop_item(&mut self, key: &[u8]);
    /// 1 つのループの要素を出力し終えた。
    fn loop_end(&mut self);
}

impl<'a> Graph<'a> {
    /// `data` のトークンを 2 つずつ組 (先行・後続) にしてグラフを作る。
    ///
    /// GNU と同じく、トークンは NUL を含んでもよいが、比較・出力には NUL より前の部分だけを使う
    /// (`strcmp` と `xstrdup` で切れるため)。
    pub fn parse(data: &'a [u8]) -> Result<Self, ParseError> {
        let mut interner = Interner::new();
        let mut edges: Vec<(u32, u32)> = Vec::new();
        let mut pending = NONE;
        let mut tokens = Tokens { data, pos: 0 };
        // ハッシュ表の参照はキャッシュミスが律速になるため、BATCH 個ずつまとめて先に
        // 表と文字列を読み込んでおき (メモリの読み込みを並行させる)、それから番号を引く
        let mut keys: [&'a [u8]; BATCH] = [&[]; BATCH];
        let mut hashes = [0u64; BATCH];
        loop {
            let mut m = 0;
            while m < BATCH {
                let Some(key) = tokens.next() else { break };
                keys[m] = key;
                hashes[m] = hash(key);
                m += 1;
            }
            if m == 0 {
                break;
            }
            interner.warm(&hashes[..m]);
            for (&key, &h) in keys[..m].iter().zip(&hashes[..m]) {
                let id = interner.intern(key, h)?;
                if pending == NONE {
                    pending = id;
                } else {
                    if pending != id {
                        push(&mut edges, (pending, id))?;
                    }
                    pending = NONE;
                }
            }
            if m < BATCH {
                break;
            }
        }
        if pending != NONE {
            return Err(ParseError::OddTokens);
        }
        // 先行する要素の数 (`count`、u32) は終点ごとの関係の数なので、関係の総数を u32 に収めて
        // 桁あふれを防ぐ
        if edges.len() >= u32::MAX as usize {
            return Err(ParseError::TooLarge);
        }
        Ok(Self::build(interner.keys, &edges)?)
    }

    /// 文字列の順に番号を振り直し、後続の配列を作る。
    fn build(keys: Vec<&'a [u8]>, edges: &[(u32, u32)]) -> Result<Self, TryReserveError> {
        let n = keys.len();
        // 先頭 8 バイト (ビッグエンディアン) で大まかに並べ、同じなら残りを比べる。
        // 文字列は NUL を含まないので、8 バイトに満たない部分を 0 で埋めても strcmp と同じ順になる
        let mut order: Vec<(u64, u32)> = Vec::new();
        order.try_reserve_exact(n)?;
        order.extend(
            keys.iter()
                .enumerate()
                .map(|(id, key)| (prefix(key), id as u32)),
        );
        order.sort_unstable_by(|a, b| {
            a.0.cmp(&b.0).then_with(|| {
                let (x, y) = (keys[a.1 as usize], keys[b.1 as usize]);
                x.get(8..).unwrap_or(&[]).cmp(y.get(8..).unwrap_or(&[]))
            })
        });
        let mut rank = filled(0u32, n)?;
        let mut sorted = Vec::new();
        sorted.try_reserve_exact(n)?;
        for (r, &(_, id)) in order.iter().enumerate() {
            rank[id as usize] = r as u32;
            sorted.push(keys[id as usize]);
        }
        drop(order);
        drop(keys);

        let mut count = filled(0u32, n)?;
        let mut off = filled(0usize, n + 1)?;
        for &(j, k) in edges {
            off[rank[j as usize] as usize + 1] += 1;
            count[rank[k as usize] as usize] += 1;
        }
        for i in 0..n {
            off[i + 1] += off[i];
        }
        // 後ろの辺から、始点ごとの区間の先頭から詰める (GNU は後続のリストの先頭に追加する)
        let mut fill = Vec::new();
        fill.try_reserve_exact(off.len())?;
        fill.extend_from_slice(&off);
        let mut succ = filled(0u32, edges.len())?;
        for &(j, k) in edges.iter().rev() {
            let r = rank[j as usize] as usize;
            succ[fill[r]] = rank[k as usize];
            fill[r] += 1;
        }
        Ok(Graph {
            keys: sorted,
            count,
            off,
            succ,
        })
    }

    /// 要素の数。
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// トポロジカルソートして `sink` に出力する。ループがあれば偽を返す。
    pub fn sort(mut self, sink: &mut impl Sink) -> bool {
        let n = self.len();
        let mut ok = true;
        let mut printed = vec![false; n];
        let mut queue: Vec<u32> = Vec::with_capacity(n);
        let mut qlink = vec![NONE; n];
        let mut remaining = n;
        // T4. 先行する要素の無いものを文字列の順に探す
        queue.extend(
            (0..n as u32)
                .zip(&self.count)
                .filter(|&(_, &c)| c == 0)
                .map(|(r, _)| r),
        );
        // 出力していない要素 (文字列の順)。ループを探すときだけ作る
        let mut active: Vec<u32> = Vec::new();
        let mut first_loop = true;
        loop {
            let mut head = 0;
            while head < queue.len() {
                let r = queue[head] as usize;
                head += 1;
                // T5. 出力する
                sink.output(self.keys[r]);
                printed[r] = true;
                remaining -= 1;
                // T6. 後続の先行する要素の数を減らす
                for &s in &self.succ[self.off[r]..self.off[r + 1]] {
                    if s == REMOVED {
                        continue;
                    }
                    let c = &mut self.count[s as usize];
                    *c -= 1;
                    if *c == 0 {
                        queue.push(s);
                    }
                }
            }
            // T8. 残っていればループがある
            if remaining == 0 {
                break;
            }
            sink.loop_found();
            ok = false;
            if first_loop {
                active = (0..n as u32).filter(|&r| !printed[r as usize]).collect();
                first_loop = false;
            } else if head > 0 {
                active.retain(|&r| !printed[r as usize]);
            }
            let target = self.break_loop(&active, &mut qlink, sink);
            // T4. 出力していない要素は (辺を取り除いた終点を除いて) 先行する要素を持つので、
            // 木をたどり直しても見つかるのは終点だけ
            queue.clear();
            if target != NONE && self.count[target as usize] == 0 {
                queue.push(target);
            }
        }
        ok
    }

    /// GNU の `detect_loop` を木の全体に繰り返し適用するのと同じ手順でループを 1 つ見つけ、
    /// 要素を出力して辺を 1 本取り除く。取り除いた辺の終点を返す。
    ///
    /// `active` は出力していない要素 (文字列の順)。GNU は出力した要素 (先行する要素の数が 0)
    /// も木の中でたどるが、何もしないので省く。
    fn break_loop(&mut self, active: &[u32], qlink: &mut [u32], sink: &mut impl Sink) -> u32 {
        let mut cur = NONE;
        loop {
            for &k in active {
                let k = k as usize;
                if self.count[k] == 0 {
                    continue;
                }
                if cur == NONE {
                    cur = k as u32;
                    continue;
                }
                let Some(idx) = (self.off[k]..self.off[k + 1]).find(|&e| self.succ[e] == cur)
                else {
                    continue;
                };
                if qlink[k] == NONE {
                    qlink[k] = cur;
                    cur = k as u32;
                    continue;
                }
                // ループを見つけた。たどってきた要素を k まで出力する
                let target = cur;
                while cur != NONE {
                    let c = cur as usize;
                    let next = qlink[c];
                    sink.loop_item(self.keys[c]);
                    if c == k {
                        self.count[target as usize] -= 1;
                        self.succ[idx] = REMOVED;
                        break;
                    }
                    qlink[c] = NONE;
                    cur = next;
                }
                while cur != NONE {
                    let c = cur as usize;
                    cur = qlink[c];
                    qlink[c] = NONE;
                }
                sink.loop_end();
                return target;
            }
            if cur == NONE {
                return NONE;
            }
        }
    }
}

/// 先頭 8 バイトをビッグエンディアンで読んだ値 (足りない分は 0)。
fn prefix(key: &[u8]) -> u64 {
    let mut b = [0u8; 8];
    let m = key.len().min(8);
    b[..m].copy_from_slice(&key[..m]);
    u64::from_be_bytes(b)
}

/// まとめて番号を引くトークンの数。
const BATCH: usize = 64;

/// 入力のトークン (NUL より前の部分) を順に返す。
struct Tokens<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Iterator for Tokens<'a> {
    type Item = &'a [u8];

    #[inline]
    fn next(&mut self) -> Option<&'a [u8]> {
        let data = self.data;
        let len = data.len();
        let mut i = self.pos;
        while i < len && CLASS[data[i] as usize] == CLASS_DELIM {
            i += 1;
        }
        if i == len {
            self.pos = i;
            return None;
        }
        let start = i;
        while i < len && CLASS[data[i] as usize] == 0 {
            i += 1;
        }
        let key = &data[start..i];
        if i < len && data[i] == 0 {
            while i < len && CLASS[data[i] as usize] != CLASS_DELIM {
                i += 1;
            }
        }
        self.pos = i;
        Some(key)
    }
}

/// 文字列に出現順の番号を振るハッシュ表 (開番地法)。
struct Interner<'a> {
    keys: Vec<&'a [u8]>,
    /// 上位 32 ビットがハッシュの一部、下位 32 ビットが番号。空きは `u64::MAX`。
    slots: Vec<u64>,
    mask: usize,
}

const EMPTY: u64 = u64::MAX;

impl<'a> Interner<'a> {
    fn new() -> Self {
        let cap = 1024;
        Interner {
            keys: Vec::new(),
            slots: vec![EMPTY; cap],
            mask: cap - 1,
        }
    }

    /// ハッシュ値が `hashes` の文字列を引く前に、表の位置とそこにある文字列を読み込んでおく。
    #[inline]
    fn warm(&self, hashes: &[u64]) {
        let mut acc = 0u64;
        for &h in hashes {
            acc = acc.wrapping_add(self.slots[h as usize & self.mask]);
        }
        std::hint::black_box(acc);
        let mut acc = 0u8;
        for &h in hashes {
            let slot = self.slots[h as usize & self.mask];
            if slot != EMPTY && slot >> 32 == h >> 32 {
                if let Some(&b) = self.keys[slot as u32 as usize].first() {
                    acc = acc.wrapping_add(b);
                }
            }
        }
        std::hint::black_box(acc);
    }

    /// `key` (ハッシュ値 `h`) の番号 (無ければ追加する)。
    #[inline]
    fn intern(&mut self, key: &'a [u8], h: u64) -> Result<u32, ParseError> {
        let tag = h >> 32;
        let mut i = h as usize & self.mask;
        loop {
            let slot = self.slots[i];
            if slot == EMPTY {
                break;
            }
            if slot >> 32 == tag {
                let id = slot as u32;
                if self.keys[id as usize] == key {
                    return Ok(id);
                }
            }
            i = (i + 1) & self.mask;
        }
        let id = self.keys.len();
        if id >= NONE as usize {
            return Err(ParseError::TooLarge);
        }
        push(&mut self.keys, key)?;
        self.slots[i] = tag << 32 | id as u64;
        if self.keys.len() * 2 > self.slots.len() {
            self.grow()?;
        }
        Ok(id as u32)
    }

    #[cold]
    fn grow(&mut self) -> Result<(), TryReserveError> {
        let cap = self.slots.len() * 2;
        self.mask = cap - 1;
        self.slots = filled(EMPTY, cap)?;
        for (id, key) in self.keys.iter().enumerate() {
            let h = hash(key);
            let mut i = h as usize & self.mask;
            while self.slots[i] != EMPTY {
                i = (i + 1) & self.mask;
            }
            self.slots[i] = (h >> 32) << 32 | id as u64;
        }
        Ok(())
    }
}

/// 文字列のハッシュ値。
#[inline]
fn hash(key: &[u8]) -> u64 {
    const K: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut h = key.len() as u64;
    let mut chunks = key.chunks_exact(8);
    for c in &mut chunks {
        let v = u64::from_le_bytes(c.try_into().expect("8 バイト"));
        h = (h.rotate_left(5) ^ v).wrapping_mul(K);
    }
    let rest = chunks.remainder();
    if !rest.is_empty() {
        let mut b = [0u8; 8];
        b[..rest.len()].copy_from_slice(rest);
        h = (h.rotate_left(5) ^ u64::from_le_bytes(b)).wrapping_mul(K);
    }
    h ^= h >> 29;
    h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h ^ (h >> 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Collect {
        out: Vec<u8>,
        err: Vec<u8>,
    }

    impl Sink for Collect {
        fn output(&mut self, key: &[u8]) {
            self.out.extend_from_slice(key);
            self.out.push(b'\n');
        }
        fn loop_found(&mut self) {
            self.err.extend_from_slice(b"loop:\n");
        }
        fn loop_item(&mut self, key: &[u8]) {
            self.err.extend_from_slice(key);
            self.err.push(b'\n');
        }
        fn loop_end(&mut self) {}
    }

    fn tsort(input: &str) -> (String, String, bool) {
        let g = Graph::parse(input.as_bytes()).unwrap();
        let mut c = Collect::default();
        let ok = g.sort(&mut c);
        (
            String::from_utf8(c.out).unwrap(),
            String::from_utf8(c.err).unwrap(),
            ok,
        )
    }

    #[test]
    fn simple() {
        assert_eq!(tsort(""), (String::new(), String::new(), true));
        assert_eq!(
            tsort("a b\nb c\n"),
            ("a\nb\nc\n".into(), String::new(), true)
        );
        // 後続は追加の逆順に処理する
        assert_eq!(tsort("a b a c"), ("a\nc\nb\n".into(), String::new(), true));
        assert_eq!(tsort("x x"), ("x\n".into(), String::new(), true));
    }

    #[test]
    fn loops() {
        assert_eq!(
            tsort("a b b a c c"),
            ("c\na\nb\n".into(), "loop:\na\nb\n".into(), false)
        );
    }

    #[test]
    fn odd() {
        assert!(matches!(Graph::parse(b"a b c"), Err(ParseError::OddTokens)));
    }

    #[test]
    fn nul_truncates() {
        assert_eq!(
            tsort("a b\0x a\0y c"),
            ("a\nc\nb\n".into(), String::new(), true)
        );
    }

    #[test]
    fn many_keys() {
        let input: String = (0..5000).map(|i| format!("k{i} k{}\n", i + 1)).collect();
        let (out, err, ok) = tsort(&input);
        assert!(ok && err.is_empty());
        let expected: String = (0..=5000).map(|i| format!("k{i}\n")).collect();
        assert_eq!(out, expected);
    }
}
