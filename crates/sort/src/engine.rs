//! 並べ替え・マージ・検査の本体。
//!
//! - 入力をメモリの上限 (`-S`、指定が無ければ物理メモリから決める) まで読み、行の配列を
//!   並べ替える。各行には最初のキーの比較の順序を保つ 64 ビットの値 (`pfx`) を先に求めて
//!   おき、それが等しいときだけキーを比べ直す。
//! - 行が多ければ、配列を `--parallel` 個に分けてスレッドで並べ替え、並列にマージする。
//! - 上限に収まらなければ、並べ替えた塊を一時ファイルに書き、最後に `--batch-size` 個ずつ
//!   マージする (GNU の `merge` と同じ手順)。

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex, PoisonError};

use fsh_common::out::Out;
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::OutFile;

use crate::compare::Comparator;
use crate::debug;
use crate::input::{self, die, Failure, Input, LineReader};
use crate::key::key_bounds;
use crate::tempfile::{AbnormalExit, Temp, TempFactory, TempWriter};

/// 並べ替える行。
#[derive(Clone, Copy, Debug, Default)]
pub struct Rec {
    /// 最初のキーの比較の順序を保つ値。
    pub pfx: u64,
    /// 行の開始位置。
    pub start: usize,
    /// 行の長さ (区切りを含まない)。最上位のビットは `EXACT`。
    len: usize,
    /// `EXACT` なら `pfx` に入りきらなかったキーの残り (`Prefix::rest`) と、余ったビットに
    /// 行全体の比較の順序を保つ値 (`Comparator::line_prefix`) の上位 (`-s`・`-u` では 0)。
    /// そうでなければ最初のキーの範囲 (`pack_bounds`)。
    aux: u64,
}

/// `Rec::len` の印: `pfx` と `aux` が等しい `EXACT` の行同士は、キーも等しい
/// (行を読まずに分かる)。`aux` が異なれば、その順序がキー・行全体の順の比較と一致する。
/// 行の長さは `isize::MAX` 以下なので最上位のビットは空いている。
const EXACT: usize = 1 << (usize::BITS - 1);

/// キーの範囲を記録できない (比較のたびに求める) ことを表す `Rec::aux` の値。
const NO_BOUNDS: u64 = u64::MAX;

/// 最初のキーの範囲 (行の先頭からの位置) を `Rec::aux` に詰める。
fn pack_bounds(b: usize, l: usize) -> u64 {
    match (u32::try_from(b), u32::try_from(l)) {
        (Ok(b), Ok(l)) => u64::from(b) << 32 | u64::from(l),
        _ => NO_BOUNDS,
    }
}

impl Rec {
    /// まだ `pfx` を求めていない行。
    fn new(start: usize, len: usize) -> Rec {
        Rec {
            pfx: 0,
            start,
            len,
            aux: 0,
        }
    }

    #[inline]
    fn line_len(&self) -> usize {
        self.len & !EXACT
    }

    /// 記録した最初のキーの範囲 (`EXACT` の行と、記録できなかった行では `None`)。
    #[inline]
    fn bounds(&self) -> Option<(usize, usize)> {
        if self.len & EXACT != 0 || self.aux == NO_BOUNDS {
            None
        } else {
            Some(((self.aux >> 32) as usize, self.aux as u32 as usize))
        }
    }
}

/// 行の記録の大きさ。
const REC_SIZE: usize = std::mem::size_of::<Rec>();

/// 塊の大きさの下限 (確保に失敗して上限を半分にするときの下限)。
const MIN_BUDGET: usize = 64 << 10;

/// 並列に処理する最小の行数 (GNU の `SUBTHREAD_LINES_HEURISTIC`)。
const SUBTHREAD_LINES: usize = 128 * 1024;

/// 書き出すときに 1 つのスレッドが一度に集める行数。
const GATHER_LINES: usize = 32 * 1024;

/// 並べ替えの設定。
pub struct Settings<'a> {
    pub cmp: &'a Comparator,
    pub eol: u8,
    /// 最終の出力に `--debug` の注釈を付ける。
    pub debug: bool,
    pub utf8: bool,
    pub nthreads: usize,
    pub nmerge: usize,
    /// メモリの上限 (バイト)。
    pub budget: usize,
    pub temps: &'a TempFactory,
    /// GNU が並べ替えのスレッドの管理領域を確保できずに `memory exhausted` で終わる
    /// (`--parallel` が非常に大きい)。
    pub threads_oom: bool,
}

/// 最終の出力先。
pub struct Output {
    /// 書き始めたら作る (`-o` のファイルを切り詰めてから)。
    out: Option<Out>,
    /// 書き始める前の出力先。
    file: Option<OutFile>,
    /// `-o` のファイル名 (`None` は標準出力)。
    name: Option<OsString>,
}

impl Output {
    /// 書き始める前の出力先のファイルの識別子 (`-m` の入力が出力先と同じかの判定に使う。
    /// GNU の `avoid_trashing_input` が標準出力か `-o` のファイルを `fstat` するのと同じ)。
    pub fn file_id(&self) -> Option<crate::sys::FileId> {
        self.file.as_ref().and_then(|f| crate::sys::file_id(f))
    }

    pub fn new(file: impl Into<OutFile>, name: Option<OsString>) -> Output {
        Output {
            out: None,
            file: Some(file.into()),
            name,
        }
    }

    /// 書き始める (`-o` のファイルは切り詰める。GNU の `stream_open (file, "w")`)。
    fn out(&mut self, utf8: bool) -> Result<&mut Out, Failure> {
        if self.out.is_none() {
            let file = self.file.take().expect("書き始める前の出力先がある");
            if self.name.is_some() {
                fsh_common::closeout::ignore_stdout();
                if let Err(e) = file.set_len(0) {
                    let regular = file.metadata().map_or(true, |m| m.is_file());
                    if regular {
                        let name = self.name.as_deref().unwrap_or_default();
                        return Err(Failure::fatal(format!(
                            "{}: error truncating: {}",
                            shell_quote_os(name, Style::IfNeeded, utf8),
                            fsh_common::io_error_message(&e)
                        )));
                    }
                }
            }
            self.out = Some(Out::new("sort", file));
        }
        Ok(self.out.as_mut().expect("作った"))
    }

