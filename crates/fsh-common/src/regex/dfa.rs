//! 遅延構築の DFA (1 行の照合と、開始位置を固定した照合用)。

use std::collections::HashMap;
use std::sync::Arc;

use super::compile::Inst;
use super::parse::Look;
use super::{Mode, Regex};

/// DFA の状態の数の上限 (超えたら作り直す。遷移表は状態あたり 1 KiB)。
const DFA_MAX_STATES: usize = 8192;

/// 状態の命令の集合の大きさの合計の上限 (語数。超えたら作り直す。命令の多いパターンで
/// メモリを使いすぎないようにする。128 MiB)。
const DFA_MAX_WORDS: usize = 32 << 20;

/// 状態がほとんど使い回されないまま DFA を作り直した回数の上限 (超えたらその正規表現では
/// DFA を使わない)。
const DFA_MAX_RESETS: u32 = 1;

/// 作り直すまでに照合したバイト数が、作った状態 1 つあたりこれ未満なら「使い回されなかった」
/// とみなす (RE2 と同じ考え方)。状態を 1 つ作る費用 (閉包・256 要素の遷移表・ハッシュ) は
/// Pike VM で数十バイト進める費用に当たるので、状態を作ってばかりなら Pike VM の方が速い。
/// 値は計測で決めた (10 では状態の多いパターン (`\(ab\|ba\)[ab]\{14\}a` 等) で DFA を使い続けて
/// 2 倍遅く、30〜100 ではほぼ同じ。命令の多いパターンで DFA が使い回される場合
/// (`\(y*\)\{5000\}[ab]*a[ab]\{11\}x`) はどの値でも DFA を使い続ける)。
const DFA_MIN_BYTES_PER_STATE: usize = 50;

/// 先頭に固定した DFA で、状態が多すぎて作り直す回数の上限 (超えたら Pike VM に任せる)。
pub(super) const DFA_MAX_ANCHORED_RESETS: u32 = 8;

/// 遷移が未計算であることを表す値。
const UNKNOWN: u32 = u32::MAX;

/// 遅延構築の DFA (単語のアンカー・多バイトの命令を含まないパターン用)。
///
/// 状態は「その位置で次のバイトを待っている命令 (1 バイトを消費する命令) の集合」。
/// 位置の条件は、行頭 (位置 0) と行末 (位置 = 行の長さ) でだけ成り立つものしか無いため、
/// 行の途中の遷移は位置によらず同じになる。各遷移には、遷移先の位置が行の途中なら一致するか、
/// 行末なら一致するかの 2 つのフラグを持たせる。
///
/// 後方参照は任意のバイト列 (空を含む) とみなす。後方参照のあるパターンでは、一致しないと
/// 判定した行は本当に一致しない (一致すると判定した行はバックトラックで確かめる)。
#[derive(Debug)]
pub(super) struct Dfa {
    /// 状態ごとの命令の集合。
    sets: Vec<Arc<[u32]>>,
    /// `trans[state * 256 + byte]` = 遷移先 << 2 | 行末なら一致 << 1 | 途中なら一致。
    trans: Vec<u32>,
    ids: HashMap<Arc<[u32]>, u32>,
    /// `sets` の大きさの合計。
    words: usize,
    /// 位置 0 の状態 (行の長さが 0 か) ごと: (状態, 一致するか)。
    start: [Option<(u32, bool)>; 2],
    /// 行の途中で何も進行していない状態 (開始のスレッドだけ)。
    idle: Option<u32>,
    stack: Vec<usize>,
    seen: Vec<bool>,
    /// 状態がほとんど使い回されないまま作り直した回数。
    resets: u32,
    /// 各位置で一致を始め直すか (偽なら [`Dfa::longest`] 用の先頭に固定した DFA)。
    restart: bool,
    /// 先頭に固定した照合の開始の状態 (開始位置が 0 か・末尾か の組ごと): (状態, 一致するか)。
    anchored_start: [Option<(u32, bool)>; 4],
    /// 前回作り直してから照合したバイト数 (行の長さの合計)。
    scanned: usize,
}

impl Dfa {
    /// `re` を DFA で照合できるなら作る (1 バイトずつ進む命令と、前後の文字によらない
    /// 位置の条件だけでできている場合)。
    pub(super) fn new(re: &Regex) -> Option<Dfa> {
        Self::with_restart(re, !re.anchored)
    }

