//! 記録に読み込んだ値で行を並べ替える。
//!
//! 値 (`pfx`・`aux`) で並べ替え、値がすべて等しい行の組ごとに、続き (キーの残り・次のキー・
//! 行全体) の値を記録に読み込み直して並べ替えることを、行が分かれるか、等しいと分かるまで
//! 繰り返す。比較のたびに 2 つの行を読むのと違い、行の内容を読むのは 1 段につき 1 度で済み、
//! 比較は記録の中の整数の比較だけになる。

use std::cmp::Ordering;
use std::sync::atomic::{self, AtomicBool, AtomicUsize};
use std::sync::{Mutex, PoisonError};

use crate::engine::{parallel_scope, Settings};
use crate::key::{key_bounds, Ignore};
use crate::rec::{Pos, Rec, DROPPED, PREFETCH};
use crate::version::version_word;
use fsh_common::filevercmp::{common_version_prefix, without_suffix};

/// これ以下の行数の組は、値を読み込み直さずに行を比べて並べ替える。
const SMALL: usize = 8;

/// 同じキー (か行全体) の続きを読んでもほとんど分かれない ([`Stage::is_stalled`]) 段数の上限。
/// 超えたら行を比べて並べ替える。それ以外の段では組の行数が半分以下になるので、少しずつしか
/// 分かれない入力でも、段数はキーごとに行数の対数程度に収まる。
const MAX_STALLS: usize = 1;

/// 全体の段数の上限。超えたら行を比べて並べ替える (`-k` が非常に多いときに、再帰でスタックを
/// 使い切らないようにする)。
const MAX_DEPTH: usize = 64;

/// 行を比べて並列に並べ替えるときの、1 つのスレッドの最小の行数。
const LINES_PER_THREAD: usize = 8 * 1024;

/// 組の行に共通する部分を読み飛ばす最小の長さ (1 度の読み込みで値に入る程度)。
const MIN_SKIP: usize = 16;

/// 値を読み込んだ行の並びの状態。
#[derive(Clone, Copy)]
struct Stage {
    pos: Pos,
    /// 組を分けるのに使う `aux` のビット。
    mask: u64,
    /// 値を読み込んだ行の数。
    lines: usize,
    /// `pos` のキーで、ほとんど分かれずに続きを読んだ段数。
    stalls: usize,
    /// 続きや次のキーを読んだ段数の合計。
    depth: usize,
    /// `-V` のキーのうち、すべての行で同じと分かっている先頭の長さ ([`Settings::load_version`])。
    same: usize,
}

impl Stage {
    /// 値の等しい `n` 行が、読み込んだ行の半分より多いか (そのような組は多くても 1 つ)。
    fn is_stalled(&self, n: usize) -> bool {
        n > self.lines / 2
    }

    /// 値の等しい `n` 行を、続きを読まずに行を比べて並べ替えるか。
    fn gives_up(&self, n: usize) -> bool {
        self.stalls >= MAX_STALLS && self.is_stalled(n)
    }
}

/// `b` が、`a` と同じキー (か行全体) の続きか。
fn continues(a: Pos, b: Pos) -> bool {
    match (a, b) {
        (Pos::Line(_), Pos::Line(_)) => true,
        (Pos::Key(j) | Pos::KeyRest(j), Pos::KeyRest(k)) => j == k,
        _ => false,
    }
}

/// 行に読み込んだ値。
struct Loaded {
    pos: Pos,
    /// すべての行の値が正確か (`Comparator::load`)。
    exact: bool,
    stalls: usize,
    depth: usize,
    same: usize,
}

/// 並べ替えに使う値。`mask` で選んだビットだけの `aux` を `pfx` に続ける。
#[inline(always)]
fn words(r: &Rec, mask: u64) -> u128 {
    u128::from(r.pfx) << 64 | u128::from(r.aux & mask)
}

/// `a` と `b` の共通の先頭の長さ。
fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    const N: usize = 32;
    let blocks = a
        .chunks_exact(N)
        .zip(b.chunks_exact(N))
        .take_while(|(x, y)| x == y)
        .count();
    let done = blocks * N;
    let same = a[done..].iter().zip(&b[done..]).take_while(|(x, y)| x == y);
    done + same.count()
}

/// 並列に処理するときの作業領域 (`None` なら呼び出したスレッドだけで処理する)。
type Workspace<'a> = Option<&'a mut Vec<Rec>>;