    fn fail(&self, e: &io::Error, utf8: bool) -> Failure {
        if fsh_common::is_broken_pipe(e) {
            return Failure::BrokenPipe;
        }
        self.stdout_error(die("write failed", self.name.as_deref(), e, utf8))
    }

    /// GNU の `close_stdout` が終了時に出す `sort: write error` の行も加える (GNU は `-o` の
    /// ファイルも標準出力に付け替えて書くので、どちらの出力先でも同じ)。
    fn stdout_error(&self, f: Failure) -> Failure {
        match f {
            Failure::Fatal(mut msg) => {
                msg.extend_from_slice(b"\nsort: write error");
                Failure::Fatal(msg)
            }
            f => f,
        }
    }

    /// 出力を書き出して終える。
    pub fn finish(mut self, utf8: bool) -> Result<(), Failure> {
        let r = self.out(utf8)?.flush();
        r.map_err(|e| {
            if fsh_common::is_broken_pipe(&e) {
                Failure::BrokenPipe
            } else {
                self.stdout_error(die("fflush failed", self.name.as_deref(), &e, utf8))
            }
        })?;
        // 閉じるときの失敗は、GNU では終了時の close_stdout が報告する (標準出力は、本実装でも
        // 終了時に closeout のフックが閉じて確かめる)
        if self.name.is_none() {
            return Ok(());
        }
        match self.out.take().map(Out::close) {
            Some(Err(e)) => Err(Failure::fatal(format!(
                "write error: {}",
                fsh_common::io_error_message(&e)
            ))),
            _ => Ok(()),
        }
    }
}

/// 行の書き出し先 (最終の出力か一時ファイル)。
trait Sink {
    fn line(&mut self, line: &[u8], set: &Settings<'_>) -> Result<(), Failure>;
    /// 区切りまで含めて並べた複数の行を書く (`--debug` の注釈は付けない)。
    fn block(&mut self, data: &[u8], set: &Settings<'_>) -> Result<(), Failure>;
}

impl Sink for Output {
    #[inline]
    fn line(&mut self, line: &[u8], set: &Settings<'_>) -> Result<(), Failure> {
        let out = self.out(set.utf8)?;
        let r = if set.debug {
            debug::write_debug_line(out, line, set.cmp, set.utf8)
        } else {
            out.write(line).and_then(|()| out.push(set.eol))
        };
        r.map_err(|e| self.fail(&e, set.utf8))
    }

    fn block(&mut self, data: &[u8], set: &Settings<'_>) -> Result<(), Failure> {
        let r = self.out(set.utf8)?.write(data);
        r.map_err(|e| self.fail(&e, set.utf8))
    }
}

struct TempSink {
    w: TempWriter,
}

impl Sink for TempSink {
    #[inline]
    fn line(&mut self, line: &[u8], set: &Settings<'_>) -> Result<(), Failure> {
        self.w
            .write_all(line)
            .and_then(|()| self.w.write_all(&[set.eol]))
            .map_err(|e| die("write failed", Some(self.w.name()), &e, set.utf8))
    }

    fn block(&mut self, data: &[u8], set: &Settings<'_>) -> Result<(), Failure> {
        self.w
            .write_all(data)
            .map_err(|e| die("write failed", Some(self.w.name()), &e, set.utf8))
    }
}

impl Settings<'_> {
    #[inline]
    fn line<'d>(&self, data: &'d [u8], r: &Rec) -> &'d [u8] {
        &data[r.start..r.start + r.line_len()]
    }

    /// 行を比べる (`pfx` が等しいときに呼ぶ)。
    #[inline]
    fn full_cmp(&self, la: &[u8], ra: &Rec, lb: &[u8], rb: &Rec) -> Ordering {
        let cmp = self.cmp;
        if cmp.keys.is_empty() {
            return cmp.compare_lines(la, lb);
        }
        if ra.len & rb.len & EXACT != 0 {
            let o = ra.aux.cmp(&rb.aux);
            if o != Ordering::Equal || cmp.stable || cmp.unique {
                return o;
            }
            // キーは等しい。残るのは最後の手段の行全体の比較だけ
            return cmp.compare_lines(la, lb);
        }
        cmp.compare(la, lb, (ra.bounds(), rb.bounds()))
    }

    #[inline]
    fn rec_cmp(&self, data: &[u8], a: &Rec, b: &Rec) -> Ordering {
        match a.pfx.cmp(&b.pfx) {
            Ordering::Equal => self.full_cmp(self.line(data, a), a, self.line(data, b), b),
            o => o,
        }
    }

    /// 行 `line` の記録の `pfx`・`aux` と `EXACT` の印を求める。
    fn prepare_one(&self, line: &[u8], r: &mut Rec) {
        let cmp = self.cmp;
        r.len = line.len();
        match cmp.keys.first() {
            None => {
                r.pfx = cmp.line_prefix(line);
                r.aux = NO_BOUNDS;
            }
            Some(key) => {
                let (b, l) = key_bounds(line, key, cmp.tab);
                let p = cmp.prefix(line, (b, l));
                r.pfx = p.code;
                if p.exact && cmp.keys.len() == 1 {
                    r.len |= EXACT;
                    r.aux = p.rest;
                    if !cmp.stable && !cmp.unique {
                        r.aux |= cmp.line_prefix(line) >> p.rest_bits;
                    }
                } else {
                    r.aux = pack_bounds(b, l);
                }
            }
        }
    }

    fn threads_for(&self, n: usize) -> usize {
        if n < SUBTHREAD_LINES {
            1
        } else {
            self.nthreads.clamp(1, n / (SUBTHREAD_LINES / 2))
        }
    }

    /// 全行の `pfx` を求める。
    fn prepare(&self, data: &[u8], recs: &mut [Rec]) {
        let threads = self.threads_for(recs.len());
        if threads <= 1 {
            for r in recs.iter_mut() {
                let line = self.line(data, r);
                self.prepare_one(line, r);
            }
            return;
        }
        let per = recs.len().div_ceil(threads);
        parallel_scope(|s| {
            for part in recs.chunks_mut(per) {
                s.spawn(move || {
                    for r in part.iter_mut() {
                        let line = self.line(data, r);
                        self.prepare_one(line, r);
                    }
                });
            }
        });
    }

    /// 行を並べ替える。
    fn sort_recs(&self, data: &[u8], recs: &mut Vec<Rec>) {
        // 安定な並べ替え (-s・-u) は、等しい行を入力の順 (塊の中の位置) で比べる全順序にして
        // 不安定な並べ替えで行う。作業領域を確保しない (スレッドの中でメモリを確保しない)
        if self.cmp.stable || self.cmp.unique {
            self.sort_recs_by(recs, |a: &Rec, b: &Rec| {
                self.rec_cmp(data, a, b).then(a.start.cmp(&b.start))
            });
        } else {
            self.sort_recs_by(recs, |a: &Rec, b: &Rec| self.rec_cmp(data, a, b));
        }
    }

    /// 比較関数 `f` (全順序) で並べ替える。
    fn sort_recs_by<F>(&self, recs: &mut Vec<Rec>, f: F)
    where
        F: Fn(&Rec, &Rec) -> Ordering + Sync + Send + Copy,
    {
        let n = recs.len();
        let threads = self.threads_for(n);
        // マージの複写先。確保できなければ 1 つのスレッドで並べ替える
        let mut tmp: Vec<Rec> = Vec::new();
        if threads <= 1 || tmp.try_reserve_exact(n).is_err() {
            recs.sort_unstable_by(f);
            return;
        }
        crate::sys::advise_huge_pages(&tmp);
        tmp.resize(n, Rec::default());
        let per = n.div_ceil(threads);
        parallel_scope(|s| {
            for part in recs.chunks_mut(per) {
                s.spawn(move || part.sort_unstable_by(f));
            }
        });
        let mut runs: Vec<(usize, usize)> =
            (0..n).step_by(per).map(|s| (s, (s + per).min(n))).collect();
        let mut src_is_recs = true;
        while runs.len() > 1 {
            let (src, dst): (&[Rec], &mut [Rec]) = if src_is_recs {
                (&recs[..], &mut tmp[..])
            } else {
                (&tmp[..], &mut recs[..])
            };
            let pairs = runs.len() / 2;
            let per_pair = (threads / pairs).max(1);
            let mut next_runs = Vec::with_capacity(runs.len().div_ceil(2));
            parallel_scope(|s| {
                let mut rest = dst;
                let mut offset = 0;
                for pair in runs.chunks(2) {
                    let (lo, hi) = (pair[0].0, pair[pair.len() - 1].1);
                    let (out, tail) = std::mem::take(&mut rest).split_at_mut(hi - offset);
                    let out = &mut out[lo - offset..];
                    rest = tail;
                    offset = hi;
                    next_runs.push((lo, hi));
                    if pair.len() == 1 {
                        out.copy_from_slice(&src[lo..hi]);
                        continue;
                    }
                    let mid = pair[0].1;
                    let (a, b) = (&src[lo..mid], &src[mid..hi]);
                    if per_pair > 1 {
                        par_merge(a, b, out, per_pair, &f);
                    } else {
                        s.spawn(move || seq_merge(a, b, out, &f));
                    }
                }
            });
            runs = next_runs;
            src_is_recs = !src_is_recs;
        }
        if !src_is_recs {
            std::mem::swap(recs, &mut tmp);
        }
    }
}

