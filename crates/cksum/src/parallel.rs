//! 複数のファイルのダイジェストを、結果を渡す順序を変えずに、必要なら複数のスレッドで計算する。
//!
//! [`run`] は、続くファイルの大きさの合計が [`MIN_BYTES`] 以上とわかるまでは 1 つずつ処理し、わかったら
//! 複数のスレッド (主スレッドを含む) に分ける。
//!
//! # 1 つずつ処理した場合と同じ結果にする方法
//!
//! 引数のファイルを 3 つに分ける ([`classify`])。
//!
//! - **先に計算してよいもの** ([`Kind::File`]): 大きさが 0 でない通常ファイル。
//! - **区切り** ([`Kind::Barrier`]): 標準入力 (`-`)・FIFO・ソケット・デバイスと、`/proc` にあるもの。読み終わるまで
//!   待たされ、その間に書く側が後ろのファイルを書き換えることがある
//!   (`gen | tee out | sha256sum - out`)。区切りの前までで計算を分け、スレッドがすべて終わってから
//!   呼び出したスレッドだけで処理し、読み終わるまで後ろのファイルを開かない。`/proc/self/fd/N`・`/dev/fd/N` は
//!   自分のプロセスの記述子の番号なので、他のスレッドが開いたファイルを指してしまわないためにも、
//!   他にスレッドが無い状態で開く (シンボリックリンクを経由する場合も同じ)。
//! - **順番が来てから処理するもの** ([`Kind::InTurn`]): 無いファイル・ディレクトリ・大きさ 0 のファイル。待たされない
//!   ので、後ろのファイルは先に計算してよい。標準出力・標準エラーの出力先と同じファイル
//!   (`sha256sum * > SUMS` の `SUMS`) も、内容が前の結果を書き込んだ後のものになるよう、ここに含める。先に開いて
//!   失敗したものも、順番が来てから開き直す。
//!
//! 大きさ 0 の通常ファイルには、読むと待たされるもの (tracefs の `trace_pipe` など) もあるが、普通の空のファイルと
//! 見分けられない。順番が来て読んだときに中身があれば、待たされた可能性があるので、そこまでで打ち切り、後ろの
//! ファイルは計算し直す。先に開けなかったものが、順番が来たときに読めた場合も同じ。
//!
//! 前のファイルの計算に時間がかかることだけを当てにして後ろのファイルを書き換える使い方では、1 つずつ処理した
//! 場合と結果が変わりうる。出力の読み手が書き換える場合も同じ。
//!
//! # 資源の上限
//!
//! スレッドごとに持つのは読み込みのバッファ 1 つと開いたファイル 1 つ (写像で読むときに一時的にもう
//! 1 つ)。渡していない結果は [`WINDOW`] 個までで、そこまで進んだら順番の先頭を待つ。大きいファイルが
//! 1 つあっても、その間に後ろの [`WINDOW`] 個までは計算できる。スレッドを作れなければ作れた分だけで
//! 続け、ファイル記述子かメモリーが足りなくなったら、残りは 1 つずつ処理する。
//!
//! 小さい確保 (パスや 1 つの結果) に失敗するとプロセスが異常終了するので、使えるメモリーが少ないとき
//! (`ulimit -v`・`-d`) は、余裕を確かめながらスレッドを増やす ([`prepare_threads`])。

use std::borrow::Cow;
use std::cell::Cell;
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::ops::Range;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use fsh_common::fileid::{self, FileId};
use fsh_common::nproc;

use crate::algo::{Algo, Output};
use crate::{DigestError, Digester};

/// 残りの大きさの合計がこれ未満なら 1 つずつ処理する (スレッドの起動の費用に見合わないため)。
const MIN_BYTES: u64 = 8 * 1024 * 1024;

/// 環境変数の指定が無いときの、スレッドの数の上限。
const DEFAULT_MAX_THREADS: usize = 8;

/// 環境変数で指定できるスレッドの数の上限 (大きすぎる値でメモリーなどを使い切らないため)。
const HARD_MAX_THREADS: usize = 128;

/// 先頭の結果を渡せない間に、先に計算しておく数の上限。
const WINDOW: usize = 16 * 1024;

/// 一緒に取った残りのファイルを他のスレッドに任せるファイルの大きさ。
const LARGE: u64 = 1024 * 1024;

/// スレッドのスタックの大きさ。計算は再帰せず、大きい配列も置かない。
const THREAD_STACK: usize = 512 * 1024;

/// スレッドを増やすときに残しておくメモリーの量。[`WINDOW`] 個の結果 (最も長い 64 バイトで、管理領域を
/// 含めて 80 バイト) などに使う。
const HEADROOM: usize = 2 * 1024 * 1024;

/// スレッド 1 つにつき、さらに残しておく量。glibc がスレッドごとの `malloc` の領域の初めに使う 132 KiB と、
/// シグナル用のスタックなどの分。作ったばかりのスレッドは、まだ確保していないことがある。
const THREAD_HEADROOM: usize = 256 * 1024;

/// 1 つのファイルの計算の内容。
pub(crate) struct Target<'a> {
    pub name: Cow<'a, OsStr>,
    pub algo: Algo,
    pub digest_bits: u64,
}

/// 計算の結果 (ダイジェストとバイト数)。
pub(crate) type Digested = Result<(Output, u64), DigestError>;