    /// 先頭に固定した最長一致 ([`Dfa::longest`]) 用の DFA (使えるパターンなら作る)。
    ///
    /// 位置の条件は、開始位置が 0 か、対象の末尾かだけで決まるものとして扱うので、
    /// `newline_anchor` が立っていて `^` `$` を含むパターンには使えない (呼び出し側で除く)。
    pub(super) fn new_anchored(re: &Regex) -> Option<Dfa> {
        if re.has_backref {
            return None;
        }
        Self::with_restart(re, false)
    }

    fn with_restart(re: &Regex, restart: bool) -> Option<Dfa> {
        if re.mode == Mode::Utf8Chars {
            return None;
        }
        let eligible = re.prog.iter().all(|i| match i {
            Inst::Look(l) => !l.is_word(),
            Inst::Class(_) | Inst::Any => false,
            _ => true,
        });
        eligible.then(|| Dfa {
            sets: Vec::new(),
            trans: Vec::new(),
            ids: HashMap::new(),
            words: 0,
            start: [None; 2],
            idle: None,
            stack: Vec::new(),
            seen: Vec::new(),
            resets: 0,
            scanned: 0,
            restart,
            anchored_start: [None; 4],
        })
    }

    fn reset(&mut self) {
        self.sets.clear();
        self.trans.clear();
        self.ids.clear();
        self.words = 0;
        self.start = [None; 2];
        self.idle = None;
        self.anchored_start = [None; 4];
    }

    /// `kernel` から空遷移で届く消費する命令の集合と、一致に届くか。
    fn closure(
        &mut self,
        re: &Regex,
        kernel: &[usize],
        at_start: bool,
        at_end: bool,
    ) -> (Vec<u32>, bool) {
        self.seen.clear();
        self.seen.resize(re.prog.len(), false);
        self.stack.clear();
        self.stack.extend(kernel.iter().rev());
        let mut set = Vec::new();
        let mut matched = false;
        while let Some(pc) = self.stack.pop() {
            if std::mem::replace(&mut self.seen[pc], true) {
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
                Inst::Look(l) => {
                    let ok = match l {
                        Look::LineStart | Look::BufStart => at_start,
                        _ => at_end,
                    };
                    if ok {
                        self.stack.push(pc + 1);
                    }
                }
                Inst::Backref(_) => {
                    // 任意のバイト列: 集合に残して 1 バイトずつ消費し、空として先へも進む
                    set.push(pc as u32);
                    self.stack.push(pc + 1);
                }
                _ => set.push(pc as u32),
            }
        }
        set.sort_unstable();
        (set, matched)
    }

    fn intern(&mut self, set: Vec<u32>) -> u32 {
        if let Some(&id) = self.ids.get(&set[..]) {
            return id;
        }
        let id = self.sets.len() as u32;
        self.words += set.len();
        let set: Arc<[u32]> = set.into();
        self.sets.push(Arc::clone(&set));
        self.ids.insert(set, id);
        self.trans.extend(std::iter::repeat_n(UNKNOWN, 256));
        id
    }

    /// 状態が多すぎるか (作り直しが必要か)。
    fn full(&self) -> bool {
        self.sets.len() > DFA_MAX_STATES || self.words > DFA_MAX_WORDS
    }

    /// 状態 `state` からバイト `b` での遷移を求める。
    fn compute(&mut self, re: &Regex, state: u32, b: u8) -> u32 {
        let mut kernel: Vec<usize> = self.sets[state as usize]
            .iter()
            .map(|&pc| pc as usize)
            .filter_map(|pc| match &re.prog[pc] {
                Inst::Byte(c) if *c == b => Some(pc + 1),
                Inst::Set(i) if re.sets[*i as usize].contains(b) => Some(pc + 1),
                Inst::Backref(_) => Some(pc),
                _ => None,
            })
            .collect();
        if self.restart {
            kernel.push(0);
        }
        let (set, mid) = self.closure(re, &kernel, false, false);
        let end = mid || self.closure(re, &kernel, false, true).1;
        let next = self.intern(set);
        let t = next << 2 | u32::from(end) << 1 | u32::from(mid);
        self.trans[state as usize * 256 + usize::from(b)] = t;
        t
    }

