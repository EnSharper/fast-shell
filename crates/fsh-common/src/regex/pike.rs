//! Pike VM (後方参照は任意のバイト列とみなす近似)。

use super::compile::Inst;
use super::{Mode, Regex};

/// 位置 `pos & mask` ごとにスレッドの集合を持つ (UTF-8 の 1 文字は最大 6 バイトなので、7 個以上の
/// 2 のべきの 8 個。1 バイト = 1 文字なら 2 個)。
const LOOKAHEAD: usize = 8;

/// 後方参照の無いパターンの照合 (後方参照のあるパターンでは、後方参照を任意のバイト列と
/// みなした近似。本来の一致を必ず含む)。
#[derive(Debug)]
pub(super) struct Pike {
    sets: Vec<SparseSet>,
    stack: Vec<usize>,
    /// 集合の数 - 1 (集合の数は 2 のべき)。
    mask: usize,
}

impl Pike {
    /// 命令数 `n` のプログラム用の作業領域 (`bytes` は 1 バイト = 1 文字か)。
    pub(super) fn new(n: usize, bytes: bool) -> Self {
        let lookahead = if bytes { 2 } else { LOOKAHEAD };
        Pike {
            sets: (0..lookahead).map(|_| SparseSet::new(n)).collect(),
            stack: Vec::new(),
            mask: lookahead - 1,
        }
    }

    fn clear(&mut self) {
        for set in &mut self.sets {
            set.clear();
        }
    }

    /// 位置 `s` から始まる最長一致の終端。後方参照のあるパターンでは一致の有無だけを調べ、
    /// 最初に一致に届いたらその位置を返す (最長の終端まで走ると、一致しない開始位置ごとに
    /// 末尾まで進み 2 乗の時間がかかる)。
    pub(super) fn run(&mut self, re: &Regex, hay: &[u8], s: usize) -> Option<usize> {
        self.clear();
        let mut best = None;
        if self.add(re, hay, s & self.mask, 0, s) {
            best = Some(s);
        }
        let mut pos = s;
        let mut idle = 0;
        // 1 バイト = 1 文字なら、スレッドが無くなった時点で終わる
        let max_idle = if re.mode == Mode::Bytes { 1 } else { LOOKAHEAD };
        while pos <= hay.len() && idle < max_idle && !(re.has_backref && best.is_some()) {
            let slot = pos & self.mask;
            if self.sets[slot].is_empty() {
                idle += 1;
            } else {
                idle = 0;
                let cur = std::mem::replace(&mut self.sets[slot], SparseSet::new(0));
                for pc in cur.iter() {
                    let next = match re.prog[pc] {
                        // 任意のバイト列とみなす (1 バイト進めて同じ命令に留まる)
                        Inst::Backref(_) => (pos < hay.len()).then_some((pc, 1)),
                        ref inst => re.step(inst, hay, pos).map(|n| (pc + 1, n)),
                    };
                    if let Some((pc, n)) = next {
                        if self.add(re, hay, (pos + n) & self.mask, pc, pos + n) {
                            best = best.max(Some(pos + n));
                        }
                    }
                }
                self.sets[slot] = cur;
                self.sets[slot].clear();
            }
            pos += 1;
        }
        best
    }