/// `0..len` の `target(番号)` を計算し、番号の順に `emit(番号, 結果)` を呼ぶ。`target` が `None` の
/// 番号は、計算せずに `emit(番号, None)` を呼ぶ。
///
/// `emit` は別のスレッドから呼ぶことがあるが、同時には呼ばない。
pub(crate) fn run<'a, T, E>(len: usize, target: T, digester: &mut Digester, mut emit: E)
where
    T: Fn(usize) -> Option<Target<'a>> + Sync,
    E: FnMut(usize, Option<Digested>) + Send,
{
    // 1 つ処理して、読んだバイト数を返す
    let one = |i: usize, digester: &mut Digester, emit: &mut E| {
        let result = target(i).map(|t| digester.digest(&t));
        let bytes = match &result {
            Some(Ok((_, bytes))) => *bytes,
            _ => 0,
        };
        emit(i, result);
        bytes
    };
    let mut look = (len > 1 && target(0).is_none_or(|t| is_worth_splitting(t.algo)))
        .then(|| nproc::omp_threads(|name| std::env::var_os(name)))
        .filter(|&omp| max_threads(omp, || DEFAULT_MAX_THREADS) > 1)
        .map(|omp| (omp, Lookahead::default(), Classifier::new()));
    let mut i = 0;
    while i < len {
        // 最後の 1 つは分けられない
        if let Some((omp, ahead, classifier)) = look.as_mut().filter(|_| i + 1 < len) {
            let kind = |k: usize| target(k).map_or(Kind::InTurn, |t| classifier.classify(&t.name));
            let threads = Cell::new(1);
            // 使える CPU が 1 つなら、大きさを確かめるまでもなく分けない
            let can_split = || {
                threads.set(max_threads(*omp, available_cpus));
                threads.get() > 1
            };
            match ahead.next(i, len, kind, can_split) {
                Plan::Serial => {}
                Plan::GiveUp => look = None,
                Plan::Parallel { bytes, files } => {
                    let split = Split::new(threads.get(), bytes, files);
                    let stopped;
                    (i, stopped) =
                        parallel(i..len, split, classifier, &target, digester, &mut emit);
                    ahead.restart(i);
                    match stopped {
                        Stopped::Finished => continue,
                        // 区切りになっているものは、他にスレッドが無い状態で処理する
                        Stopped::Barrier => {}
                        Stopped::OutOfResources => look = None,
                    }
                }
            }
        }
        let bytes = one(i, digester, &mut emit);
        if let Some((_, ahead, _)) = &mut look {
            ahead.done(bytes);
        }
        i += 1;
    }
}

/// 複数のスレッドに分ける計算か。
///
/// CRC・`bsd`・`sysv` は計算が軽く、CPU 時間の増加に見合うほど速くならないので、環境変数の指定があっても
/// 分けない。これらは `--check` に使えず、1 回の実行で使う計算は 1 種類なので、最初の対象だけで決められる。
fn is_worth_splitting(algo: Algo) -> bool {
    !matches!(algo, Algo::Crc | Algo::Bsd | Algo::Sysv)
}

/// 使ってよいスレッドの数 (1 なら分けない)。スレッドの数はここだけで決める。
///
/// `OMP_NUM_THREADS` の指定があれば [`HARD_MAX_THREADS`] までその数、無ければ使える CPU の数 `cpus()` を
/// [`DEFAULT_MAX_THREADS`] までで使う。どちらも `OMP_THREAD_LIMIT` を超えない。
fn max_threads(omp: nproc::OmpThreads, cpus: impl FnOnce() -> usize) -> usize {
    let wanted = match omp.requested {
        Some(n) => n.min(HARD_MAX_THREADS as u64),
        None => cpus().min(DEFAULT_MAX_THREADS) as u64,
    };
    // HARD_MAX_THREADS 以下なので usize に収まる
    wanted.min(omp.limit) as usize
}

/// 使える CPU の数。`nproc` (gnulib の `num_processors`) と違い、CPU のアフィニティだけでなく cgroup の
/// 制限も守る。
fn available_cpus() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

/// 次のファイルの処理のしかた。
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    /// 1 つだけ処理して、また調べる。
    Serial,
    /// 分ける。`files` 個で合計 `bytes` バイトほどになる見込み。
    Parallel { bytes: u64, files: usize },
    /// 残りの合計が [`MIN_BYTES`] に届かないか、スレッドを増やせない。以後は調べなくてよい。
    GiveUp,
}

/// 区切りまでの大きさの合計が [`MIN_BYTES`] 以上かを調べる。
///
/// すべてのファイルの大きさを調べると、小さいファイルが多いときに計算の 1 割程度の時間がかかる。一部
/// だけを調べ、その平均から見込みがあるときだけ、合計が [`MIN_BYTES`] に届くまで調べて確かめる。
#[derive(Default)]
struct Lookahead {
    /// ここまでは調べずに 1 つずつ処理する。
    serial_until: usize,
    /// 次に調べる番号。
    next: usize,
    /// 最後に調べてから処理した量。
    bytes: u64,
}

impl Lookahead {
    /// 最初に調べる数。
    const FIRST: usize = 32;
    /// 2 回目以降に調べる数と、その間隔 (処理した数・量)。
    const SAMPLE: usize = 8;
    const EVERY: usize = 128;
    const EVERY_BYTES: u64 = 1024 * 1024;

    /// `i` 番目からのファイルの処理のしかた。`kind(k)` は `k` 番目の扱い、`can_split()` は使うスレッドの数が
    /// 2 以上か (見込みがあるときに 1 回だけ呼ぶ)。
    fn next(
        &mut self,
        i: usize,
        len: usize,
        kind: impl Fn(usize) -> Kind,
        can_split: impl FnOnce() -> bool,
    ) -> Plan {
        if i < self.serial_until || (i < self.next && self.bytes < Self::EVERY_BYTES) {
            return Plan::Serial;
        }
        let first = self.next == 0;
        self.next = i + Self::EVERY;
        self.bytes = 0;
        let sample = i.saturating_add(if first { Self::FIRST } else { Self::SAMPLE });
        let mut can_split = Some(can_split);
        let mut sum = 0u64;
        for k in i..len {
            if k >= sample {
                // `files` は 1 以上
                let files = (k - i) as u64;
                let expected = sum.saturating_mul((len - i) as u64) / files;
                if expected < MIN_BYTES {
                    // ここまでに調べた分は調べ直さない。大きい順に並んだ小さいファイルが多いと、見込みが
                    // 外れるたびに長く調べることになる
                    self.serial_until = k;
                    return Plan::Serial;
                }
                if can_split.take().is_some_and(|f| !f()) {
                    return Plan::GiveUp;
                }
                if sum >= MIN_BYTES {
                    return Plan::Parallel {
                        bytes: expected,
                        files: len - i,
                    };
                }
            }
            match kind(k) {
                Kind::File(size) => sum = sum.saturating_add(size),
                Kind::InTurn => {}
                Kind::Barrier => {
                    let files = k - i;
                    if files > 1 && sum >= MIN_BYTES {
                        if can_split.take().is_some_and(|f| !f()) {
                            return Plan::GiveUp;
                        }
                        return Plan::Parallel { bytes: sum, files };
                    }
                    self.serial_until = k + 1;
                    self.next = k + 1;
                    return Plan::Serial;
                }
            }
        }
        if sum < MIN_BYTES || can_split.take().is_some_and(|f| !f()) {
            return Plan::GiveUp;
        }
        Plan::Parallel {
            bytes: sum,
            files: len - i,
        }
    }