/// 並列処理のスレッドのスタックの大きさ (深い再帰はしない。アドレス空間の上限があるときに
/// 予約する量を減らす)。
const THREAD_STACK: usize = 512 << 10;

type Task<'scope> = Box<dyn FnOnce() + Send + 'scope>;

/// 実行中の仕事。スレッドが仕事を始める前に失敗したら、呼び出し元で実行する。
struct Job<'scope> {
    handle: std::thread::ScopedJoinHandle<'scope, ()>,
    task: Arc<Mutex<Option<Task<'scope>>>>,
}

/// スレッドを作れないときに呼び出し元のスレッドで仕事を実行するスコープ
/// (GNU も `pthread_create` に失敗すると逐次に処理する)。
struct Par<'scope, 'env> {
    scope: &'scope std::thread::Scope<'scope, 'env>,
    jobs: RefCell<Vec<Job<'scope>>>,
}

impl<'scope> Par<'scope, '_> {
    fn spawn<F: FnOnce() + Send + 'scope>(&self, f: F) {
        // 作るのに失敗すると渡したクロージャは返ってこないので、共有の置き場から取り出す
        let task: Arc<Mutex<Option<Task<'scope>>>> = Arc::new(Mutex::new(Some(Box::new(f))));
        let shared = Arc::clone(&task);
        let spawned = std::thread::Builder::new()
            .stack_size(THREAD_STACK)
            .spawn_scoped(self.scope, move || {
                if let Some(f) = take_task(&shared) {
                    f();
                }
            });
        match spawned {
            Ok(handle) => self.jobs.borrow_mut().push(Job { handle, task }),
            Err(_) => {
                if let Some(f) = take_task(&task) {
                    f();
                }
            }
        }
    }
}

fn take_task<'scope>(task: &Mutex<Option<Task<'scope>>>) -> Option<Task<'scope>> {
    task.lock().unwrap_or_else(PoisonError::into_inner).take()
}

/// `std::thread::scope` と同じだが、スレッドを作れない・始められない場合は呼び出し元で処理する。
fn parallel_scope<'env, R>(f: impl for<'scope> FnOnce(&Par<'scope, 'env>) -> R) -> R {
    std::thread::scope(|scope| {
        let par = Par {
            scope,
            jobs: RefCell::new(Vec::new()),
        };
        let r = f(&par);
        for job in par.jobs.into_inner() {
            if let Err(payload) = job.handle.join() {
                // 仕事を始める前の失敗 (シグナル用のスタックを確保できない等) なら仕事が残っている
                match take_task(&job.task) {
                    Some(task) => task(),
                    None => std::panic::resume_unwind(payload),
                }
            }
        }
        r
    })
}

/// 安定なマージ (等しければ `a` を先にする)。
fn seq_merge<F: Fn(&Rec, &Rec) -> Ordering>(a: &[Rec], b: &[Rec], out: &mut [Rec], f: &F) {
    let (mut i, mut j, mut k) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        if f(&b[j], &a[i]) == Ordering::Less {
            out[k] = b[j];
            j += 1;
        } else {
            out[k] = a[i];
            i += 1;
        }
        k += 1;
    }
    let ra = a.len() - i;
    out[k..k + ra].copy_from_slice(&a[i..]);
    out[k + ra..].copy_from_slice(&b[j..]);
}