    /// 改行を含まない `hay` の中に一致があるか。すべての開始位置を同時に進める。
    pub(super) fn search(&mut self, re: &Regex, hay: &[u8]) -> bool {
        self.clear();
        let mut pos = 0;
        if !re.can_be_empty && !re.anchored {
            match re.next_candidate(hay, 0) {
                Some(p) => pos = p,
                None => return false,
            }
        }
        loop {
            if re.can_start(hay, pos) && self.add(re, hay, pos & self.mask, 0, pos) {
                return true;
            }
            let slot = pos & self.mask;
            if !self.sets[slot].is_empty() {
                let cur = std::mem::replace(&mut self.sets[slot], SparseSet::new(0));
                let mut found = false;
                for pc in cur.iter() {
                    let next = match re.prog[pc] {
                        // 後方参照は任意のバイト列とみなす: 1 バイト進めて同じ命令に留まる
                        // (先へ進む空遷移は `add` で加えてある)
                        Inst::Backref(_) => (pos < hay.len()).then_some((pc, 1)),
                        ref inst => re.step(inst, hay, pos).map(|n| (pc + 1, n)),
                    };
                    if let Some((pc, n)) = next {
                        if self.add(re, hay, (pos + n) & self.mask, pc, pos + n) {
                            found = true;
                            break;
                        }
                    }
                }
                self.sets[slot] = cur;
                self.sets[slot].clear();
                if found {
                    return true;
                }
            }
            if pos >= hay.len() {
                return false;
            }
            pos += 1;
            // 進行中のスレッドが無ければ、次の候補の位置まで飛ばす
            if self.sets.iter().all(SparseSet::is_empty) {
                if re.anchored {
                    return false;
                }
                if !re.can_be_empty {
                    match re.next_candidate(hay, pos) {
                        Some(p) => pos = p,
                        None => return false,
                    }
                }
            }
        }
    }

    /// `hay` の位置 `from`〜`last` から始まる一致のうち、最も左から始まるものの最長の範囲
    /// (glibc の `re_search` の前向きの探索で見つかる一致)。すべての開始位置を同時に進める。
    ///
    /// スレッドは開始位置を持ち、同じ位置の同じ命令は開始位置の小さい方だけを残す (以後の
    /// 一致は同じなので)。後方参照のあるパターンでは、後方参照を任意のバイト列とみなした
    /// 近似 (本来の一致の開始位置より左を返しうる。一致が無ければ本来も無い)。
    pub(super) fn leftmost(
        &mut self,
        re: &Regex,
        hay: &[u8],
        from: usize,
        last: usize,
    ) -> Option<(usize, usize)> {
        self.clear();
        let mut best: Option<(usize, usize)> = None;
        let mut pos = re.forward_candidate(hay, from, last)?;
        loop {
            if best.is_none() && pos <= last && re.can_start_forward(hay, pos) {
                if let Some(m) = self.add_from(re, hay, pos & self.mask, 0, pos, pos) {
                    update_best(&mut best, m);
                }
            }
            let slot = pos & self.mask;
            if !self.sets[slot].is_empty() {
                let cur = std::mem::replace(&mut self.sets[slot], SparseSet::new(0));
                for (pc, st) in cur.iter_starts() {
                    if best.is_some_and(|(b, _)| st > b) {
                        continue;
                    }
                    let next = match re.prog[pc] {
                        Inst::Backref(_) => (pos < hay.len()).then_some((pc, 1)),
                        ref inst => re.step(inst, hay, pos).map(|n| (pc + 1, n)),
                    };
                    if let Some((pc, n)) = next {
                        if let Some(m) =
                            self.add_from(re, hay, (pos + n) & self.mask, pc, pos + n, st)
                        {
                            update_best(&mut best, m);
                        }
                    }
                }
                self.sets[slot] = cur;
                self.sets[slot].clear();
            }
            if pos >= hay.len() {
                return best;
            }
            pos += 1;
            if self.sets.iter().all(SparseSet::is_empty) {
                if best.is_some() {
                    return best;
                }
                // 進行中のスレッドが無ければ、次の候補の位置まで飛ばす
                pos = re.forward_candidate(hay, pos, last)?;
            }
        }
    }

    /// 開始位置 `st` のスレッドとして、`pc` から空遷移で届く命令を位置 `pos` の集合に加える。
    /// 同じ命令が開始位置の大きいスレッドとしてあれば、開始位置を小さくしてたどり直す。
    /// 一致に届いたら、その範囲を返す。
    fn add_from(
        &mut self,
        re: &Regex,
        hay: &[u8],
        slot: usize,
        pc: usize,
        pos: usize,
        st: usize,
    ) -> Option<(usize, usize)> {
        let mut matched = None;
        self.stack.clear();
        self.stack.push(pc);
        while let Some(pc) = self.stack.pop() {
            if !self.sets[slot].insert_min(pc, st) {
                continue;
            }
            match &re.prog[pc] {
                Inst::Match => matched = Some((st, pos)),
                Inst::Jmp(x) => self.stack.push(*x),
                Inst::Split(x, y) => {
                    self.stack.push(*y);
                    self.stack.push(*x);
                }
                Inst::Save(_) | Inst::Mark(_) | Inst::Check(..) | Inst::Unmark(_) => {
                    self.stack.push(pc + 1)
                }
                Inst::Backref(_) => self.stack.push(pc + 1),
                Inst::Look(l) if re.look(*l, hay, pos) => self.stack.push(pc + 1),
                _ => {}
            }
        }
        matched
    }

