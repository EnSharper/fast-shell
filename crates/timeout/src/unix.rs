//! Unix: GNU と同じく `fork`・`execvp` でコマンドを起動し、タイマーの SIGALRM や受けたシグナルを
//! シグナルハンドラーでコマンド (とプロセスグループ) に送る。
//!
//! 処理の順序・システムコールは GNU coreutils 9.4 の timeout.c に合わせている
//! (`setpgid (0, 0)` → ハンドラーの設定 → `fork` → タイマー → `waitpid`・`sigsuspend` の繰り返し)。
//! timeout は単一スレッドで動く (`#![no_main]` で std のスレッドも作らない) ので、`fork` の後の
//! 子でもメモリの確保をしてよい。

use std::ffi::{c_char, c_int, CString};
use std::os::unix::ffi::OsStrExt;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::OnceLock;

use fsh_common::io_error_message;
use fsh_common::signal::{sig2str_or_number, SIGNUM_BOUND};

use crate::args::Options;
use crate::{EXIT_CANCELED, EXIT_TIMEDOUT, PROG};

// シグナルハンドラーと共有する状態 (GNU の静的変数)。
static TIMED_OUT: AtomicBool = AtomicBool::new(false);
static TERM_SIGNAL: AtomicI32 = AtomicI32::new(libc::SIGTERM);
static MONITORED_PID: AtomicI32 = AtomicI32::new(0);
/// `-k` の秒数 (`f64` のビット列)。0.0 なら送らない。
static KILL_AFTER: AtomicU64 = AtomicU64::new(0);
static FOREGROUND: AtomicBool = AtomicBool::new(false);
/// `-v` のとき、シグナル番号 (0〜[`SIGNUM_BOUND`]) ごとの表示 (`timeout: sending signal ...`)。
/// ハンドラーの中でメモリを確保しないよう、ハンドラーを設定する前に作っておく。
static VERBOSE_MESSAGES: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
/// 標準エラーへの書き込みに失敗したか。GNU は終了時の `close_stdout` で標準エラーのエラーを
/// 見つけると終了コード 125 で終わる (`timeout -v 1 sleep 2 2>&-` は 124 でなく 125)。
static STDERR_FAILED: AtomicBool = AtomicBool::new(false);

/// `buf` を標準エラーに書く (`write` だけを使うので async-signal-safe)。失敗したら記録する。
///
/// `std::io::stderr()` は閉じた標準エラー (`EBADF`) への書き込みを成功扱いにするので使わない。
fn write_stderr(mut buf: &[u8]) {
    while !buf.is_empty() {
        // SAFETY: 有効なバッファを fd 2 に書くだけ。
        let n = unsafe { libc::write(2, buf.as_ptr().cast(), buf.len()) };
        if n < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            STDERR_FAILED.store(true, Ordering::SeqCst);
            return;
        }
        if n == 0 {
            STDERR_FAILED.store(true, Ordering::SeqCst);
            return;
        }
        buf = &buf[n as usize..];
    }
}

/// `timeout: MSG` と改行を標準エラーに書く (GNU の `error (0, ...)`)。
fn report_error(msg: impl AsRef<[u8]>) {
    let mut line = format!("{PROG}: ").into_bytes();
    line.extend_from_slice(msg.as_ref());
    line.push(b'\n');
    write_stderr(&line);
}