/// マージした結果の先頭 `k` 個のうち `a` から来るものの数。
fn corank<F: Fn(&Rec, &Rec) -> Ordering>(k: usize, a: &[Rec], b: &[Rec], f: &F) -> usize {
    let mut lo = k.saturating_sub(b.len());
    let mut hi = k.min(a.len());
    while lo < hi {
        let i = lo + (hi - lo) / 2;
        let j = k - i;
        if f(&b[j - 1], &a[i]) != Ordering::Less {
            lo = i + 1;
        } else {
            hi = i;
        }
    }
    lo
}

/// `threads` 個のスレッドで安定なマージをする。
fn par_merge<F: Fn(&Rec, &Rec) -> Ordering + Sync>(
    a: &[Rec],
    b: &[Rec],
    out: &mut [Rec],
    threads: usize,
    f: &F,
) {
    let n = out.len();
    let per = n.div_ceil(threads);
    parallel_scope(|s| {
        let mut rest = out;
        let mut prev = (0, 0);
        let mut k = 0;
        while k < n {
            let next_k = (k + per).min(n);
            let i = corank(next_k, a, b, f);
            let cur = (i, next_k - i);
            let (part, tail) = std::mem::take(&mut rest).split_at_mut(next_k - k);
            rest = tail;
            let (pa, pb) = (&a[prev.0..cur.0], &b[prev.1..cur.1]);
            s.spawn(move || seq_merge(pa, pb, part, f));
            prev = cur;
            k = next_k;
        }
    });
}

/// 入力を塊ごとに読む。
struct ChunkReader<'a> {
    files: &'a [OsString],
    next_file: usize,
    current: Option<Input>,
    /// 前の塊に入りきらなかったデータ。
    carry: Vec<u8>,
    /// 返した塊の `data` のうち、次の塊に回す部分の開始位置 (`recycle` で `carry` に移す)。
    carry_from: Option<usize>,
    eol: u8,
    utf8: bool,
    nthreads: usize,
    /// メモリの上限 (確保に失敗すると半分にする)。
    budget: usize,
}

/// `data[scanned..]` の中の行を `recs` に加え、次の行の開始位置を返す。
/// `line_start` は `scanned` より前から続いている行の開始位置。
///
/// 大きいときは区間に分けて、区切りを数えてから各区間の行を並列に書き込む
/// (新しく確保した行の配列へのページフォールトも並列になる)。
/// 行の配列を広げられなければ何もせずに `None` を返す。
fn split_lines(
    data: &[u8],
    scanned: usize,
    line_start: usize,
    eol: u8,
    nthreads: usize,
    recs: &mut Vec<Rec>,
) -> Option<usize> {
    let len = data.len() - scanned;
    let threads = nthreads.min(len / SPLIT_BYTES).max(1);
    if threads <= 1 {
        let total = memchr::memchr_iter(eol, &data[scanned..]).count();
        reserve_recs(recs, total)?;
        let mut start = line_start;
        for p in memchr::memchr_iter(eol, &data[scanned..]) {
            let end = scanned + p;
            recs.push(Rec::new(start, end - start));
            start = end + 1;
        }
        return Some(start);
    }
    let per = len.div_ceil(threads);
    let ranges: Vec<(usize, usize)> = (0..threads)
        .map(|t| {
            let from = (scanned + t * per).min(data.len());
            (from, (from + per).min(data.len()))
        })
        .collect();
    // 各区間の区切りの位置 (最後のもの) と数
    let mut counts: Vec<(usize, Option<usize>)> = vec![(0, None); threads];
    parallel_scope(|s| {
        for (slot, &(from, to)) in counts.iter_mut().zip(&ranges) {
            s.spawn(move || {
                let part = &data[from..to];
                let n = memchr::memchr_iter(eol, part).count();
                *slot = (n, memchr::memrchr(eol, part).map(|p| from + p));
            });
        }
    });
    let total: usize = counts.iter().map(|c| c.0).sum();
    let base = recs.len();
    reserve_recs(recs, total)?;
    let spare = &mut recs.spare_capacity_mut()[..total];
    parallel_scope(|s| {
        let mut rest = spare;
        let mut start = line_start;
        for (&(from, to), &(n, last)) in ranges.iter().zip(&counts) {
            let (mine, tail) = std::mem::take(&mut rest).split_at_mut(n);
            rest = tail;
            let first_start = start;
            if let Some(last) = last {
                start = last + 1;
            }
            s.spawn(move || {
                let mut start = first_start;
                for (slot, p) in mine
                    .iter_mut()
                    .zip(memchr::memchr_iter(eol, &data[from..to]))
                {
                    let end = from + p;
                    slot.write(Rec::new(start, end - start));
                    start = end + 1;
                }
            });
        }
    });
    // SAFETY: 各区間のスレッドが、数えた区切りと同じ数の要素 (合計 total 個) を
    // spare_capacity_mut の先頭から隙間なく書き込んだ。
    unsafe { recs.set_len(base + total) };
    Some(
        counts
            .iter()
            .rev()
            .find_map(|c| c.1)
            .map_or(line_start, |last| last + 1),
    )
}

/// 行の配列に `additional` 個の空きを作る (倍々に広げ、だめなら必要な分だけ)。
fn reserve_recs(recs: &mut Vec<Rec>, additional: usize) -> Option<()> {
    let cap = recs.capacity();
    if recs.try_reserve(additional).is_ok() || recs.try_reserve_exact(additional).is_ok() {
        if recs.capacity() != cap {
            crate::sys::advise_huge_pages(recs);
        }
        Some(())
    } else {
        None
    }
}

/// 並列に行を探す最小の大きさ (1 スレッドあたり)。
const SPLIT_BYTES: usize = 1 << 20;