    /// `pc` から空遷移で届く命令をすべて位置 `pos` の集合に加える。一致に届いたら真。
    fn add(&mut self, re: &Regex, hay: &[u8], slot: usize, pc: usize, pos: usize) -> bool {
        let mut matched = false;
        self.stack.clear();
        self.stack.push(pc);
        while let Some(pc) = self.stack.pop() {
            if !self.sets[slot].insert(pc) {
                continue;
            }
            match &re.prog[pc] {
                Inst::Match => matched = true,
                Inst::Jmp(x) => self.stack.push(*x),
                Inst::Split(x, y) => {
                    self.stack.push(*y);
                    self.stack.push(*x);
                }
                Inst::Save(_) | Inst::Mark(_) | Inst::Check(..) | Inst::Unmark(_) => {
                    self.stack.push(pc + 1)
                }
                // 後方参照は任意のバイト列 (空を含む) とみなす。集合に残して 1 バイトずつ
                // 進める。ここでは空として先へ進む
                Inst::Backref(_) => self.stack.push(pc + 1),
                Inst::Look(l) if re.look(*l, hay, pos) => self.stack.push(pc + 1),
                _ => {}
            }
        }
        matched
    }
}

/// 一致の候補 `m` が今までの `best` より左から始まるか、同じ位置から始まって長ければ置き換える。
fn update_best(best: &mut Option<(usize, usize)>, m: (usize, usize)) {
    match *best {
        Some((s, e)) if s < m.0 || (s == m.0 && e >= m.1) => {}
        _ => *best = Some(m),
    }
}

/// 挿入順を保つ疎集合 (命令数は [`super::compile`] の上限で `u32` に収まる)。
///
/// `sparse` は 0 で確保するだけなので (calloc)、触れたページだけが実際に使われる。`dense` は
/// 必要に応じて伸ばす。
#[derive(Debug)]
struct SparseSet {
    dense: Vec<u32>,
    sparse: Vec<u32>,
    /// `dense` と同じ並びの、スレッドの開始位置 ([`Pike::leftmost`] だけが使う)。
    starts: Vec<usize>,
}

impl SparseSet {
    fn new(n: usize) -> Self {
        SparseSet {
            dense: Vec::new(),
            sparse: vec![0; n],
            starts: Vec::new(),
        }
    }

    fn insert(&mut self, x: usize) -> bool {
        let i = self.sparse[x] as usize;
        if i < self.dense.len() && self.dense[i] as usize == x {
            return false;
        }
        self.sparse[x] = self.dense.len() as u32;
        self.dense.push(x as u32);
        true
    }

    /// 開始位置 `st` のスレッドとして `x` を加える。`x` が無いか、開始位置が `st` より大きい
    /// スレッドとしてあれば (開始位置を `st` にして) 真。
    fn insert_min(&mut self, x: usize, st: usize) -> bool {
        let i = self.sparse[x] as usize;
        if i < self.dense.len() && self.dense[i] as usize == x {
            if self.starts[i] <= st {
                return false;
            }
            self.starts[i] = st;
            return true;
        }
        self.sparse[x] = self.dense.len() as u32;
        self.dense.push(x as u32);
        self.starts.push(st);
        true
    }

    fn iter_starts(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.dense
            .iter()
            .zip(&self.starts)
            .map(|(&x, &st)| (x as usize, st))
    }

    fn is_empty(&self) -> bool {
        self.dense.is_empty()
    }

    fn clear(&mut self) {
        self.dense.clear();
        self.starts.clear();
    }

    fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.dense.iter().map(|&x| x as usize)
    }
}