/// コマンドを起動し、終了を待って終了コードを返す。
pub fn run(opts: &Options, utf8: bool) -> i32 {
    // execvp に渡す引数 (OS から受け取った引数は NUL を含まない)
    let args: Vec<CString> = opts
        .command
        .iter()
        .map(|a| CString::new(a.as_bytes()).unwrap_or_default())
        .collect();
    let mut argv: Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
    argv.push(std::ptr::null());

    TERM_SIGNAL.store(opts.signal, Ordering::SeqCst);
    KILL_AFTER.store(opts.kill_after.to_bits(), Ordering::SeqCst);
    FOREGROUND.store(opts.foreground, Ordering::SeqCst);
    if opts.verbose {
        let messages = (0..=SIGNUM_BOUND)
            .map(|sig| crate::verbose_message(&sig2str_or_number(sig), &opts.command[0], utf8))
            .collect();
        let _ = VERBOSE_MESSAGES.set(messages);
    }

    // 自分のプロセスグループを作り、時間切れでコマンドの子孫までまとめて止められるようにする
    if !opts.foreground {
        // SAFETY: 自分を新しいプロセスグループのリーダーにするだけ。
        unsafe { libc::setpgid(0, 0) };
    }

    // fork の前にハンドラーを設定し、子が起こすシグナルを取りこぼさない
    install_cleanup(opts.signal);
    // SAFETY: 処理を SIG_IGN にするだけ (バックグラウンドの子が端末を使っても止まらないように)。
    unsafe {
        libc::signal(libc::SIGTTIN, libc::SIG_IGN);
        libc::signal(libc::SIGTTOU, libc::SIG_IGN);
    }
    install_sigchld();

    // 速い posix_spawnp (vfork 相当) で起動し、失敗したら GNU と同じ fork・execvp で起動し直す
    // (エラーの表示・終了コードや、ENOEXEC のときの /bin/sh での実行を GNU と同じにするため)
    let pid = match spawn(&argv) {
        Some(pid) => pid,
        None => {
            // SAFETY: timeout は単一スレッドなので、fork の後の子でもすべての処理を安全に行える。
            let pid = unsafe { libc::fork() };
            if pid == -1 {
                let e = std::io::Error::last_os_error();
                report_error(format!("fork system call failed: {}", io_error_message(&e)));
                return EXIT_CANCELED;
            }
            if pid == 0 {
                exec_child(&argv, opts, utf8);
            }
            pid
        }
    };
    MONITORED_PID.store(pid, Ordering::SeqCst);

    // タイマーは SIGALRM を送るので、それを止めたマスクを引き継いでいないようにする
    unblock_signal(libc::SIGALRM);
    settimeout(opts.duration, true);

    // waitpid で子を回収した後に cleanup が (別のプロセスかもしれない) pid にシグナルを送らないよう、
    // cleanup のシグナルと SIGCHLD を止め、sigsuspend の間だけ受ける
    let cleanup_set = block_cleanup_and_chld(opts.signal);
    let mut status: c_int = 0;
    let wait_result = loop {
        // SAFETY: 自分の子を待つだけ。`status` は有効な書き込み先。
        let r = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        if r != 0 {
            break r;
        }
        // SAFETY: 有効な sigset_t を渡し、シグナルを受けるまで待つ。
        unsafe { libc::sigsuspend(&cleanup_set) };
    };

    let timed_out = TIMED_OUT.load(Ordering::SeqCst);
    let mut preserve_status = opts.preserve_status;
    let status = if wait_result < 0 {
        let e = std::io::Error::last_os_error();
        report_error(format!(
            "error waiting for command: {}",
            io_error_message(&e)
        ));
        EXIT_CANCELED
    } else if libc::WIFEXITED(status) {
        libc::WEXITSTATUS(status)
    } else if libc::WIFSIGNALED(status) {
        let sig = libc::WTERMSIG(status);
        if libc::WCOREDUMP(status) {
            report_error("the monitored command dumped core");
        }
        if !timed_out && disable_core_dumps() {
            // 同じシグナルで自分も終了する
            // SAFETY: 処理を既定に戻して自分に送るだけ。
            unsafe { libc::signal(sig, libc::SIG_DFL) };
            unblock_signal(sig);
            // SAFETY: 自分にシグナルを送るだけ。
            unsafe { libc::raise(sig) };
        }
        // --foreground では timeout 自身に SIGKILL を送らないので、強制終了を区別できるようにする
        if timed_out && sig == libc::SIGKILL {
            preserve_status = true;
        }
        sig + 128
    } else {
        report_error(format!("unknown status from command ({status})"));
        1
    };
    if STDERR_FAILED.load(Ordering::SeqCst) {
        // GNU の close_stdout が標準エラーのエラーで _exit (EXIT_CANCELED) する
        EXIT_CANCELED
    } else if timed_out && !preserve_status {
        EXIT_TIMEDOUT
    } else {
        status
    }
}