    /// `bytes` バイトのファイルを 1 つ処理した。
    fn done(&mut self, bytes: u64) {
        self.bytes = self.bytes.saturating_add(bytes);
    }

    /// `i` 番目から調べ直す。
    fn restart(&mut self, i: usize) {
        self.next = i;
        self.bytes = 0;
    }
}

/// 順番を待たずに計算してよいか (モジュールの説明を参照)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// 先に計算してよい通常ファイル (大きさは 0 でない)。
    File(u64),
    /// 順番が来てから処理する。後ろは先に計算してよい。
    InTurn,
    /// 処理が終わるまで、後ろを計算してはならない。
    Barrier,
}

/// ファイルを、開かずに [`Kind`] に分ける。
#[derive(Clone, Copy)]
struct Classifier {
    /// `/proc` のデバイス番号。
    #[cfg(unix)]
    proc_dev: Option<u64>,
}

#[cfg(unix)]
impl Classifier {
    /// たどるシンボリックリンクの数の上限 (Linux の上限と同じ)。
    const MAX_LINKS: usize = 40;

    fn new() -> Classifier {
        use std::os::unix::fs::MetadataExt;
        Classifier {
            proc_dev: std::fs::symlink_metadata("/proc/self")
                .ok()
                .map(|m| m.dev()),
        }
    }

    /// `/proc/self/fd/N` は、開くと別のファイルになるシンボリックリンクなので、リンクを自分でたどって
    /// 途中に `/proc` のものが無いかを確かめる。
    fn classify(self, name: &OsStr) -> Kind {
        use std::os::unix::fs::MetadataExt;
        use std::path::Path;
        if name == "-" {
            return Kind::Barrier;
        }
        let is_proc = |m: &std::fs::Metadata| self.proc_dev == Some(m.dev());
        let mut path = Cow::Borrowed(Path::new(name));
        for _ in 0..Self::MAX_LINKS {
            // 大きさが 0 でなくても待たされうるもの (sysfs) と、macOS などの `/dev/fd/N`
            if path.starts_with("/sys") || (!cfg!(target_os = "linux") && path.starts_with("/dev"))
            {
                return Kind::Barrier;
            }
            let parent = match path.parent() {
                Some(p) if !p.as_os_str().is_empty() => p,
                _ => Path::new("."),
            };
            let meta = match std::fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                // 閉じている記述子の番号は、他のスレッドがファイルを開くと有効になる
                Err(e)
                    if e.kind() == io::ErrorKind::NotFound
                        && std::fs::metadata(parent).is_ok_and(|m| is_proc(&m)) =>
                {
                    return Kind::Barrier;
                }
                Err(_) => return Kind::InTurn,
            };
            let kind = meta.file_type();
            if is_proc(&meta) {
                return Kind::Barrier;
            } else if kind.is_file() && meta.len() > 0 {
                return Kind::File(meta.len());
            } else if kind.is_file() || kind.is_dir() {
                return Kind::InTurn;
            } else if !kind.is_symlink() {
                return Kind::Barrier;
            }
            let Ok(link) = std::fs::read_link(&path) else {
                return Kind::InTurn;
            };
            path = Cow::Owned(parent.join(link));
        }
        Kind::InTurn
    }
}

#[cfg(not(unix))]
impl Classifier {
    fn new() -> Classifier {
        Classifier {}
    }

    fn classify(self, name: &OsStr) -> Kind {
        // 名前付きパイプ (`\\.\pipe\x`・`\\server\pipe\x`) は、メタデータを調べるだけで接続してしまう
        if name == "-" || matches!(name.as_encoded_bytes(), [b'\\' | b'/', b'\\' | b'/', ..]) {
            return Kind::Barrier;
        }
        match std::fs::metadata(name) {
            Ok(m) if m.is_file() && m.len() > 0 => Kind::File(m.len()),
            Ok(m) if m.is_file() || m.is_dir() => Kind::InTurn,
            Ok(_) => Kind::Barrier,
            Err(_) => Kind::InTurn,
        }
    }
}

/// 計算の分け方。
#[derive(Clone, Copy, Debug)]
struct Split {
    /// スレッドの数 (呼び出したスレッドを含む。2 以上)。
    threads: usize,
    /// 1 度に取る数の上限。
    batch: usize,
    /// 先に計算しておく数の上限。
    window: usize,
}

impl Split {
    /// スレッド 1 つ当たりのバイト数の目安。合計が少ないときに多くのスレッドを使うと、縮む時間の割に
    /// CPU 時間が増える。
    const PER_THREAD: u64 = 8 * 1024 * 1024;
    /// 1 度に取るバイト数の目安と、数の上限。小さいファイルを 1 つずつ取ると、ロックの競合が増える。
    const PER_BATCH: u64 = 256 * 1024;
    const MAX_BATCH: u64 = 32;