/// 上限の大きさのメモリを確保できるか試し、できなければ半分にしていく (GNU の `initbuf` が
/// バッファを確保できるまで大きさを半分にするのと同じ)。アドレス空間の上限 (`ulimit -v`)
/// があるときに、`-S` で大きな値を指定しても確保に失敗しないようにする。
///
/// 一度でも失敗したら、見つかった大きさの半分にする (行の配列以外に使うバッファや
/// マージの読み込みのバッファの分を残す)。
fn usable_budget(mut budget: usize) -> usize {
    let mut failed = false;
    while budget > MIN_BUDGET {
        let mut probe: Vec<u8> = Vec::new();
        // 確保するだけで触らないので、実際にページは使わない
        if probe.try_reserve_exact(budget).is_ok() {
            break;
        }
        failed = true;
        budget /= 2;
    }
    if failed {
        budget /= 2;
    }
    budget.max(MIN_BUDGET)
}

/// 読んだ塊。
struct Chunk {
    data: Vec<u8>,
    recs: Vec<Rec>,
    /// 入力をすべて読み終えた。
    last: bool,
}

impl ChunkReader<'_> {
    /// 塊が使っているメモリ。行の配列は、並べ替えの作業領域 (並列のマージの複写先・
    /// 安定な並べ替えの作業領域) の分も数える。
    fn usage(data_cap: usize, recs: &Vec<Rec>) -> usize {
        data_cap
            .saturating_add(recs.capacity().saturating_mul(REC_SIZE))
            .saturating_add(recs.len().saturating_mul(REC_SIZE))
    }

    /// `line_start` までを塊として返し、残りは次の塊に回す。
    ///
    /// 残りを写すとメモリが足りないことがあるので、`data` はそのまま返し、使い終わってから
    /// `recycle` で残りを先頭に詰める。
    fn cut(&mut self, data: Vec<u8>, recs: Vec<Rec>, line_start: usize) -> Chunk {
        self.carry_from = Some(line_start);
        Chunk {
            data,
            recs,
            last: false,
        }
    }

    /// 確保に失敗した。行があればそこまでを塊にして上限を半分にする。
    fn out_of_memory(
        &mut self,
        data: Vec<u8>,
        mut recs: Vec<Rec>,
        line_start: usize,
    ) -> Result<Chunk, Failure> {
        if recs.is_empty() {
            return Err(Failure::fatal("memory exhausted"));
        }
        self.budget = (self.budget / 2).max(MIN_BUDGET);
        // 並べ替えと書き出しに使うメモリを空けるため、余分に確保した分を返す
        recs.shrink_to_fit();
        let mut chunk = self.cut(data, recs, line_start);
        chunk.data.shrink_to_fit();
        Ok(chunk)
    }

    /// 使い終わった塊の `data` を受け取り、次の塊に回す部分を先頭に詰めて残す
    /// (領域は残りの大きさまで縮める)。
    fn recycle(&mut self, mut data: Vec<u8>) {
        if let Some(from) = self.carry_from.take() {
            data.drain(..from);
            data.shrink_to_fit();
            self.carry = data;
        }
    }

    /// まだ行が無いうちに確保に失敗したら、上限を半分にしてやり直す (GNU の `initbuf`)。
    fn shrink(&mut self, recs: &[Rec]) -> bool {
        if recs.is_empty() && self.budget > MIN_BUDGET {
            self.budget = (self.budget / 2).max(MIN_BUDGET);
            true
        } else {
            false
        }
    }

    /// `data` に `block` バイトの空きを作る。倍々に広げるが、上限の残りを超えない。
    fn grow(&self, data: &mut Vec<u8>, block: usize, used: usize) -> bool {
        if data.capacity() - data.len() >= block {
            return true;
        }
        let room = self.budget.saturating_sub(used);
        let want = data.capacity().min(room).max(block);
        let ok = data.try_reserve_exact(want).is_ok() || data.try_reserve_exact(block).is_ok();
        if ok {
            crate::sys::advise_huge_pages(data);
        }
        ok
    }

    fn next_chunk(&mut self) -> Result<Chunk, Failure> {
        debug_assert!(self.carry_from.is_none(), "前の塊を recycle していない");
        let mut data = std::mem::take(&mut self.carry);
        let mut recs: Vec<Rec> = Vec::new();
        let mut line_start = 0;
        let mut scanned = 0;
        let eol = self.eol;
        let nthreads = self.nthreads;
        loop {
            let block = (self.budget / 4).clamp(4096, 64 << 20);
            // 読んだ部分を行に分ける
            let mut end = data.len();
            let split = loop {
                match split_lines(&data[..end], scanned, line_start, eol, nthreads, &mut recs) {
                    Some(next) => break Some(next),
                    // 行がまだ無ければ上限を下げ、分ける範囲も狭めてやり直す
                    // (メモリが足りないときに、読んだ分の行の配列を確保できなくても止まらない)
                    None if recs.is_empty() && end - scanned > 4096 => {
                        self.shrink(&recs);
                        end = scanned + (end - scanned) / 2;
                    }
                    None => break None,
                }
            };
            match split {
                Some(next) => line_start = next,
                None if self.shrink(&recs) => continue,
                None => return self.out_of_memory(data, recs, line_start),
            }
            if end < data.len() {
                // 範囲を狭めて分けた (メモリが足りない)。分けた行までで区切る
                return self.out_of_memory(data, recs, line_start);
            }
            scanned = data.len();
            if !recs.is_empty() && Self::usage(data.capacity(), &recs) >= self.budget {
                return Ok(self.cut(data, recs, line_start));
            }
            if self.current.is_none() {
                if self.next_file == self.files.len() {
                    return Ok(Chunk {
                        data,
                        recs,
                        last: true,
                    });
                }
                let name = &self.files[self.next_file];
                self.next_file += 1;
                let inp = input::open(name, self.utf8)?;
                if let Some(size) = inp.size_hint() {
                    // ファイル全体 (上限の半分まで) をまとめて確保しておく。失敗しても続ける
                    let want = usize::try_from(size)
                        .unwrap_or(usize::MAX)
                        .saturating_add(1)
                        .min(self.budget / 2);
                    if data.try_reserve_exact(want).is_ok() {
                        crate::sys::advise_huge_pages(&data);
                    }
                }
                self.current = Some(inp);
            }
            // 空きがあればまずそこに読む (ファイルの大きさの分を確保してあれば広げずに済む)
            let spare = data.capacity() - data.len();
            let limit = if spare > 0 {
                spare.min(block)
            } else {
                let used = Self::usage(data.capacity(), &recs);
                if !self.grow(&mut data, block, used) {
                    if self.shrink(&recs) {
                        continue;
                    }
                    return self.out_of_memory(data, recs, line_start);
                }
                block
            };
            let inp = self.current.as_mut().expect("開いている");
            // 空きがあるので read_to_end は広げない (読み終えると Take が 0 を返す)
            let res = Read::by_ref(inp).take(limit as u64).read_to_end(&mut data);
            match res {
                Ok(n) if n < limit => {
                    // ファイルの終わり。最後の行に区切りが無ければ補う
                    if data.len() > line_start && data.last() != Some(&eol) {
                        if data.try_reserve(1).is_err() {
                            return Err(Failure::fatal("memory exhausted"));
                        }
                        data.push(eol);
                    }
                    self.current = None;
                }
                Ok(_) => {}
                Err(e) => {
                    let name = inp.name.clone();
                    return Err(die("read failed", Some(&name), &e, self.utf8));
                }
            }
        }
    }
}