/// `posix_spawnp` でコマンドを起動する (Linux の glibc は `clone (CLONE_VM | CLONE_VFORK)` で
/// 起動するので、fork でページテーブルを複製するより速い)。失敗したら `None`。
///
/// 子の状態は fork・execvp で起動した場合と同じにする: SIGTTIN・SIGTTOU を既定に戻し
/// (glibc はハンドラーを設定したシグナルも既定に戻す)、シグナルマスクは引き継ぎ、起動時に閉じていた
/// 標準入出力は閉じて渡す。
#[cfg(target_os = "linux")]
fn spawn(argv: &[*const c_char]) -> Option<libc::pid_t> {
    extern "C" {
        static environ: *const *const c_char;
    }
    // SAFETY: 以下はすべて、初期化した posix_spawnattr_t・posix_spawn_file_actions_t と、
    // NUL 終端の文字列の配列 `argv`・`environ` を glibc に渡すだけ。単一スレッドなので
    // `environ` を同時に書き換える処理は無い。
    unsafe {
        let mut attr: libc::posix_spawnattr_t = std::mem::zeroed();
        if libc::posix_spawnattr_init(&mut attr) != 0 {
            return None;
        }
        let mut actions: libc::posix_spawn_file_actions_t = std::mem::zeroed();
        if libc::posix_spawn_file_actions_init(&mut actions) != 0 {
            libc::posix_spawnattr_destroy(&mut attr);
            return None;
        }
        let sigdefault = sigset(&[libc::SIGTTIN, libc::SIGTTOU]);
        let mut ok = libc::posix_spawnattr_setsigdefault(&mut attr, &sigdefault) == 0
            && libc::posix_spawnattr_setflags(&mut attr, libc::POSIX_SPAWN_SETSIGDEF as _) == 0;
        for fd in 0..=2 {
            if ok && fsh_common::stdfds::was_closed(fd) {
                ok = libc::posix_spawn_file_actions_addclose(&mut actions, fd) == 0;
            }
        }
        let mut pid: libc::pid_t = 0;
        if ok {
            ok = libc::posix_spawnp(
                &mut pid,
                argv[0],
                &actions,
                &attr,
                argv.as_ptr().cast(),
                environ.cast(),
            ) == 0;
        }
        libc::posix_spawn_file_actions_destroy(&mut actions);
        libc::posix_spawnattr_destroy(&mut attr);
        ok.then_some(pid)
    }
}

/// Linux 以外では常に fork・execvp で起動する。
#[cfg(not(target_os = "linux"))]
fn spawn(_argv: &[*const c_char]) -> Option<libc::pid_t> {
    None
}

/// fork した子: コマンドを `execvp` で実行する。失敗したら GNU と同じメッセージで終了する。
fn exec_child(argv: &[*const c_char], opts: &Options, utf8: bool) -> ! {
    // exec は SIG_IGN を既定に戻さないので戻す
    // SAFETY: 処理を SIG_DFL にするだけ。
    unsafe {
        libc::signal(libc::SIGTTIN, libc::SIG_DFL);
        libc::signal(libc::SIGTTOU, libc::SIG_DFL);
    }
    // 起動時に閉じていた標準入出力は、GNU と同じく閉じたままコマンドに渡す
    // (exec に失敗した後のエラーメッセージも、GNU と同じく閉じた fd に書いて失われる)
    // SAFETY: timeout は fd 0〜2 を所有する値を作らず、この後は exec するか終了するだけ。
    unsafe { fsh_common::stdfds::reclose() };
    // SAFETY: argv は NUL 終端の文字列へのポインタの、ヌルポインタで終わる配列で、
    // 呼び出しの間は呼び出し元の `args` が保持する。
    unsafe { libc::execvp(argv[0], argv.as_ptr()) };
    let err = std::io::Error::last_os_error();
    let (msg, status) = crate::exec_failure(&opts.command[0], &err, utf8);
    report_error(msg);
    // 標準エラーに書けなければ、GNU の close_stdout と同じく 125
    let status = if STDERR_FAILED.load(Ordering::SeqCst) {
        EXIT_CANCELED
    } else {
        status
    };
    // SAFETY: 子プロセスを終了するだけ。
    unsafe { libc::_exit(status) }
}