impl Settings<'_> {
    /// `recs` を並べ替える。`-u` では、同じキーの 2 行目以降の `start` を [`DROPPED`] にする。
    pub fn sort_recs(&self, data: &[u8], recs: &mut [Rec]) {
        if recs.len() < 2 {
            return;
        }
        let mut tmp = Vec::new();
        let pos = self.cmp.first_pos();
        let exact = self.load(data, recs, pos, true);
        let loaded = Loaded {
            pos,
            exact,
            stalls: 0,
            depth: 0,
            same: 0,
        };
        self.sort_loaded(data, recs, loaded, Some(&mut tmp));
    }

    /// 値を読み込んだ `recs` を並べ替える。
    fn sort_loaded(&self, data: &[u8], recs: &mut [Rec], loaded: Loaded, mut tmp: Workspace<'_>) {
        let Loaded {
            pos,
            exact,
            stalls,
            depth,
            same,
        } = loaded;
        // 正確でない値があれば、まず `pfx` だけで並べ替える
        let mask = if exact { self.cmp.aux_mask(pos) } else { 0 };
        self.sort_by(recs, tmp.as_deref_mut(), |a, b| {
            words(a, mask).cmp(&words(b, mask))
        });
        let st = Stage {
            pos,
            mask,
            lines: recs.len(),
            stalls,
            depth,
            same,
        };
        self.refine(data, recs, st, tmp);
    }

    /// `f` で並べ替える。
    fn sort_by<F>(&self, recs: &mut [Rec], tmp: Workspace<'_>, f: F)
    where
        F: Fn(&Rec, &Rec) -> Ordering + Sync + Send + Copy,
    {
        match tmp {
            Some(tmp) => self.par_sort_by(recs, tmp, self.threads_for(recs.len()), f),
            None => recs.sort_unstable_by(f),
        }
    }

    /// 行を比べる関数 `f` で並べ替える ([`Self::sort_by`] より少ない行数から並列にする)。
    fn sort_by_cmp<F>(&self, recs: &mut [Rec], tmp: Workspace<'_>, f: F)
    where
        F: Fn(&Rec, &Rec) -> Ordering + Sync + Send + Copy,
    {
        match tmp {
            Some(tmp) => {
                let threads = self.nthreads.min(recs.len() / LINES_PER_THREAD).max(1);
                self.par_sort_by(recs, tmp, threads, f);
            }
            None => recs.sort_unstable_by(f),
        }
    }

    /// `st` の値で並べ替え済みの `recs` の、値が等しい組を並べ替える。
    fn refine(&self, data: &[u8], recs: &mut [Rec], st: Stage, mut tmp: Workspace<'_>) {
        let word = |r: &Rec| words(r, st.mask);
        let threads = match tmp {
            Some(_) => self.threads_for(recs.len()),
            None => 1,
        };
        if threads <= 1 {
            for g in recs.chunk_by_mut(|a, b| word(a) == word(b)) {
                if g.len() > 1 {
                    self.sort_group(data, g, st, tmp.as_deref_mut());
                }
            }
            return;
        }
        // 組の境目で分けて並列に処理する。大きな組は、後で 1 つずつ全スレッドで処理する
        let per = recs.len().div_ceil(threads * 8);
        // 行を比べて並べ替えるときに、全スレッドで分けられる行数
        let share = self.nthreads * LINES_PER_THREAD;
        let mut parts = Vec::new();
        let mut large = Vec::new();
        let mut rest = recs;
        while !rest.is_empty() {
            // `per` 番目の行を含む組 (lo..hi) までで区切る
            let at = per.min(rest.len()) - 1;
            let w = word(&rest[at]);
            let lo = rest[..at].partition_point(|r| word(r) < w);
            let hi = at + rest[at..].partition_point(|r| word(r) == w);
            // 行を比べて並べ替える組 (半分より多い組は、続きを読んでもあまり分かれずにそうなる
            // ことが多い) は時間がかかるので、全スレッドで分けられるなら 1 つずつ処理する
            let n = hi - lo;
            let is_large = self.threads_for(n) > 1
                || st.is_stalled(n)
                || (st.mask == 0 && n >= share && !rest[lo..hi].iter().all(Rec::is_exact));
            let (head, tail) = rest.split_at_mut(hi);
            rest = tail;
            if is_large {
                let (small, group) = head.split_at_mut(lo);
                parts.push(small);
                large.push(group);
            } else {
                parts.push(head);
            }
        }
        let queue = Mutex::new(parts.into_iter());
        parallel_scope(|s| {
            for _ in 0..threads {
                s.spawn(|| loop {
                    let part = queue.lock().unwrap_or_else(PoisonError::into_inner).next();
                    let Some(part) = part else { break };
                    self.refine(data, part, st, None);
                });
            }
        });
        for g in large {
            self.sort_group(data, g, st, tmp.as_deref_mut());
        }
    }

    /// `st` の値が等しい組を並べ替える。
    fn sort_group(&self, data: &[u8], g: &mut [Rec], st: Stage, tmp: Workspace<'_>) {
        let mut pos = st.pos;
        if g.len() <= SMALL || st.depth >= MAX_DEPTH {
            return self.sort_by_lines(data, g, pos, tmp);
        }
        let mut next = match pos {
            Pos::Key(k) if st.mask == 0 => {
                if g.iter().all(Rec::is_exact) {
                    // 値が正確な行だけの組なので、`aux` でさらに分ける
                    let loaded = Loaded {
                        pos,
                        exact: true,
                        stalls: st.stalls,
                        depth: st.depth,
                        same: 0,
                    };
                    return self.sort_loaded(data, g, loaded, tmp);
                }
                if !self.same_keys(data, g, k) {
                    if !st.gives_up(g.len()) {
                        if let Some(same) = self.load_version(data, g, k, st.same, tmp.is_some()) {
                            let loaded = Loaded {
                                pos,
                                exact: false,
                                stalls: st.stalls + usize::from(st.is_stalled(g.len())),
                                depth: st.depth + 1,
                                same,
                            };
                            return self.sort_loaded(data, g, loaded, tmp);
                        }
                    }
                    return self.sort_by_lines(data, g, pos, tmp);
                }
                self.cmp.after_key(k)
            }
            _ => self.cmp.next_pos(pos, &g[0]),
        };
        if next.is_some_and(|p| continues(pos, p)) && st.gives_up(g.len()) {
            return self.sort_by_lines(data, g, pos, tmp);
        }
        while let Some(p) = next {
            if matches!(p, Pos::KeyRest(_)) && g.iter().any(|r| r.bounds().is_none()) {
                return self.sort_by_lines(data, g, pos, tmp);
            }
            pos = self.skip_common(data, g, p, tmp.is_some());
            let exact = self.load(data, g, pos, tmp.is_some());
            let (mask, first) = (self.cmp.aux_mask(pos), g[0]);
            if !exact || g.iter().any(|r| words(r, mask) != words(&first, mask)) {
                let stalls = if continues(st.pos, pos) {
                    st.stalls + usize::from(st.is_stalled(g.len()))
                } else {
                    0
                };
                let loaded = Loaded {
                    pos,
                    exact,
                    stalls,
                    depth: st.depth + 1,
                    same: 0,
                };
                return self.sort_loaded(data, g, loaded, tmp);
            }
            next = self.cmp.next_pos(pos, &first);
        }
        // すべて等しい
        if self.cmp.unique {
            let first = (0..g.len()).min_by_key(|&i| g[i].start).unwrap_or(0);
            g.swap(0, first);
            for r in &mut g[1..] {
                r.start = DROPPED;
            }
        } else if self.cmp.stable {
            self.sort_by(g, tmp, |a, b| a.start.cmp(&b.start));
        }
    }

    /// `pos` の `pfx` が等しい組を、行を比べて並べ替える。
    fn sort_by_lines(&self, data: &[u8], g: &mut [Rec], pos: Pos, tmp: Workspace<'_>) {
        let cmp = |a: &Rec, b: &Rec| self.cmp.cmp_rest(pos, a.line(data), a, b.line(data), b);
        if !(self.cmp.stable || self.cmp.unique) {
            return self.sort_by_cmp(g, tmp, cmp);
        }
        // 等しい行は入力の順 (塊の中の位置) にする
        self.sort_by_cmp(g, tmp, |a, b| cmp(a, b).then(a.start.cmp(&b.start)));
        if self.cmp.unique {
            let mut kept = g[0];
            for r in &mut g[1..] {
                if cmp(&kept, r) == Ordering::Equal {
                    r.start = DROPPED;
                } else {
                    kept = *r;
                }
            }
        }
    }

    /// `k` 番目のキーの内容が、すべての行で同じバイト列か (同じなら、どの種類の比較でも等しい)。
    fn same_keys(&self, data: &[u8], g: &[Rec], k: usize) -> bool {
        let key = |r: &Rec| {
            let line = r.line(data);
            let bounds = r.bounds();
            let (b, l) =
                bounds.unwrap_or_else(|| key_bounds(line, &self.cmp.keys[k], self.cmp.tab));
            &line[b..l.max(b)]
        };
        let first = key(&g[0]);
        g[1..].iter().all(|r| key(r) == first)
    }

    /// `-V` のキーが `prev` バイトより長く共通していれば、その後ろの値を全行の `pfx` に読み込み、共通する
    /// 長さを返す。
    ///
    /// 共通する部分は、拡張子に掛からず、数字の並びの途中で終わらない範囲にする。その範囲が同じ行の順序は
    /// 続きだけで決まる (拡張子を除いた部分が同じ行の値は等しくなり、後で行を比べて並べ替える)。
    fn load_version(
        &self,
        data: &[u8],
        g: &mut [Rec],
        k: usize,
        prev: usize,
        parallel: bool,
    ) -> Option<usize> {
        let key = &self.cmp.keys[k];
        if !key.version || key.ignore != Ignore::None || key.translate {
            return None;
        }
        let text = |r: &Rec| {
            let line = r.line(data);
            r.bounds().map(|(b, l)| without_suffix(&line[b..l]))
        };
        let first = text(&g[0])?;
        // `.`・`..`・`.` で始まる名前は、先頭の値で分かれている
        let common = AtomicUsize::new(first.len());
        self.for_each_part(g, parallel, |part| {
            let n = part.iter().fold(first.len(), |n, r| {
                text(r).map_or(0, |t| common_version_prefix(&first[..n], t))
            });
            common.fetch_min(n, atomic::Ordering::Relaxed);
        });
        let same = common.into_inner();
        if same <= prev {
            return None;
        }
        let inv = if key.reverse { !0 } else { 0 };
        self.for_each_part(g, parallel, |part| {
            for r in part {
                let t = text(r).unwrap_or_default();
                r.pfx = version_word(&t[same..]) ^ inv;
            }
        });
        Some(same)
    }

    /// 全行に `pos` の値を読み込み、すべての値が正確か (`Comparator::load`) を返す。
    fn load(&self, data: &[u8], recs: &mut [Rec], pos: Pos, parallel: bool) -> bool {
        let exact = AtomicBool::new(true);
        self.for_each_part(recs, parallel, |part| {
            let mut all = true;
            for i in 0..part.len() {
                if let Some(next) = part.get(i + PREFETCH) {
                    next.prefetch(data);
                }
                let r = &mut part[i];
                all &= self.cmp.load(r.line(data), pos, r);
            }
            exact.fetch_and(all, atomic::Ordering::Relaxed);
        });
        exact.into_inner()
    }

    /// 組の全行に共通する部分が長そうなら、`pos` をその後まで進める。
    fn skip_common(&self, data: &[u8], g: &mut [Rec], pos: Pos, parallel: bool) -> Pos {
        let tail = |r: &Rec| {
            let line = r.line(data);
            match pos {
                Pos::Line(off) => &line[off..],
                _ => r.bounds().map_or(&line[..0], |(b, l)| &line[b..l]),
            }
        };
        if matches!(pos, Pos::Key(_)) {
            return pos;
        }
        let first = tail(&g[0]);
        // 全行を読む前に、一部の行だけで確かめる
        let sample = g.iter().step_by(g.len().div_ceil(SMALL));
        if sample.fold(first.len(), |n, r| common_prefix(&first[..n], tail(r))) < MIN_SKIP {
            return pos;
        }
        let common = AtomicUsize::new(first.len());
        self.for_each_part(g, parallel, |part| {
            let n = part
                .iter()
                .fold(first.len(), |n, r| common_prefix(&first[..n], tail(r)));
            common.fetch_min(n, atomic::Ordering::Relaxed);
        });
        let n = common.into_inner();
        if let Pos::Line(off) = pos {
            return Pos::Line(off + n);
        }
        for r in g {
            r.advance_bounds(n);
        }
        pos
    }

    /// `recs` を分けて `f` で処理する (`parallel` で行が多ければ並列に)。
    fn for_each_part(&self, recs: &mut [Rec], parallel: bool, f: impl Fn(&mut [Rec]) + Sync) {
        let threads = if parallel {
            self.threads_for(recs.len())
        } else {
            1
        };
        if threads <= 1 {
            return f(recs);
        }
        let per = recs.len().div_ceil(threads);
        parallel_scope(|s| {
            for part in recs.chunks_mut(per) {
                s.spawn(|| f(part));
            }
        });
    }
}