    /// `files` 個で合計 `bytes` バイトの計算を、`max_threads` 以下のスレッドに分ける。
    fn new(max_threads: usize, bytes: u64, files: usize) -> Split {
        let threads = (bytes / Self::PER_THREAD).clamp(2, max_threads.max(2) as u64) as usize;
        let mean = (bytes / files.max(1) as u64).max(1);
        // 終わり際に 1 つのスレッドだけが残らないよう、少しずつ分ける
        let even = (files / (threads * 8)) as u64;
        let batch = (Self::PER_BATCH / mean).min(even).clamp(1, Self::MAX_BATCH) as usize;
        Split {
            threads: threads.min(files),
            batch,
            window: WINDOW,
        }
    }
}

/// [`parallel`] が終わった理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stopped {
    /// 範囲の終わりか、順番が来てから読んだものに中身があった所まで処理した。
    Finished,
    /// 区切りの手前まで処理した。
    Barrier,
    /// 記述子かメモリーが足りない所の手前まで処理した。
    OutOfResources,
}

/// 先に計算した結果。
enum Slot {
    /// まだ計算していない。
    Pending,
    /// 順番が来てから処理する。
    InTurn,
    /// 順番が来てから処理する (標準出力・標準エラーの出力先)。
    Output,
    Done(Output, u64),
}

/// スレッドの間で共有する状態。
struct State {
    /// 次に計算を始める番号。
    claimed: usize,
    /// 取ったが計算せずに戻した範囲。
    returned: Vec<Range<usize>>,
    /// 次に結果を渡す番号。
    emitted: usize,
    /// 処理する範囲の終わりと、その理由。区切りなどが見つかると手前に縮める。
    end: usize,
    stopped: Stopped,
    /// `emitted..claimed` の結果 (番号を長さで割った余りの位置に置く)。
    ring: Vec<Slot>,
    /// 結果を渡しているスレッドがあるか。
    emitting: bool,
    /// `ring` が空くのを待っているスレッドの数。
    waiting: usize,
}

/// 計算と受け渡しをするスレッドの集まり。
struct Pool<'p, T, E> {
    split: Split,
    classifier: Classifier,
    target: &'p T,
    /// 標準出力・標準エラーの出力先。
    outputs: Vec<FileId>,
    state: Mutex<State>,
    /// `ring` が空いたか、範囲が縮んだ。
    room: Condvar,
    /// 結果の渡し先。使うのは `State::emitting` を真にしたスレッドだけなので、待たされることは無い。
    emit: Mutex<&'p mut E>,
}

/// `range` を複数のスレッドで計算する。`digester` は呼び出したスレッドで使う。
///
/// 結果を渡し終えた次の番号と、そこで終わった理由を返す。`range` の終わりより手前なら、残りは呼び出し側が
/// 処理する (先に計算した結果が残っていても捨てる)。戻った時点で、他のスレッドは終わっている。
fn parallel<'a, T, E>(
    range: Range<usize>,
    split: Split,
    classifier: &Classifier,
    target: &T,
    digester: &mut Digester,
    emit: &mut E,
) -> (usize, Stopped)
where
    T: Fn(usize) -> Option<Target<'a>> + Sync,
    E: FnMut(usize, Option<Digested>) + Send,
{
    let window = split.window.min(range.len());
    let mut ring = Vec::new();
    if ring.try_reserve_exact(window).is_err() {
        return (range.start, Stopped::OutOfResources);
    }
    ring.resize_with(window, || Slot::Pending);
    let mut outputs = Vec::new();
    outputs.extend(
        fsh_common::stdout_file()
            .ok()
            .and_then(|f| fileid::file_id(&f)),
    );
    outputs.extend(fileid::stderr_id());
    let pool = Pool {
        split,
        classifier: *classifier,
        target,
        outputs,
        state: Mutex::new(State {
            claimed: range.start,
            returned: Vec::new(),
            emitted: range.start,
            end: range.end,
            stopped: Stopped::Finished,
            ring,
            emitting: false,
            waiting: 0,
        }),
        room: Condvar::new(),
        emit: Mutex::new(emit),
    };
    share_malloc_arena_if_limited();
    let others = prepare_threads(split.threads - 1, digester);
    std::thread::scope(|scope| {
        for mut other in others {
            let pool = &pool;
            let spawned = std::thread::Builder::new()
                .stack_size(THREAD_STACK)
                .spawn_scoped(scope, move || pool.work(&mut other));
            if spawned.is_err() {
                break;
            }
        }
        pool.work(digester);
    });
    let state = pool
        .state
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner);
    (state.emitted, state.stopped)
}

/// 増やすスレッドが使うものを、`max` 個まで、メモリーに余裕がある分だけ作る。
///
/// 余裕の確認 ([`can_allocate`]) は、その間だけ残りのメモリーをほとんど占めることがある。他のスレッドが動いて
/// いると、その間の小さい確保に失敗して異常終了しうるので、スレッドを 1 つも作らないうちに、すべて済ませる。
/// 競合はまれで、普通のテストでは見つからない。
fn prepare_threads(max: usize, digester: &Digester) -> Vec<Digester> {
    let mut others = Vec::new();
    if others.try_reserve_exact(max).is_err() {
        return others;
    }
    for n in 1..=max {
        // バッファの確保に失敗するとプロセスが終了してしまうので、スレッドを作る前に確かめる
        let Some(other) = digester.try_clone() else {
            break;
        };
        // スタックは、まだ作っていない `n` 個のスレッドの分
        if !can_allocate(HEADROOM + n * (THREAD_STACK + THREAD_HEADROOM)) {
            break;
        }
        others.push(other);
    }
    others
}