/// マージの入力。
pub enum MergeInput {
    File(OsString),
    Temp(Temp),
}

/// マージ中の 1 つの入力。
struct Source {
    reader: LineReader,
    name: OsString,
    cur: (usize, usize),
    rec: Rec,
    /// 閉じて開き直せる入力 (名前のあるファイルと閉じてある一時ファイル)。
    origin: Option<MergeInput>,
}

impl Source {
    fn line(&self) -> &[u8] {
        &self.reader.buf()[self.cur.0..self.cur.1]
    }

    /// 次の行に進む。終わりなら偽。
    fn advance(&mut self, set: &Settings<'_>) -> Result<bool, Failure> {
        match self.reader.next_line() {
            Ok(Some(r)) => {
                self.cur = r;
                let line = &self.reader.buf()[r.0..r.1];
                let mut rec = Rec::default();
                set.prepare_one(line, &mut rec);
                self.rec = rec;
                Ok(true)
            }
            Ok(None) => Ok(false),
            Err(e) => Err(read_failure(&e, &self.name, set.utf8)),
        }
    }
}

fn read_failure(e: &io::Error, name: &OsStr, utf8: bool) -> Failure {
    if let Some(a) = e.get_ref().and_then(|x| x.downcast_ref::<AbnormalExit>()) {
        return Failure::fatal(a.0.clone());
    }
    // 長い行のためにバッファを広げられなかった (GNU の xalloc_die と同じ)
    if e.kind() == io::ErrorKind::OutOfMemory && e.raw_os_error().is_none() {
        return Failure::fatal("memory exhausted");
    }
    die("read failed", Some(name), e, utf8)
}

