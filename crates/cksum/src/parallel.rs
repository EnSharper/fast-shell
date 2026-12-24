//! 複数のファイルのダイジェストを、結果を渡す順序を変えずに、必要なら複数のスレッドで計算する。
//!
//! [`run`] は、残りのファイルの大きさの合計が [`MIN_BYTES`] 以上とわかるまでは 1 つずつ処理し、
//! わかったら [`max_threads`] 個までのスレッド (主スレッドを含む) に分ける。
//!
//! # 1 つずつ処理した場合と同じ結果にする方法
//!
//! 先に計算するのは、大きさが 0 でない通常ファイルだけにする。次のものは、結果を渡す順番が来てから
//! 初めて開いて処理する。順番の前の結果はすべて出力してあるので、エラーの文面・順序も、書き込みとの
//! 前後関係も、1 つずつ処理した場合と同じになる。
//!
//! - `-` (標準入力): 複数回の指定で読み込みの位置を共有する。
//! - FIFO・デバイスなど: 待たされたり、開くだけで相手に影響したりする。
//! - 大きさが 0 のファイル: `/proc/kmsg` のように、通常ファイルに見えて読むと待たされるものがある。
//! - 標準出力・標準エラーの出力先と同じファイル (`sha256sum * > SUMS` の `SUMS`): 内容が、前の結果を
//!   書き込んだ後のものでなければならない。
//! - 開けない・読めないファイル: 先に試して失敗したら、順番が来たときにやり直す。
//!
//! # 資源の上限
//!
//! スレッドごとに持つのは読み込みのバッファ 1 つと開いたファイル 1 つ (写像で読むときに一時的にもう
//! 1 つ)。渡していない結果は [`WINDOW`] 個までで、そこまで進んだら順番の先頭を待つ。大きいファイルが
//! 1 つあっても、その間に後ろの [`WINDOW`] 個までは計算できる。スレッドを作れなければ作れた分だけで
//! 続け、ファイル記述子かメモリーが足りなくなったら、残りは 1 つずつ処理する。

use std::borrow::Cow;
use std::cell::Cell;
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io;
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

/// スレッドのスタックの大きさ。計算は再帰せず、大きい配列も置かない。
const THREAD_STACK: usize = 512 * 1024;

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
    let mut i = 0;
    // `--debug` は最初にファイルを開いたときに表示する行があるので、分けない
    if len > 1 && !digester.debug() {
        let omp = nproc::omp_threads(|name| std::env::var_os(name));
        if max_threads(omp, || DEFAULT_MAX_THREADS) > 1 {
            let mut look = Lookahead::default();
            let size = |k: usize| target(k).map_or(0, |t| known_size(&t.name));
            let threads = Cell::new(1);
            // 使える CPU が 1 つなら、大きさを確かめるまでもなく分けない
            let can_split = || {
                threads.set(max_threads(omp, available_cpus));
                threads.get() > 1
            };
            // 最後の 1 つは分けられない
            while i + 1 < len {
                match look.next(i, len, size, can_split) {
                    Plan::Serial => look.done(one(i, digester, &mut emit)),
                    Plan::GiveUp => break,
                    Plan::Parallel => {
                        let threads = threads.get().min(len - i);
                        i = parallel(i..len, threads, WINDOW, &target, digester, &mut emit);
                        break;
                    }
                }
                i += 1;
            }
        }
    }
    for i in i..len {
        one(i, digester, &mut emit);
    }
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
    /// 残りを分ける。
    Parallel,
    /// 残りの合計が [`MIN_BYTES`] に届かないか、スレッドを増やせない。以後は調べなくてよい。
    GiveUp,
}

/// 残りの大きさの合計が [`MIN_BYTES`] 以上かを調べる。
///
/// すべてのファイルの大きさを調べると、小さいファイルが多いときに計算の 1 割程度の時間がかかる。一部
/// だけを調べ、その平均から見込みがあるときだけ、合計が [`MIN_BYTES`] に届くまで調べて確かめる。
#[derive(Default)]
struct Lookahead {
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