/// `size` バイトを確保できるか。試すだけですぐに解放する (書き込まないので、実際のメモリーは使わない)。
///
/// `malloc` は使わない。glibc では、解放した分が呼び出したスレッドのヒープに残って、他のスレッドが使えなく
/// なることがある。
#[cfg(unix)]
fn can_allocate(size: usize) -> bool {
    // i686 では、32 ビットの版の関数を使わない (fsh_common::time64 を参照)
    #[cfg(not(target_os = "linux"))]
    use libc::mmap;
    #[cfg(target_os = "linux")]
    use libc::mmap64 as mmap;

    // SAFETY: 新しい無名の写像を作るだけで、既存のメモリーには影響しない。
    let p = unsafe {
        mmap(
            std::ptr::null_mut(),
            size,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    if p == libc::MAP_FAILED {
        return false;
    }
    // SAFETY: 直前に作った写像の全体で、参照は無い。
    unsafe { libc::munmap(p, size) };
    true
}

#[cfg(not(unix))]
fn can_allocate(size: usize) -> bool {
    let mut probe = Vec::<u8>::new();
    let ok = probe.try_reserve_exact(size).is_ok();
    // 使わない確保は、最適化で成功とみなされて消されうる
    std::hint::black_box(&probe);
    ok
}

/// アドレス空間に上限 (`ulimit -v`) があれば、すべてのスレッドが `malloc` の同じ領域 (arena) を使うようにする。
///
/// glibc は、スレッドごとの領域のためにアドレス空間を 64 MiB 以上予約する。予約できないと、そのスレッドの
/// 確保は 16 バイトでも 1 回ごとに 1 ページの `mmap` になり、溜めた結果だけで残りを使い切る。領域を共有すると
/// 小さいファイルが多いときに数 % 遅くなるので、上限が無ければ変えない。予約は書き込めない写像なので、
/// `RLIMIT_DATA` の量には数えられない。
fn share_malloc_arena_if_limited() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let mut limit = libc::rlimit {
            rlim_cur: libc::RLIM_INFINITY,
            rlim_max: libc::RLIM_INFINITY,
        };
        // SAFETY: `limit` は書き込める `rlimit`。
        let r = unsafe { libc::getrlimit(libc::RLIMIT_AS, &mut limit) };
        if r == 0 && limit.rlim_cur != libc::RLIM_INFINITY {
            // SAFETY: `mallopt` は設定を変えるだけで、確保済みのメモリーには影響しない。失敗しても
            // 続けられる。
            unsafe { libc::mallopt(libc::M_ARENA_MAX, 1) };
        }
    }
}

impl State {
    /// 処理する範囲を `end` の手前までに縮める。
    fn shrink(&mut self, end: usize, stopped: Stopped, room: &Condvar) {
        if end < self.end {
            self.end = end;
            self.stopped = stopped;
            room.notify_all();
        }
    }
}

/// panic で巻き戻るときに、他のスレッドが待ち続けないように範囲を閉じる (リリースビルドは panic で
/// プロセスが終了するので、デバッグビルドとテストのため)。
struct CloseOnPanic<'g>(&'g Mutex<State>, &'g Condvar);

impl Drop for CloseOnPanic<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let emitted = state.emitted;
            state.shrink(emitted, Stopped::Finished, self.1);
        }
    }
}