    /// 状態が多すぎて作り直した回数 (テスト用)。
    #[cfg(test)]
    pub(super) fn resets(&self) -> u32 {
        self.resets
    }

    /// 位置 `s` から始まる一致 (先頭に固定) の最長の終端 (`Some(None)` は一致なし)。
    /// 状態が多すぎる場合は `None` (Pike VM に任せる)。2 つ目の値は読んだバイト数。
    ///
    /// `^` `\`` は位置 0 だけで、`$` `\'` は `hay` の末尾だけで成り立つものとして扱う
    /// ([`Dfa::new_anchored`] を参照)。
    pub(super) fn longest(
        &mut self,
        re: &Regex,
        hay: &[u8],
        s: usize,
    ) -> (Option<Option<usize>>, usize) {
        debug_assert!(!self.restart);
        if self.full() {
            if self.resets >= DFA_MAX_ANCHORED_RESETS {
                return (None, 0);
            }
            self.resets += 1;
            self.reset();
        }
        let len = hay.len();
        let key = usize::from(s == 0) << 1 | usize::from(s == len);
        let (mut state, matched) = match self.anchored_start[key] {
            Some(st) => st,
            None => {
                let (set, m) = self.closure(re, &[0], s == 0, s == len);
                let st = (self.intern(set), m);
                self.anchored_start[key] = Some(st);
                st
            }
        };
        let mut best = matched.then_some(s);
        let mut pos = s;
        while pos < len && !self.sets[state as usize].is_empty() {
            let b = hay[pos];
            let mut t = self.trans[state as usize * 256 + usize::from(b)];
            if t == UNKNOWN {
                if self.full() {
                    return (None, pos - s);
                }
                t = self.compute(re, state, b);
            }
            pos += 1;
            if t & if pos == len { 2 } else { 1 } != 0 {
                best = Some(pos);
            }
            state = t >> 2;
        }
        (Some(best), pos - s)
    }

    /// 改行を含まない `hay` の中に一致があるか。状態が多すぎて作り直しが続く場合は `None`
    /// (Pike VM に任せる)。
    pub(super) fn search(&mut self, re: &Regex, hay: &[u8]) -> Option<bool> {
        if self.full() {
            if self.scanned < self.sets.len() * DFA_MIN_BYTES_PER_STATE {
                if self.resets >= DFA_MAX_RESETS {
                    // 状態を作ってばかりのパターンでは DFA を使わない (Pike VM に任せる)
                    return None;
                }
                self.resets += 1;
            }
            self.scanned = 0;
            self.reset();
        }
        self.scanned = self.scanned.saturating_add(hay.len());
        let empty = usize::from(hay.is_empty());
        let (mut state, matched) = match self.start[empty] {
            Some(s) => s,
            None => {
                let (set, m) = self.closure(re, &[0], true, hay.is_empty());
                let s = (self.intern(set), m);
                self.start[empty] = Some(s);
                s
            }
        };
        if matched || hay.is_empty() {
            return Some(matched);
        }
        let idle = match self.idle {
            Some(i) => i,
            None => {
                let (set, _) = self.closure(re, &[0], false, false);
                let i = self.intern(set);
                self.idle = Some(i);
                i
            }
        };
        let last = hay.len() - 1;
        let mut pos = 0;
        loop {
            let b = hay[pos];
            let mut t = self.trans[state as usize * 256 + usize::from(b)];
            if t == UNKNOWN {
                if self.full() {
                    return None;
                }
                t = self.compute(re, state, b);
            }
            if pos == last {
                return Some(t & 2 != 0);
            }
            if t & 1 != 0 {
                return Some(true);
            }
            state = t >> 2;
            pos += 1;
            if state == idle {
                if re.anchored {
                    // 行頭に固定したパターンで進行中のものが無い (これ以上一致しない)
                    return Some(false);
                }
                if !re.can_be_empty && !re.first.contains(hay[pos]) {
                    // 何も進行していなければ、次の候補の位置まで飛ばす
                    match re.next_candidate(hay, pos) {
                        Some(p) => pos = p,
                        None => return Some(false),
                    }
                }
            }
        }
    }
}