/// `errno` の場所。
fn errno_location() -> *mut c_int {
    #[cfg(target_os = "linux")]
    // SAFETY: スレッドごとの errno の場所を返すだけ。
    unsafe {
        libc::__errno_location()
    }
    #[cfg(not(target_os = "linux"))]
    // SAFETY: スレッドごとの errno の場所を返すだけ。
    unsafe {
        libc::__error()
    }
}

/// シグナル `sig` を送る (GNU の `send_sig`)。プロセスグループ全体 (`where == 0`) に送るときは、
/// 自分がそのシグナルで処理を繰り返さないよう、先に自分では無視する。
fn send_sig(target: libc::pid_t, sig: c_int) {
    // SAFETY: シグナルの処理を変えてシグナルを送るだけ。どちらも async-signal-safe。
    unsafe {
        if target == 0 {
            libc::signal(sig, libc::SIG_IGN);
        }
        libc::kill(target, sig);
    }
}

/// SIGCHLD のハンドラー (sigsuspend を中断させるためだけのもの)。
extern "C" fn chld(_sig: c_int) {}

/// 時間切れ (SIGALRM) と、timeout が受けた終了のシグナルのハンドラー (GNU の `cleanup`)。
///
/// 中で行うのはアトミック変数の読み書き、タイマーの設定、あらかじめ作った表示の `write`、
/// `signal`・`kill`・`_exit` だけ (メモリを確保しない)。
extern "C" fn cleanup(sig: c_int) {
    let mut sig = sig;
    if sig == libc::SIGALRM {
        TIMED_OUT.store(true, Ordering::SeqCst);
        sig = TERM_SIGNAL.load(Ordering::SeqCst);
    }
    let pid = MONITORED_PID.load(Ordering::SeqCst);
    if pid == 0 {
        // 子 (exec の前) か、まだ fork から戻っていない
        // SAFETY: プロセスを終了するだけ。async-signal-safe。
        unsafe { libc::_exit(128 + sig) };
    }
    let kill_after = f64::from_bits(KILL_AFTER.load(Ordering::SeqCst));
    if kill_after != 0.0 {
        let errno = errno_location();
        // SAFETY: このスレッドの errno を読むだけ (settimeout が書き換えうるので保存する)。
        let saved_errno = unsafe { *errno };
        // 次の時間切れで SIGKILL を送る
        TERM_SIGNAL.store(libc::SIGKILL, Ordering::SeqCst);
        settimeout(kill_after, false);
        // 後で受けたシグナルで SIGKILL のタイマーを設定し直さない
        KILL_AFTER.store(0, Ordering::SeqCst);
        // SAFETY: 保存した errno を戻すだけ。
        unsafe { *errno = saved_errno };
    }
    if let Some(msg) = VERBOSE_MESSAGES
        .get()
        .and_then(|m| usize::try_from(sig).ok().and_then(|i| m.get(i)))
    {
        write_stderr(msg);
    }
    // コマンドが自分でグループのリーダーになった場合や、別のグループにいる場合に備え、直接送る
    send_sig(pid, sig);
    // 通常はコマンドは作ったグループに残っているので、グループのすべてのプロセスに送る
    if !FOREGROUND.load(Ordering::SeqCst) {
        send_sig(0, sig);
        if sig != libc::SIGKILL && sig != libc::SIGCONT {
            send_sig(pid, libc::SIGCONT);
            send_sig(0, libc::SIGCONT);
        }
    }
}