impl<'a, T, E> Pool<'_, T, E>
where
    T: Fn(usize) -> Option<Target<'a>> + Sync,
    E: FnMut(usize, Option<Digested>) + Send,
{
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 計算するものが無くなるまで、計算と結果の受け渡しを続ける。
    fn work(&self, digester: &mut Digester) {
        let _guard = CloseOnPanic(&self.state, &self.room);
        let mut computed = Vec::with_capacity(self.split.batch);
        let mut state = self.lock();
        loop {
            let mut claimed;
            (state, claimed) = self.claim(state);
            if claimed.is_empty() {
                return;
            }
            drop(state);
            let mut shrink = None;
            let mut i = claimed.start;
            while i < claimed.end {
                let slot = match (self.target)(i) {
                    None => Ok(Slot::InTurn),
                    Some(t) => {
                        let kind = self.classifier.classify(&t.name);
                        if matches!(kind, Kind::File(size) if size >= LARGE) && i + 1 < claimed.end
                        {
                            // 時間がかかるので、一緒に取った残りは他のスレッドに任せる
                            self.give_back(i + 1..claimed.end);
                            claimed.end = i + 1;
                        }
                        self.compute(&t, kind, digester)
                    }
                };
                match slot {
                    Ok(slot) => computed.push(slot),
                    Err(stopped) => {
                        shrink = Some((i, stopped));
                        break;
                    }
                }
                i += 1;
            }
            state = self.lock();
            if let Some((end, stopped)) = shrink {
                state.shrink(end, stopped, &self.room);
            }
            for (i, slot) in claimed.zip(computed.drain(..)) {
                let at = i % state.ring.len();
                state.ring[at] = slot;
            }
            state = self.emit_ready(state, digester);
        }
    }

    /// 取った範囲のうち、計算していない分を戻す。
    fn give_back(&self, rest: Range<usize>) {
        let mut state = self.lock();
        state.returned.push(rest);
        // 他のスレッドがすべて終わっていても、戻したスレッド自身が後で取る
        if state.waiting > 0 {
            self.room.notify_one();
        }
    }

    /// 次に計算する番号を取る。`ring` に空きが無ければ待つ。もう無ければ空の範囲を返す。
    fn claim<'s>(&self, mut state: MutexGuard<'s, State>) -> (MutexGuard<'s, State>, Range<usize>) {
        loop {
            if let Some(rest) = state.returned.pop() {
                let rest = rest.start..rest.end.min(state.end);
                if rest.is_empty() {
                    continue;
                }
                return (state, rest);
            }
            let start = state.claimed;
            if start >= state.end {
                return (state, start..start);
            }
            let end = state.end.min(state.emitted + state.ring.len());
            if start < end {
                state.claimed = end.min(start + self.split.batch);
                let claimed = start..state.claimed;
                return (state, claimed);
            }
            state.waiting += 1;
            state = self
                .room
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
            state.waiting -= 1;
        }
    }

    /// `t` を先に計算する。範囲をその手前までに縮めるべきなら、理由を `Err` で返す。
    fn compute(
        &self,
        t: &Target<'_>,
        kind: Kind,
        digester: &mut Digester,
    ) -> Result<Slot, Stopped> {
        match kind {
            Kind::File(_) => {}
            Kind::InTurn => return Ok(Slot::InTurn),
            Kind::Barrier => return Err(Stopped::Barrier),
        }
        let mut file = match open_ahead(&t.name) {
            Ok(file) => file,
            Err(e) if is_out_of_resources(&e) => return Err(Stopped::OutOfResources),
            Err(_) => return Ok(Slot::InTurn),
        };
        // 調べた後に別のものに置き換わっていないか、開いたもので確かめる
        let Ok(Some(meta)) = fsh_common::regular_file_metadata(&file) else {
            return Err(Stopped::Barrier);
        };
        #[cfg(unix)]
        let id = Some(FileId::from_metadata(&meta));
        #[cfg(not(unix))]
        let id = fileid::file_id(&file);
        if id.is_none_or(|id| self.outputs.contains(&id)) {
            return Ok(Slot::Output);
        }
        if meta.len() == 0 {
            return Ok(Slot::InTurn);
        }
        Ok(
            match digester.digest_open(&mut file, t.algo, t.digest_bits) {
                Ok((output, bytes)) => Slot::Done(output, bytes),
                Err(_) => Slot::InTurn,
            },
        )
    }

    /// 順番の先頭から、計算が済んでいる分の結果を渡す。他のスレッドが渡していれば任せる。
    fn emit_ready<'s>(
        &'s self,
        mut state: MutexGuard<'s, State>,
        digester: &mut Digester,
    ) -> MutexGuard<'s, State> {
        if state.emitting {
            return state;
        }
        state.emitting = true;
        while state.emitted < state.end {
            let i = state.emitted;
            let at = i % state.ring.len();
            let slot = std::mem::replace(&mut state.ring[at], Slot::Pending);
            if matches!(slot, Slot::Pending) {
                break;
            }
            // 書き込みや、順番が来てから処理するものの読み込みで待っても、他のスレッドは計算を続けられる
            drop(state);
            let in_turn = matches!(slot, Slot::InTurn);
            let result = match slot {
                Slot::Done(output, bytes) => Some(Ok((output, bytes))),
                _ => (self.target)(i).map(|t| digester.digest(&t)),
            };
            if matches!(&result, Some(Err(DigestError::Open(e))) if is_out_of_resources(e)) {
                // 他のスレッドが記述子を使っているせいかもしれないので、すべて終わってからやり直す。
                // スレッドが開いたファイルを数えて待つのでは足りない (glibc は、スレッドが初めてメモリーを
                // 確保するときに、CPU の数を調べるためのファイルを開くことがある)
                state = self.lock();
                state.shrink(i, Stopped::OutOfResources, &self.room);
                break;
            }
            // 読めないか空のはずのものに中身があれば、読むのに待たされた可能性がある
            let waited = in_turn && matches!(&result, Some(Ok((_, bytes))) if *bytes > 0);
            (self.emit.lock().unwrap_or_else(PoisonError::into_inner))(i, result);
            state = self.lock();
            state.emitted += 1;
            if waited {
                state.shrink(i + 1, Stopped::Finished, &self.room);
            }
            // 1 つ空くたびに起こさないよう、半分空くまで待たせる
            if state.waiting > 0 && state.claimed - state.emitted <= state.ring.len() / 2 {
                self.room.notify_all();
            }
        }
        state.emitting = false;
        state
    }
}

/// 先に計算するために開く。FIFO などに置き換わっていても待たない。
fn open_ahead(name: &OsStr) -> io::Result<File> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    options.open(name)
}