impl Settings<'_> {
    fn src_cmp(&self, a: &Source, b: &Source) -> Ordering {
        match a.rec.pfx.cmp(&b.rec.pfx) {
            Ordering::Equal => self.full_cmp(a.line(), &a.rec, b.line(), &b.rec),
            o => o,
        }
    }

    /// 先頭から最大 `max` 個の入力を開いて最初の行を読む (GNU の `open_input_files`)。
    ///
    /// 一時ファイルは記述子を複製せずにそのまま読む (閉じれば解放される)。記述子が足りずに
    /// ファイルを開けなければ、2 個以上開けていればそこで止め、残りは `inputs` に戻す。
    fn open_sources(
        &self,
        inputs: &mut VecDeque<MergeInput>,
        max: usize,
    ) -> Result<Vec<Source>, Failure> {
        let n = inputs.len().min(max);
        let bufsize = (usable_budget(self.budget) / n.max(1)).clamp(64 << 10, 4 << 20);
        let mut srcs: Vec<Source> = Vec::with_capacity(n);
        let mut opened = 0;
        while opened < n {
            let Some(input) = inputs.pop_front() else {
                break;
            };
            let (reader, name, origin): (Box<dyn Read + Send>, OsString, Option<MergeInput>) =
                match input {
                    MergeInput::File(name) => match input::open_raw(&name) {
                        Ok(inp) => {
                            let origin = (name != "-").then(|| MergeInput::File(name.clone()));
                            (Box::new(inp), name, origin)
                        }
                        Err(e) if input::too_many_files(&e) && opened >= 2 => {
                            inputs.push_front(MergeInput::File(name));
                            break;
                        }
                        Err(e) => return Err(die("open failed", Some(&name), &e, self.utf8)),
                    },
                    MergeInput::Temp(t) if t.is_closed() => match self.temps.reopen(&t) {
                        Ok(f) => match self.temps.reader(f, t.compressed())? {
                            Some(reader) => {
                                let name = t.name().to_owned();
                                (reader, name, Some(MergeInput::Temp(t)))
                            }
                            // 展開するプログラムを起動できない (記述子が足りない)
                            None if opened >= 2 => {
                                inputs.push_front(MergeInput::Temp(t));
                                break;
                            }
                            None => {
                                return Err(die(
                                    "open failed",
                                    Some(t.name()),
                                    &io::Error::from_raw_os_error(input::too_many_files_errno()),
                                    self.utf8,
                                ))
                            }
                        },
                        Err(e) if input::too_many_files(&e) && opened >= 2 => {
                            inputs.push_front(MergeInput::Temp(t));
                            break;
                        }
                        Err(e) => return Err(die("open failed", Some(t.name()), &e, self.utf8)),
                    },
                    MergeInput::Temp(t) => {
                        let name = t.name().to_owned();
                        (self.temps.open(t)?, name, None)
                    }
                };
            opened += 1;
            let mut src = Source {
                reader: LineReader::new(reader, self.eol, bufsize),
                name,
                cur: (0, 0),
                rec: Rec::default(),
                origin,
            };
            if src.advance(self)? {
                srcs.push(src);
            }
        }
        Ok(srcs)
    }

    /// 開いた入力をマージして `sink` に書く (GNU の `mergefps`)。
    fn merge_sources(&self, mut srcs: Vec<Source>, sink: &mut dyn Sink) -> Result<(), Failure> {
        // 入力の順序を保って並べる (等しい行は先の入力を先にする)
        let mut ord: Vec<usize> = (0..srcs.len()).collect();
        ord.sort_by(|&x, &y| self.src_cmp(&srcs[x], &srcs[y]).then(x.cmp(&y)));
        let unique = self.cmp.unique;
        let mut saved: Option<(Vec<u8>, Rec)> = None;
        while let Some(&s) = ord.first() {
            {
                let src = &srcs[s];
                let line = src.line();
                if unique {
                    let dup = match &saved {
                        Some((text, rec)) => {
                            rec.pfx == src.rec.pfx
                                && self.full_cmp(text, rec, line, &src.rec) == Ordering::Equal
                        }
                        None => false,
                    };
                    if !dup {
                        sink.line(line, self)?;
                        let (text, rec) = saved.get_or_insert_with(|| (Vec::new(), Rec::default()));
                        text.clear();
                        text.extend_from_slice(line);
                        *rec = src.rec;
                    }
                } else {
                    sink.line(line, self)?;
                }
            }
            if !srcs[s].advance(self)? {
                ord.remove(0);
                continue;
            }
            // 新しい行を残りの中の位置に入れる
            let (mut lo, mut hi) = (1, ord.len());
            while lo < hi {
                let probe = lo + (hi - lo) / 2;
                let o = self.src_cmp(&srcs[s], &srcs[ord[probe]]);
                if o == Ordering::Less || (o == Ordering::Equal && s < ord[probe]) {
                    hi = probe;
                } else {
                    lo = probe + 1;
                }
            }
            ord.copy_within(1..lo, 0);
            ord[lo - 1] = s;
        }
        Ok(())
    }

    /// 先頭から最大 `max` 個の入力をマージして一時ファイルに書く。記述子が足りずに
    /// 開けなかった入力は `inputs` に残る。
    fn merge_to_temp(
        &self,
        inputs: &mut VecDeque<MergeInput>,
        max: usize,
    ) -> Result<Temp, Failure> {
        let w = self.temps.create()?;
        let mut sink = TempSink { w };
        let srcs = self.open_sources(inputs, max)?;
        self.merge_sources(srcs, &mut sink)?;
        sink.w.finish(self.temps)
    }

    /// `inputs` をすべてマージして 1 つの一時ファイルにする。
    fn merge_all_to_temp(&self, mut inputs: VecDeque<MergeInput>) -> Result<Temp, Failure> {
        loop {
            let t = self.merge_to_temp(&mut inputs, usize::MAX)?;
            if inputs.is_empty() {
                return Ok(t);
            }
            inputs.push_front(MergeInput::Temp(t));
        }
    }

    /// GNU の `merge`。入力が `nmerge` 個を超えれば、一時ファイルにまとめながらマージする。
    ///
    /// マージし終えた一時ファイルはすぐに閉じる (記述子とディスクを解放する)。
    pub fn merge(&self, inputs: Vec<MergeInput>, output: &mut Output) -> Result<(), Failure> {
        let nmerge = self.nmerge.max(2);
        let mut inputs = VecDeque::from(inputs);
        while inputs.len() > nmerge {
            let mut out: VecDeque<MergeInput> = VecDeque::new();
            while inputs.len() >= nmerge {
                out.push_back(MergeInput::Temp(self.merge_to_temp(&mut inputs, nmerge)?));
            }
            let remainder = inputs.len();
            let cheap_slots = nmerge - out.len() % nmerge;
            if cheap_slots < remainder {
                let nshort = remainder - cheap_slots + 1;
                out.push_back(MergeInput::Temp(self.merge_to_temp(&mut inputs, nshort)?));
            }
            out.extend(inputs);
            inputs = out;
        }
        loop {
            let mut srcs = self.open_sources(&mut inputs, usize::MAX)?;
            if inputs.is_empty() {
                return self.merge_sources(srcs, output);
            }
            // 記述子が足りずにすべてを開けなかった。最後に開いた入力を閉じて記述子を空け、
            // 開けた分を一時ファイルにまとめてから続ける (GNU の `merge` と同じ)
            if srcs.len() > 2 && srcs.last().is_some_and(|s| s.origin.is_some()) {
                let mut last = srcs.pop().expect("入力がある");
                let origin = last.origin.take().expect("開き直せる入力");
                drop(last);
                inputs.push_front(origin);
            }
            let mut sink = TempSink {
                w: self.temps.create()?,
            };
            self.merge_sources(srcs, &mut sink)?;
            inputs.push_front(MergeInput::Temp(sink.w.finish(self.temps)?));
        }
    }

    /// `files` を並べ替えて `output` に書く (GNU の `sort`)。
    ///
    /// 入力がメモリに収まらなければ、塊ごとに並べ替えて一時ファイルに書く。開いたままの
    /// 一時ファイルが増えすぎないよう、同じ段の一時ファイルが `nmerge` 個たまったら
    /// 1 つにマージする (隣り合う塊をまとめるので、等しい行の順序は保たれる)。
    pub fn sort(&self, files: &[OsString], output: &mut Output) -> Result<(), Failure> {
        let mut reader = ChunkReader {
            files,
            next_file: 0,
            current: None,
            carry: Vec::new(),
            carry_from: None,
            eol: self.eol,
            utf8: self.utf8,
            nthreads: self.nthreads,
            budget: usable_budget(self.budget),
        };
        let nmerge = self.nmerge.max(2);
        // (段, 一時ファイル)。段は先頭から広義単調減少
        let mut temps: Vec<(u32, Temp)> = Vec::new();
        loop {
            let Chunk {
                data,
                mut recs,
                last,
            } = reader.next_chunk()?;
            if self.threads_oom && recs.len() > 1 {
                return Err(Failure::fatal("memory exhausted"));
            }
            self.prepare(&data, &mut recs);
            self.sort_recs(&data, &mut recs);
            if last && temps.is_empty() {
                return self.write_recs(&data, &recs, output);
            }
            if !recs.is_empty() {
                let w = self.temps.create()?;
                let mut sink = TempSink { w };
                self.write_recs(&data, &recs, &mut sink)?;
                temps.push((0, sink.w.finish(self.temps)?));
            }
            drop(recs);
            reader.recycle(data);
            if last {
                break;
            }
            // 名前で開き直す一時ファイル (記述子を持たない) は、GNU と同じく入力を
            // 読み終えてからまとめてマージする (読んでいる入力の分の記述子が要らない)
            while temps.len() >= nmerge && temps.last().is_some_and(|(_, t)| !t.is_closed()) {
                let level = temps[temps.len() - nmerge].0;
                if temps[temps.len() - 1].0 != level {
                    break;
                }
                let batch: VecDeque<MergeInput> = temps
                    .drain(temps.len() - nmerge..)
                    .map(|(_, t)| MergeInput::Temp(t))
                    .collect();
                temps.push((level + 1, self.merge_all_to_temp(batch)?));
            }
        }
        let inputs = temps
            .into_iter()
            .map(|(_, t)| MergeInput::Temp(t))
            .collect();
        self.merge(inputs, output)
    }

    /// 並べ替えた行を書く (`-u` なら同じキーの 2 行目以降を除く)。
    ///
    /// 行の内容は並べ替えた順に散らばっているので、複数のスレッドで書き出す内容を
    /// バッファに集めてから順に書く。
    fn write_recs(&self, data: &[u8], recs: &[Rec], sink: &mut dyn Sink) -> Result<(), Failure> {
        // -u: 直前の行と等しい行を除く (並んでいるので、同じキーの最初の行と比べるのと同じ)
        let keep =
            |i: usize| i == 0 || self.rec_cmp(data, &recs[i - 1], &recs[i]) != Ordering::Equal;
        if self.debug {
            for (i, r) in recs.iter().enumerate() {
                if !self.cmp.unique || keep(i) {
                    sink.line(self.line(data, r), self)?;
                }
            }
            return Ok(());
        }
        // lo..hi の行を buf に集める。メモリが足りずに広げられなければ、集められなかった
        // 最初の行の位置を返す (呼び出し元が 1 行ずつ書く)
        let gather = |lo: usize, hi: usize, buf: &mut Vec<u8>| -> usize {
            buf.clear();
            for (i, r) in (lo..hi).zip(&recs[lo..hi]) {
                if !self.cmp.unique || keep(i) {
                    let line = self.line(data, r);
                    if buf.try_reserve(line.len() + 1).is_err() {
                        return i;
                    }
                    buf.extend_from_slice(line);
                    buf.push(self.eol);
                }
            }
            hi
        };
        let threads = self.threads_for(recs.len());
        let mut bufs: Vec<(Vec<u8>, usize, usize)> = vec![(Vec::new(), 0, 0); threads];
        let avg_line = data.len() / recs.len().max(1);
        let mut lo = 0;
        while lo < recs.len() {
            let hi = (lo + threads * GATHER_LINES).min(recs.len());
            let per = (hi - lo).div_ceil(threads);
            // バッファは (平均の行の長さから見積もって) このスレッドで確保しておく。
            // 足りなければ広げ、広げられなければ残りを 1 行ずつ書く
            let want = per.saturating_mul(avg_line.saturating_add(1));
            for (buf, _, _) in bufs.iter_mut() {
                buf.clear();
                let _ = buf.try_reserve_exact(want);
            }
            if threads <= 1 {
                let (buf, stop, end) = &mut bufs[0];
                *stop = gather(lo, hi, buf);
                *end = hi;
            } else {
                parallel_scope(|s| {
                    for (t, (buf, stop, end)) in bufs.iter_mut().enumerate() {
                        let a = (lo + t * per).min(hi);
                        let b = (a + per).min(hi);
                        *end = b;
                        s.spawn(move || *stop = gather(a, b, buf));
                    }
                });
            }
            for (buf, stop, end) in &bufs {
                sink.block(buf, self)?;
                for (i, r) in (*stop..*end).zip(&recs[*stop..*end]) {
                    if !self.cmp.unique || keep(i) {
                        sink.line(self.line(data, r), self)?;
                    }
                }
            }
            lo = hi;
        }
        Ok(())
    }

    /// `-c` / `-C`: 並んでいるか調べる (GNU の `check`)。並んでいれば真。
    pub fn check(&self, name: &OsStr, diagnose: bool) -> Result<bool, Failure> {
        let inp = input::open(name, self.utf8)?;
        let mut reader = LineReader::new(Box::new(inp), self.eol, 1 << 20);
        let mut prev: Vec<u8> = Vec::new();
        let mut prev_rec = Rec::default();
        let mut have_prev = false;
        let mut lineno: u64 = 0;
        loop {
            let r = match reader.next_line() {
                Ok(Some(r)) => r,
                Ok(None) => return Ok(true),
                Err(e) => return Err(read_failure(&e, name, self.utf8)),
            };
            lineno += 1;
            let line = &reader.buf()[r.0..r.1];
            let mut rec = Rec::default();
            self.prepare_one(line, &mut rec);
            if have_prev {
                let o = match prev_rec.pfx.cmp(&rec.pfx) {
                    Ordering::Equal => self.full_cmp(&prev, &prev_rec, line, &rec),
                    o => o,
                };
                let disorder = if self.cmp.unique {
                    o != Ordering::Less
                } else {
                    o == Ordering::Greater
                };
                if disorder {
                    if diagnose {
                        let mut msg = Vec::new();
                        msg.extend_from_slice(b"sort: ");
                        msg.extend_from_slice(&fsh_common::osstr::to_bytes(name));
                        msg.extend_from_slice(format!(":{lineno}: disorder: ").as_bytes());
                        msg.extend_from_slice(line);
                        msg.push(self.eol);
                        fsh_common::closeout::write_stderr(&msg);
                    }
                    return Ok(false);
                }
            }
            prev.clear();
            prev.extend_from_slice(line);
            prev_rec = rec;
            have_prev = true;
        }
    }
}

/// `-m` の出力が入力のどれかと同じファイルなら、その入力を一時ファイルに写す
/// (GNU の `avoid_trashing_input`)。
pub fn avoid_trashing_input(
    set: &Settings<'_>,
    inputs: &mut [MergeInput],
    same_as_output: impl Fn(&OsStr) -> bool,
) -> Result<(), Failure> {
    for slot in inputs.iter_mut() {
        let same = match &*slot {
            MergeInput::File(name) => same_as_output(name),
            MergeInput::Temp(_) => false,
        };
        if !same {
            continue;
        }
        let input = std::mem::replace(slot, MergeInput::File(OsString::new()));
        let mut one = VecDeque::from([input]);
        *slot = MergeInput::Temp(set.merge_to_temp(&mut one, 1)?);
        // 入力が 1 つなら必ず開けて写し終える (残りは無い)
        debug_assert!(one.is_empty(), "写していない入力が残った");
    }
    Ok(())
}