/// `duration` 秒後に SIGALRM を受けるタイマーを設定する (GNU の `settimeout`)。0 なら設定しない。
///
/// Linux は `timer_create`・`timer_settime` (ナノ秒単位)、それ以外は `setitimer` (マイクロ秒単位)。
/// 失敗したら `alarm` (秒単位) で設定する。範囲を超える値は最大の値とみなす。
fn settimeout(duration: f64, warn: bool) {
    let ts = dtotimespec(duration);

    #[cfg(target_os = "linux")]
    {
        let its = libc::itimerspec {
            it_interval: libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: ts,
        };
        let mut timerid: libc::timer_t = std::ptr::null_mut();
        // SAFETY: 書き込み先の有効な timer_t を渡す。sevp が NULL なので期限に SIGALRM を受ける。
        if unsafe { libc::timer_create(libc::CLOCK_REALTIME, std::ptr::null_mut(), &mut timerid) }
            == 0
        {
            // SAFETY: 作ったタイマーと有効な itimerspec を渡す。
            if unsafe { libc::timer_settime(timerid, 0, &its, std::ptr::null_mut()) } == 0 {
                return;
            }
            if warn {
                warn_os_error("warning: timer_settime");
            }
            // SAFETY: 作ったタイマーを消すだけ。
            unsafe { libc::timer_delete(timerid) };
        } else if warn && std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOSYS) {
            warn_os_error("warning: timer_create");
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        // マイクロ秒に切り上げる
        let mut tv = libc::timeval {
            tv_sec: ts.tv_sec,
            tv_usec: ((ts.tv_nsec + 999) / 1000) as libc::suseconds_t,
        };
        if tv.tv_usec == 1_000_000 {
            if tv.tv_sec != libc::time_t::MAX {
                tv.tv_sec += 1;
                tv.tv_usec = 0;
            } else {
                tv.tv_usec -= 1;
            }
        }
        let it = libc::itimerval {
            it_interval: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            it_value: tv,
        };
        // SAFETY: 有効な itimerval を渡す。
        if unsafe { libc::setitimer(libc::ITIMER_REAL, &it, std::ptr::null_mut()) } == 0 {
            return;
        }
        if warn && std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOSYS) {
            warn_os_error("warning: setitimer");
        }
    }

    // 秒単位の alarm に切り上げる
    let timeint = if f64::from(u32::MAX) <= duration {
        u32::MAX
    } else {
        // 0 以上 u32::MAX 未満なので収まる (C のキャストと同じく切り捨て)
        let floor = duration as u32;
        floor + u32::from(f64::from(floor) < duration)
    };
    // SAFETY: タイマーを設定するだけ。
    unsafe { libc::alarm(timeint) };
}

/// `timeout: MSG: <errno の説明>` (警告。終了しない)。
fn warn_os_error(msg: &str) {
    let e = std::io::Error::last_os_error();
    report_error(format!("{msg}: {}", io_error_message(&e)));
}

/// gnulib の `dtotimespec`: 秒数を `timespec` にする (端数のナノ秒は切り上げる)。
/// `time_t` に収まらなければ最大の値にする。`sec` は 0 以上 (NaN でない) であること。
fn dtotimespec(sec: f64) -> libc::timespec {
    const HZ: i64 = 1_000_000_000;
    let max = libc::time_t::MAX;
    let max_f = max as f64;
    // `sec` は NaN でないので、GNU の `! (sec < 1.0 + TYPE_MAXIMUM (time_t))` と同じ
    if sec >= 1.0 + max_f {
        return libc::timespec {
            tv_sec: max,
            tv_nsec: HZ as libc::c_long - 1,
        };
    }
    // 範囲は上で確かめた。C のキャストと同じく小数部を切り捨てる
    let s = sec as i64;
    let frac = HZ as f64 * (sec - s as f64);
    let mut ns = frac as i64;
    if (ns as f64) < frac {
        ns += 1;
    }
    let s = s + ns / HZ;
    let ns = ns % HZ;
    libc::timespec {
        tv_sec: libc::time_t::try_from(s).unwrap_or(max),
        tv_nsec: ns as libc::c_long,
    }
}

/// `sig` のマスクを外す (失敗したら警告する)。
fn unblock_signal(sig: c_int) {
    let set = sigset(&[sig]);
    // SAFETY: 初期化済みの sigset_t を渡す。
    if unsafe { libc::sigprocmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut()) } != 0 {
        warn_os_error("warning: sigprocmask");
    }
}