/// 他のスレッドがファイルを閉じれば、やり直して成功しうるエラーか。
fn is_out_of_resources(e: &io::Error) -> bool {
    #[cfg(unix)]
    let codes = [libc::EMFILE, libc::ENFILE, libc::ENOMEM];
    // ERROR_TOO_MANY_OPEN_FILES・ERROR_NOT_ENOUGH_MEMORY・ERROR_OUTOFMEMORY・ERROR_NO_SYSTEM_RESOURCES
    #[cfg(windows)]
    let codes = [4, 8, 14, 1450];
    e.raw_os_error().is_some_and(|code| codes.contains(&code))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fsh_common::nproc::{OmpThreads, ULONG_MAX};
    use std::ffi::OsString;
    use std::path::PathBuf;

    fn omp(requested: Option<u64>, limit: u64) -> OmpThreads {
        OmpThreads { requested, limit }
    }

    #[test]
    fn thread_count() {
        let max = |o, cpus| max_threads(o, || cpus);
        assert_eq!(max(omp(None, ULONG_MAX), 1), 1);
        assert_eq!(max(omp(None, ULONG_MAX), 4), 4);
        assert_eq!(max(omp(None, ULONG_MAX), 64), DEFAULT_MAX_THREADS);
        assert_eq!(max(omp(None, 3), 64), 3);
        assert_eq!(max(omp(Some(1), ULONG_MAX), 64), 1);
        assert_eq!(max(omp(Some(16), ULONG_MAX), 4), 16);
        assert_eq!(max(omp(Some(16), 2), 4), 2);
        assert_eq!(max(omp(Some(ULONG_MAX), ULONG_MAX), 4), HARD_MAX_THREADS);
    }

    /// `kinds` を順に処理したときに、分けることになる範囲と、種類を調べた回数。分けた後は、範囲の終わりから
    /// 調べ直す。
    fn plans(kinds: &[Kind]) -> (Vec<Range<usize>>, usize) {
        let mut look = Lookahead::default();
        let asked = Cell::new(0);
        let kind = |k: usize| {
            asked.set(asked.get() + 1);
            kinds[k]
        };
        let mut ranges = Vec::new();
        let mut i = 0;
        while i < kinds.len() {
            match look.next(i, kinds.len(), kind, || true) {
                Plan::Serial => {
                    if let Kind::File(size) = kinds[i] {
                        look.done(size);
                    }
                    i += 1;
                }
                Plan::Parallel { .. } => {
                    let end = kinds[i..].iter().position(|k| *k == Kind::Barrier);
                    let end = end.map_or(kinds.len(), |n| i + n);
                    ranges.push(i..end);
                    look.restart(end);
                    i = end;
                }
                Plan::GiveUp => break,
            }
        }
        (ranges, asked.get())
    }

    #[test]
    fn split() {
        let split = |max, bytes, files| {
            let s = Split::new(max, bytes, files);
            (s.threads, s.batch)
        };
        assert_eq!(split(8, 8 * MIB, 2), (2, 1));
        assert_eq!(split(8, 8 * MIB, 1600), (2, 32));
        assert_eq!(split(8, 32 * MIB, 640), (4, 5));
        assert_eq!(split(8, 1000 * MIB, 1000), (8, 1));
        assert_eq!(split(8, u64::MAX, 3), (3, 1));
        assert_eq!(split(128, u64::MAX, 1_000_000), (128, 1));
    }

    #[test]
    fn light_algorithms_are_not_split() {
        let split = crate::algo::ALGORITHM_ARGS
            .iter()
            .filter(|(_, algo)| !is_worth_splitting(*algo))
            .map(|(name, _)| *name);
        assert_eq!(split.collect::<Vec<_>>(), ["bsd", "sysv", "crc"]);
    }

    const MIB: u64 = 1024 * 1024;

    /// 大きさが `sizes` の通常ファイルについて、分け始める番号と、種類を調べた回数。
    fn parallel_at(sizes: &[u64]) -> (Option<usize>, usize) {
        let kinds: Vec<Kind> = sizes.iter().map(|&n| Kind::File(n)).collect();
        let (ranges, asked) = plans(&kinds);
        (ranges.first().map(|r| r.start), asked)
    }

    #[test]
    fn lookahead() {
        assert_eq!(parallel_at(&[4 * MIB, 4 * MIB]), (Some(0), 2));
        assert_eq!(parallel_at(&[4 * MIB, 4 * MIB - 1]).0, None);
        assert_eq!(parallel_at(&[u64::MAX, u64::MAX]).0, Some(0));
        assert_eq!(parallel_at(&[1000; 10_000]).0, Some(0));
        // 届かなければ、全体の一部しか調べない
        let (at, asked) = parallel_at(&[100; 10_000]);
        assert_eq!(at, None);
        assert!(asked < 10_000 / 15, "{asked}");
        // スレッドを増やせなければ、最初に調べた分だけで終わる
        let mut look = Lookahead::default();
        let plan = look.next(0, 10_000, |_| Kind::File(MIB), || false);
        assert_eq!(plan, Plan::GiveUp);
        // 小さいファイルの後ろに大きいファイルがあれば、近付いたときに気付く
        let mut sizes = vec![100; 1000];
        sizes.extend([4 * MIB; 10]);
        let (at, _) = parallel_at(&sizes);
        assert!(at.is_some_and(|i| i <= 1001), "{at:?}");
        // 見込みが外れても、同じファイルを何度も調べない
        let mut sizes = vec![MIB / 32; 32];
        sizes.extend([0; 5000]);
        let (at, asked) = parallel_at(&sizes);
        assert_eq!(at, None);
        assert!(asked < sizes.len(), "{asked}");
        let sizes: Vec<u64> = (0..20_000)
            .rev()
            .map(|i| i * i * i / 5_000_000_000)
            .collect();
        let (at, asked) = parallel_at(&sizes);
        assert_eq!(at, None);
        assert!(asked < 2 * sizes.len(), "{asked}");
    }

    /// 区切りの前後は別々に合計する。
    #[test]
    fn lookahead_stops_at_barriers() {
        const BIG: Kind = Kind::File(4 * MIB);
        const B: Kind = Kind::Barrier;
        assert_eq!(plans(&[BIG, B, BIG]).0, []);
        assert_eq!(plans(&[BIG, BIG, B, BIG, B, BIG, BIG]).0, [0..2, 5..7]);
        let kinds = [B, B, BIG, Kind::InTurn, BIG, B, BIG, BIG];
        assert_eq!(plans(&kinds).0, [2..5, 6..8]);
        // 1 つだけなら分けない
        assert_eq!(plans(&[Kind::File(100 * MIB), B]).0, []);
        // 区切りが多くても、調べる回数はファイルの数程度
        let kinds = [BIG, B].repeat(1000);
        assert_eq!(plans(&kinds), (vec![], kinds.len()));
    }

    /// テスト用のディレクトリ。drop で消す。
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Temp {
            let dir =
                std::env::temp_dir().join(format!("fsh-cksum-par-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir(&dir).unwrap();
            Temp(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// 結果を比べやすい形にしたもの。
    fn describe(i: usize, result: Option<Digested>) -> String {
        match result {
            None => format!("{i}: none"),
            Some(Ok((output, bytes))) => format!("{i}: {output:?} {bytes}"),
            Some(Err(DigestError::Open(e))) => format!("{i}: open {:?}", e.kind()),
            Some(Err(DigestError::Read(e))) => format!("{i}: read {:?}", e.kind()),
        }
    }

    /// スレッドの数と先に進む幅を変えても、番号の順に、1 つずつ処理したのと同じ結果を渡す。
    #[test]
    fn same_as_serial() {
        let temp = Temp::new("same");
        let mut names: Vec<Option<OsString>> = Vec::new();
        for i in 0..200usize {
            let path = temp.0.join(format!("f{i}"));
            match i % 20 {
                7 => std::fs::create_dir(&path).unwrap(),
                11 => {} // 存在しない
                13 => std::fs::write(&path, b"").unwrap(),
                17 => {
                    names.push(None);
                    continue;
                }
                // 他のスレッドがずっと先まで進む大きさ
                19 => std::fs::write(&path, vec![i as u8; 300_000]).unwrap(),
                _ => std::fs::write(&path, vec![i as u8; i * 37]).unwrap(),
            }
            names.push(Some(path.into()));
        }
        // 同じファイルの重複
        names.push(names[1].clone());
        names.push(names[1].clone());
        for algo in [Algo::Crc, Algo::Sha256] {
            let target = |i: usize| {
                names[i].as_deref().map(|name| Target {
                    name: Cow::Borrowed(name),
                    algo,
                    digest_bits: algo.bits(),
                })
            };
            let mut digester = Digester::new("cksum", false);
            let expected: Vec<String> = (0..names.len())
                .map(|i| describe(i, target(i).map(|t| digester.digest(&t))))
                .collect();
            for (threads, window, batch) in [
                (2, 1, 1),
                (3, 7, 3),
                (50, 7, 16),
                (3, WINDOW, 1),
                (50, WINDOW, 16),
            ] {
                let split = Split {
                    threads,
                    batch,
                    window,
                };
                let mut got = Vec::new();
                let end = parallel(
                    3..names.len(),
                    split,
                    &Classifier::new(),
                    &target,
                    &mut digester,
                    &mut |i, result| got.push(describe(i, result)),
                );
                assert_eq!(end, (names.len(), Stopped::Finished));
                assert!(got == expected[3..], "{split:?}");
            }
        }
    }

    /// 区切りの手前までの結果だけを渡して終わる。
    #[test]
    fn stops_before_barrier() {
        let temp = Temp::new("barrier");
        let plain = temp.0.join("plain");
        std::fs::write(&plain, b"x").unwrap();
        let mut digester = Digester::new("cksum", false);
        for barrier in [0, 1, 40, 99] {
            for batch in [1, 8] {
                let split = Split {
                    threads: 4,
                    batch,
                    window: 16,
                };
                let target = |i: usize| {
                    Some(Target {
                        name: Cow::Borrowed(if i == barrier {
                            OsStr::new("-")
                        } else {
                            plain.as_os_str()
                        }),
                        algo: Algo::Crc,
                        digest_bits: 0,
                    })
                };
                let mut got = Vec::new();
                let end = parallel(
                    0..100,
                    split,
                    &Classifier::new(),
                    &target,
                    &mut digester,
                    &mut |i, _| got.push(i),
                );
                assert_eq!(end, (barrier, Stopped::Barrier));
                assert_eq!(got, (0..barrier).collect::<Vec<_>>());
            }
        }
    }

    /// 計算か受け渡しの途中で panic しても、他のスレッドが待ち続けない。
    #[test]
    fn panic_does_not_hang() {
        let temp = Temp::new("panic");
        let plain = temp.0.join("plain");
        std::fs::write(&plain, b"x").unwrap();
        for in_emit in [false, true] {
            let result = std::panic::catch_unwind(|| {
                let target = |i: usize| {
                    assert!(in_emit || i != 20, "テスト用の panic");
                    Some(Target {
                        name: Cow::Borrowed(plain.as_os_str()),
                        algo: Algo::Crc,
                        digest_bits: 0,
                    })
                };
                let split = Split {
                    threads: 4,
                    batch: 1,
                    window: 2,
                };
                parallel(
                    0..1000,
                    split,
                    &Classifier::new(),
                    &target,
                    &mut Digester::new("cksum", false),
                    &mut |i, _| assert!(!in_emit || i != 20, "テスト用の panic"),
                )
            });
            assert!(result.is_err());
        }
    }

    #[test]
    fn classify() {
        let temp = Temp::new("classify");
        let classifier = Classifier::new();
        let kind = |path: PathBuf| classifier.classify(path.as_os_str());
        std::fs::write(temp.0.join("plain"), b"x").unwrap();
        std::fs::write(temp.0.join("empty"), b"").unwrap();
        assert_eq!(kind(temp.0.join("plain")), Kind::File(1));
        assert_eq!(kind(temp.0.join("empty")), Kind::InTurn);
        assert_eq!(kind(temp.0.clone()), Kind::InTurn);
        assert_eq!(kind(temp.0.join("missing")), Kind::InTurn);
        assert_eq!(kind(temp.0.join("plain/x")), Kind::InTurn);
        assert_eq!(kind("-".into()), Kind::Barrier);
        #[cfg(windows)]
        assert_eq!(kind(r"\\.\pipe\none".into()), Kind::Barrier);
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link = |to: &str, name: &str| {
                let path = temp.0.join(name);
                symlink(to, &path).unwrap();
                kind(path)
            };
            assert_eq!(kind("/dev/null".into()), Kind::Barrier);
            assert_eq!(link("plain", "l1"), Kind::File(1));
            assert_eq!(link("l1", "l2"), Kind::File(1));
            assert_eq!(link("missing", "l3"), Kind::InTurn);
            assert_eq!(link("l4", "l4"), Kind::InTurn);
            assert_eq!(link("/dev/null", "l5"), Kind::Barrier);
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            let file = File::open(temp.0.join("plain")).unwrap();
            let dirs = ["/dev/fd", "/proc/self/fd", "/proc/thread-self/fd"];
            for (n, dir) in dirs.iter().enumerate() {
                let open = format!("{dir}/{}", file.as_raw_fd());
                assert_eq!(kind((&open).into()), Kind::Barrier, "{open}");
                let closed = format!("{dir}/99999");
                assert_eq!(kind((&closed).into()), Kind::Barrier, "{closed}");
                for (m, to) in [open, closed].iter().enumerate() {
                    let path = temp.0.join(format!("p{n}{m}"));
                    std::os::unix::fs::symlink(to, &path).unwrap();
                    assert_eq!(kind(path), Kind::Barrier, "{to}");
                }
            }
            assert_eq!(kind("/proc/self/status".into()), Kind::Barrier);
            // `/proc` を経由するだけで、開くのは普通のファイル
            let cwd = std::env::current_dir().unwrap().join("Cargo.toml");
            assert!(matches!(kind(cwd), Kind::File(_)));
            let cwd = kind("/proc/self/cwd/Cargo.toml".into());
            assert!(matches!(cwd, Kind::File(_)));
        }
    }
}