    /// `i` 番目からのファイルの処理のしかた。`size(k)` は `k` 番目の大きさ (不明なら 0)、`can_split()` は
    /// 使うスレッドの数が 2 以上か (見込みがあるときに 1 回だけ呼ぶ)。
    fn next(
        &mut self,
        i: usize,
        len: usize,
        size: impl Fn(usize) -> u64,
        can_split: impl FnOnce() -> bool,
    ) -> Plan {
        if i < self.next && self.bytes < Self::EVERY_BYTES {
            return Plan::Serial;
        }
        let first = self.next == 0;
        self.next = i + Self::EVERY;
        self.bytes = 0;
        let rest = len - i;
        let sample = rest.min(if first { Self::FIRST } else { Self::SAMPLE });
        let add = |sum: u64, k: usize| sum.saturating_add(size(k));
        let mut sum = (i..i + sample).fold(0, add);
        if sum.saturating_mul(rest as u64) / (sample as u64) < MIN_BYTES {
            return if sample == rest {
                Plan::GiveUp
            } else {
                Plan::Serial
            };
        }
        if !can_split() {
            return Plan::GiveUp;
        }
        for k in i + sample..len {
            if sum >= MIN_BYTES {
                break;
            }
            sum = add(sum, k);
        }
        if sum >= MIN_BYTES {
            Plan::Parallel
        } else {
            Plan::GiveUp
        }
    }

    /// `bytes` バイトのファイルを 1 つ処理した。
    fn done(&mut self, bytes: u64) {
        self.bytes = self.bytes.saturating_add(bytes);
    }
}

/// 先に計算してよいファイルの大きさ。それ以外は 0。
fn known_size(name: &OsStr) -> u64 {
    ahead_metadata(name).map_or(0, |m| m.len())
}

/// `name` が、順番を待たずに開いてよい、大きさが 0 でない通常ファイルなら、そのメタデータ。
fn ahead_metadata(name: &OsStr) -> Option<Metadata> {
    if name == "-" || is_special_name(name) {
        return None;
    }
    std::fs::metadata(name)
        .ok()
        .filter(|m| m.is_file() && m.len() > 0)
}

/// 調べるだけで相手に影響したり、通常ファイルに見えて位置を共有したりする名前か。
fn is_special_name(name: &OsStr) -> bool {
    let bytes = name.as_encoded_bytes();
    if cfg!(windows) {
        // 名前付きパイプ (`\\.\pipe\x`・`\\server\pipe\x`) は、メタデータを調べるだけで接続してしまう
        matches!(bytes, [b'\\' | b'/', b'\\' | b'/', ..])
    } else if cfg!(target_os = "linux") {
        // Linux の `/dev/fd/N` は、通常ファイルなら新しく開き直すので、他と同じに扱える
        false
    } else {
        // macOS などの `/dev/fd/N` は記述子の複製になり、同じ番号の指定で位置を共有する
        bytes.starts_with(b"/dev/")
    }
}

/// 先に計算した結果。
enum Slot {
    /// まだ計算していない。
    Pending,
    /// 順番が来てから処理する。
    InTurn,
    Done(Output, u64),
}

/// スレッドの間で共有する状態。
struct State {
    /// 次に計算を始める番号。
    claimed: usize,
    /// 次に結果を渡す番号。
    emitted: usize,
    /// `emitted..claimed` の結果 (番号を長さで割った余りの位置に置く)。
    ring: Vec<Slot>,
    /// 結果を渡しているスレッドがあるか。
    emitting: bool,
    /// `ring` が空くのを待っているスレッドの数。
    waiting: usize,
    /// 記述子などが足りないので、新しい計算を始めない。
    stop: bool,
    /// 順番が来たものを開けなかったので、結果を渡すのもやめて、残りを呼び出し側に任せる。
    halted: bool,
}

/// 計算と受け渡しをするスレッドの集まり。
struct Pool<'p, T, E> {
    len: usize,
    target: &'p T,
    /// 標準出力・標準エラーの出力先。
    outputs: Vec<FileId>,
    state: Mutex<State>,
    /// `ring` が空いた。
    room: Condvar,
    /// 結果の渡し先。使うのは `State::emitting` を真にしたスレッドだけなので、待たされることは無い。
    emit: Mutex<&'p mut E>,
}