/// `signals` を含む sigset_t (不正な番号は無視する)。
fn sigset(signals: &[c_int]) -> libc::sigset_t {
    // SAFETY: sigset_t は全ビットが 0 でも有効な C の値で、sigemptyset で初期化する。
    let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };
    // SAFETY: 有効な sigset_t へのポインタを渡す。不正な番号の sigaddset は失敗するだけ。
    unsafe {
        libc::sigemptyset(&mut set);
        for &sig in signals {
            libc::sigaddset(&mut set, sig);
        }
    }
    set
}

/// `sig` のハンドラーを `handler` にする (`sa_mask` は空、`SA_RESTART`)。失敗は無視する。
fn install_handler(sig: c_int, handler: extern "C" fn(c_int)) {
    // SAFETY: sigaction は全ビットが 0 でも有効な C の構造体。
    let mut sa: libc::sigaction = unsafe { std::mem::zeroed() };
    sa.sa_mask = sigset(&[]);
    sa.sa_sigaction = handler as *const () as libc::sighandler_t;
    sa.sa_flags = libc::SA_RESTART;
    // SAFETY: 有効な構造体を渡す。ハンドラーは async-signal-safe な処理だけを行う。
    unsafe { libc::sigaction(sig, &sa, std::ptr::null_mut()) };
}

fn install_sigchld() {
    install_handler(libc::SIGCHLD, chld);
    // マスクは親から引き継ぐので、SIGCHLD が止められていないようにする
    unblock_signal(libc::SIGCHLD);
}

/// 時間切れ・終了のシグナルのハンドラーを設定する (GNU と同じく、無視されていても設定する)。
fn install_cleanup(sigterm: c_int) {
    for sig in [
        libc::SIGALRM,
        libc::SIGINT,
        libc::SIGQUIT,
        libc::SIGHUP,
        libc::SIGTERM,
        sigterm,
    ] {
        install_handler(sig, cleanup);
    }
}

/// cleanup のシグナルと SIGCHLD を止め、元のマスクを返す。
fn block_cleanup_and_chld(sigterm: c_int) -> libc::sigset_t {
    let set = sigset(&[
        libc::SIGALRM,
        libc::SIGINT,
        libc::SIGQUIT,
        libc::SIGHUP,
        libc::SIGTERM,
        sigterm,
        libc::SIGCHLD,
    ]);
    let mut old = sigset(&[]);
    // SAFETY: 初期化済みの sigset_t と書き込み先を渡す。
    if unsafe { libc::sigprocmask(libc::SIG_BLOCK, &set, &mut old) } != 0 {
        warn_os_error("warning: sigprocmask");
    }
    old
}

/// コアダンプを止める。Linux は `prctl (PR_SET_DUMPABLE, 0)`、それ以外は `RLIMIT_CORE` を 0 にする。
fn disable_core_dumps() -> bool {
    #[cfg(target_os = "linux")]
    // SAFETY: 自分の dumpable 属性を変えるだけ。
    let ok = unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0) } == 0;
    #[cfg(not(target_os = "linux"))]
    let ok = {
        let rl = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: 有効な rlimit を渡す。
        unsafe { libc::setrlimit(libc::RLIMIT_CORE, &rl) == 0 }
    };
    if !ok {
        warn_os_error("warning: disabling core dumps failed");
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timespecs() {
        let ts = dtotimespec(1.5);
        assert_eq!((ts.tv_sec, ts.tv_nsec), (1, 500_000_000));
        let ts = dtotimespec(1e-10);
        assert_eq!((ts.tv_sec, ts.tv_nsec), (0, 1));
        let ts = dtotimespec(0.0);
        assert_eq!((ts.tv_sec, ts.tv_nsec), (0, 0));
        let ts = dtotimespec(f64::INFINITY);
        assert_eq!((ts.tv_sec, ts.tv_nsec), (libc::time_t::MAX, 999_999_999));
    }
}