/// `range` を `threads` 個 (2 以上) のスレッドで計算する。`digester` は呼び出したスレッドで使う。
///
/// 結果を渡し終えた次の番号を返す。`range` の終わりより手前なら、残りは呼び出し側が処理する
/// (先に計算した結果が残っていても捨てる。記述子などが足りなかった場合だけなので、やり直しの費用は問題にしない)。
fn parallel<'a, T, E>(
    range: std::ops::Range<usize>,
    threads: usize,
    window: usize,
    target: &T,
    digester: &mut Digester,
    emit: &mut E,
) -> usize
where
    T: Fn(usize) -> Option<Target<'a>> + Sync,
    E: FnMut(usize, Option<Digested>) + Send,
{
    let window = window.min(range.len());
    let mut outputs = Vec::new();
    outputs.extend(
        fsh_common::stdout_file()
            .ok()
            .and_then(|f| fileid::file_id(&f)),
    );
    outputs.extend(fileid::stderr_id());
    let pool = Pool {
        len: range.end,
        target,
        outputs,
        state: Mutex::new(State {
            claimed: range.start,
            emitted: range.start,
            ring: (0..window).map(|_| Slot::Pending).collect(),
            emitting: false,
            waiting: 0,
            stop: false,
            halted: false,
        }),
        room: Condvar::new(),
        emit: Mutex::new(emit),
    };
    std::thread::scope(|scope| {
        for _ in 1..threads {
            // バッファの確保に失敗するとプロセスが終了してしまうので、スレッドを作る前に確かめる
            let Some(mut other) = digester.try_clone() else {
                break;
            };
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
    let state = pool.state.into_inner();
    state.unwrap_or_else(PoisonError::into_inner).emitted
}

impl<'a, T, E> Pool<'_, T, E>
where
    T: Fn(usize) -> Option<Target<'a>> + Sync,
    E: FnMut(usize, Option<Digested>) + Send,
{
    /// 状態を参照する。他のスレッドが panic していたら panic する (リリースビルドは panic で終了する)。
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("別のスレッドが panic した")
    }

    /// 計算するものが無くなるまで、計算と結果の受け渡しを続ける。
    fn work(&self, digester: &mut Digester) {
        let mut state = self.lock();
        loop {
            let claimed;
            (state, claimed) = self.claim(state);
            let Some(i) = claimed else { return };
            drop(state);
            let computed = match (self.target)(i) {
                Some(t) => self.compute(&t, digester),
                None => Ok(Slot::InTurn),
            };
            state = self.lock();
            let slot = computed.unwrap_or_else(|OutOfResources| {
                self.stop(&mut state);
                Slot::InTurn
            });
            let at = i % state.ring.len();
            state.ring[at] = slot;
            state = self.emit_ready(state, digester);
        }
    }

    /// 次に計算する番号を取る。`ring` に空きが無ければ待つ。もう無ければ `None`。
    fn claim<'s>(
        &self,
        mut state: MutexGuard<'s, State>,
    ) -> (MutexGuard<'s, State>, Option<usize>) {
        while !state.stop && state.claimed < self.len {
            if state.claimed - state.emitted < state.ring.len() {
                state.claimed += 1;
                let i = state.claimed - 1;
                return (state, Some(i));
            }
            state.waiting += 1;
            state = self.room.wait(state).expect("別のスレッドが panic した");
            state.waiting -= 1;
        }
        (state, None)
    }

    /// 新しい計算を始めないようにする。
    fn stop(&self, state: &mut State) {
        state.stop = true;
        self.room.notify_all();
    }

    /// `t` を先に計算する。順番を待つべきものなら [`Slot::InTurn`]。
    fn compute(&self, t: &Target<'_>, digester: &mut Digester) -> Result<Slot, OutOfResources> {
        if ahead_metadata(&t.name).is_none() {
            return Ok(Slot::InTurn);
        }
        let mut file = match open_ahead(&t.name) {
            Ok(file) => file,
            Err(e) if is_out_of_resources(&e) => return Err(OutOfResources),
            Err(_) => return Ok(Slot::InTurn),
        };
        // 調べた後に別のものに置き換わっていないか、開いたもので確かめる
        let Ok(Some(meta)) = fsh_common::regular_file_metadata(&file) else {
            return Ok(Slot::InTurn);
        };
        #[cfg(unix)]
        let id = Some(FileId::from_metadata(&meta));
        #[cfg(not(unix))]
        let id = fileid::file_id(&file);
        if meta.len() == 0 || id.is_none_or(|id| self.outputs.contains(&id)) {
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
        if state.emitting || state.halted {
            return state;
        }
        state.emitting = true;
        loop {
            let i = state.emitted;
            let at = i % state.ring.len();
            let slot = std::mem::replace(&mut state.ring[at], Slot::Pending);
            if matches!(slot, Slot::Pending) {
                state.emitting = false;
                return state;
            }
            // 書き込みや、順番が来てから処理するものの読み込みで待っても、他のスレッドは計算を続けられる
            drop(state);
            let result = match slot {
                Slot::Done(output, bytes) => Some(Ok((output, bytes))),
                _ => (self.target)(i).map(|t| digester.digest(&t)),
            };
            if matches!(&result, Some(Err(DigestError::Open(e))) if is_out_of_resources(e)) {
                // 他のスレッドが記述子を使っているせいかもしれないので、すべて終わってからやり直す。
                // スレッドが開いたファイルを数えて待つのでは足りない (glibc は、スレッドが初めてメモリーを
                // 確保するときに、CPU の数を調べるためのファイルを開くことがある)
                state = self.lock();
                self.stop(&mut state);
                state.halted = true;
                return state;
            }
            (self.emit.lock().expect("別のスレッドが panic した"))(i, result);
            state = self.lock();
            state.emitted += 1;
            // 1 つ空くたびに起こさないよう、半分空くまで待たせる
            if state.waiting > 0 && state.claimed - state.emitted <= state.ring.len() / 2 {
                self.room.notify_all();
            }
        }
    }
}

/// ファイル記述子かメモリーが足りない。
struct OutOfResources;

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

    /// 大きさ `sizes` のファイルを順に処理したときに、分けることになる番号 (分けなければ `None`) と、
    /// 大きさを調べた回数。
    fn parallel_at(sizes: &[u64]) -> (Option<usize>, usize) {
        let mut look = Lookahead::default();
        let asked = Cell::new(0);
        let size = |k: usize| {
            asked.set(asked.get() + 1);
            sizes[k]
        };
        for i in 0..sizes.len() {
            match look.next(i, sizes.len(), size, || true) {
                Plan::Serial => look.done(sizes[i]),
                Plan::Parallel => return (Some(i), asked.get()),
                Plan::GiveUp => break,
            }
        }
        (None, asked.get())
    }

    #[test]
    fn lookahead() {
        const MIB: u64 = 1024 * 1024;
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
        assert_eq!(look.next(0, 10_000, |_| MIB, || false), Plan::GiveUp);
        // 小さいファイルの後ろに大きいファイルがあれば、近付いたときに気付く
        let mut sizes = vec![100; 1000];
        sizes.extend([4 * MIB; 10]);
        let (at, _) = parallel_at(&sizes);
        assert!(at.is_some_and(|i| i <= 1001), "{at:?}");
        // 見込みが外れたら、二度と全体を調べない
        let mut sizes = vec![MIB / 32; 32];
        sizes.extend([0; 5000]);
        let (at, asked) = parallel_at(&sizes);
        assert_eq!((at, asked), (None, sizes.len()));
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
            for threads in [2, 3, 50] {
                for window in [1, 7, WINDOW] {
                    let mut got = Vec::new();
                    let mut emit = |i, result| got.push(describe(i, result));
                    let end = parallel(
                        3..names.len(),
                        threads,
                        window,
                        &target,
                        &mut digester,
                        &mut emit,
                    );
                    assert_eq!(end, names.len());
                    assert!(got == expected[3..], "threads={threads} window={window}");
                }
            }
        }
    }

    /// 先に計算するのは、待つことの無いものだけ。
    #[test]
    fn computes_only_plain_files_ahead() {
        let temp = Temp::new("ahead");
        let plain = temp.0.join("plain");
        std::fs::write(&plain, b"x").unwrap();
        let empty = temp.0.join("empty");
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(known_size(plain.as_os_str()), 1);
        assert_eq!(known_size(empty.as_os_str()), 0);
        assert_eq!(known_size(temp.0.as_os_str()), 0);
        assert_eq!(known_size(temp.0.join("missing").as_os_str()), 0);
        assert_eq!(known_size(OsStr::new("-")), 0);
        #[cfg(unix)]
        assert_eq!(known_size(OsStr::new("/dev/null")), 0);
        #[cfg(windows)]
        assert_eq!(known_size(OsStr::new(r"\\.\pipe\none")), 0);
    }
}
