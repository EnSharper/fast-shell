//! 終了時に標準出力を閉じて行うエラーの確認と、標準エラーへの書き込みの失敗の記録・反映
//! (gnulib の `close_stdout` と `exit_failure`)。
//!
//! # 標準出力
//!
//! NFS やクォータのあるファイルシステムでは、`write` が成功しても、`close` で初めて書き込みの失敗
//! (`EIO`・`ENOSPC`・`EDQUOT`) が返ることがある。GNU の各コマンドは `atexit (close_stdout)` で終了時に
//! 標準出力を閉じ、失敗していれば `PROG: write error: <エラー>` を表示して `exit_failure` で終了する。
//! fast-shell でも、各コマンドの `main` の最初で [`close_stdout_at_exit`] を呼んで同じ確認を登録する
//! (登録を忘れると、このクレートの `tests/close_stdout.rs` が失敗する)。
//!
//! 書き込みの失敗 (`write` のエラー) は、各コマンドが報告する。
//!
//! # 標準エラー
//!
//! GNU の各コマンドは `atexit (close_stdout)` を登録し、終了時に標準エラーを `close_stream` で閉じる。
//! それまでに標準エラーへの書き込みに失敗していれば (`ferror (stderr)`)、本来の終了コードに関係なく
//! `_exit (exit_failure)` で終了する (`2>/dev/full` や `2>&-` で警告を出すと、成功していても 1 になる)。
//!
//! fast-shell では、標準エラーへの書き込みをすべてこのモジュール ([`write_stderr`]・[`Stderr`]・
//! [`crate::report_error`] など) で行い、失敗を記録する。`std::io::stderr()` は `EBADF` を成功として
//! 扱うため直接使わない (`clippy.toml` で禁止している)。
//!
//! Unix では、標準エラーに書いていれば終了時に閉じ、`close` で初めて分かる失敗も `exit_failure` にする。
//!
//! # 標準入力
//!
//! 標準入力も書き込みができるファイルを指すことがあり (`cmd <>file >&0`)、`close` のエラーは 1 つの
//! 記述子を閉じたときだけ返ることがある。使った標準入力は [`crate::InFile`] が閉じずに残し、GNU が終了前に
//! 閉じるコマンドでは、終了時に閉じて失敗を報告する。
//!
//! 終了時の反映は次のとおり。
//!
//! - 標準出力の確認を登録するとき (しなければ、初めて標準エラーに書くとき。Windows では初めて失敗を
//!   記録したとき) に `atexit` でフックを登録し、フックが `_exit (exit_failure)` で終了する。
//!   `main` から戻る経路 (`ExitCode`・C の `main`) は、どのプラットフォームでも C ランタイムの `exit`
//!   を通るので、コマンド側の変更は要らない。
//! - `std::process::exit` は Windows では `ExitProcess` を直接呼び、`atexit` のフックが動かない。
//!   そのため途中で終了するときは [`exit`] を使う (`clippy.toml` で `std::process::exit` を禁止している)。
//!
//! `exit_failure` は既定で 1。GNU 9.4 で `initialize_exit_failure` により変えているコマンドは、
//! 起動時に [`set_exit_failure`] で同じ値にする。
//!
//! | コマンド | `exit_failure` |
//! |---|---|
//! | chroot・env・nice・runcon・stdbuf・timeout | 125 (`EXIT_CANCELED`) |
//! | nohup | 125 (`POSIXLY_CORRECT` が設定されていれば 127) |
//! | expr・tty | 3 |
//! | ls・printenv・sort・test (`[`) | 2 |

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Once;

/// 標準エラーへの書き込みに失敗したか (GNU の `ferror (stderr)`)。
static FAILED: AtomicBool = AtomicBool::new(false);

/// GNU の `exit_failure`。
static EXIT_FAILURE: AtomicI32 = AtomicI32::new(1);

/// 終了時に標準出力を閉じるときの、エラーの表示に使うコマンドの名前 (登録していなければ閉じない)。
#[cfg(unix)]
static STDOUT_PROG: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// 標準出力への書き込みの失敗を表示したか。
static STDOUT_REPORTED: AtomicBool = AtomicBool::new(false);

/// 標準エラーに書いたか。
#[cfg(unix)]
static STDERR_WRITTEN: AtomicBool = AtomicBool::new(false);

/// 標準入力を使ったか (GNU の `have_read_stdin`)。
#[cfg(unix)]
static STDIN_USED: AtomicBool = AtomicBool::new(false);

/// 終了時に標準出力を閉じないか ([`ignore_stdout`])。
static STDOUT_IGNORED: AtomicBool = AtomicBool::new(false);

/// 終了時のフックの登録。
static HOOK: Once = Once::new();

/// `exit_failure` を設定する (GNU の `initialize_exit_failure`)。`main` の最初に呼ぶ。
pub fn set_exit_failure(status: i32) {
    EXIT_FAILURE.store(status, Ordering::Relaxed);
}

/// 現在の `exit_failure` (既定は 1)。
pub fn exit_failure() -> i32 {
    EXIT_FAILURE.load(Ordering::Relaxed)
}

/// これまでに標準エラーへの書き込みに失敗したか (GNU の `ferror (stderr)`)。
pub fn stderr_failed() -> bool {
    FAILED.load(Ordering::Relaxed)
}

/// 終了コード (GNU の `close_stdout` の標準エラーの確認)。
///
/// 標準エラーへの書き込みに失敗していたら `exit_failure`、そうでなければ `status`。
pub fn status(status: i32) -> i32 {
    if stderr_failed() {
        exit_failure()
    } else {
        status
    }
}

#[cfg(unix)]
use libc as sys;

/// C ランタイムの `atexit`・`_exit` (Windows では libc クレートを使っていないので宣言する)。
#[cfg(windows)]
mod sys {
    use std::ffi::c_int;

    extern "C" {
        pub fn atexit(cb: extern "C" fn()) -> c_int;
        pub fn _exit(status: c_int) -> !;
    }
}

/// 終了時に標準出力を閉じて、エラーを `prog: write error: <エラー>` と表示するよう登録する
/// (GNU の `atexit (close_stdout)`)。`main` の最初に呼ぶ。32 ビットのターゲットでは、大きすぎる確保の
/// panic を `memory exhausted` にする処理も設定する。
///
/// - 失敗したら、本来の終了コードに関係なく [`exit_failure`] で終了する。
/// - 標準出力が既に閉じていれば (`EBADF`) 何もしない。GNU と同じく、閉じた標準出力で起動しても、
///   何も書かなければ成功する。`EPIPE` も、書き込みと同じく静かに扱う。
/// - 他のプログラムを `exec` で実行した場合は、GNU と同じく確認しない。
///
/// Windows では、ハンドルを閉じるときに書き込みの失敗が返らないので、何もしない。
pub fn close_stdout_at_exit(prog: &'static str) {
    #[cfg(target_pointer_width = "32")]
    report_capacity_overflow(prog);
    #[cfg(unix)]
    {
        // 2 回目以降の呼び出しは無視する
        let _ = STDOUT_PROG.set(prog);
        register_hook();
    }
    #[cfg(not(unix))]
    let _ = prog;
}

/// 大きすぎる確保の panic (`capacity overflow`) を、GNU の `xalloc_die` と同じ
/// `PROG: memory exhausted` と [`exit_failure`] での終了にする (32 ビットのターゲットだけ)。
///
/// 32 ビットでは、1 GiB を超える行などをためる `Vec` が 2 GiB (`isize::MAX`) を超えようとすると、
/// ライブラリの中で panic する。GNU も同じ大きさの確保に失敗して `memory exhausted` で終わる。
/// 確保の失敗を自分で扱う (それまでの出力を書き出してからエラーにする) コマンドでは
/// `Vec::try_reserve` を使い、これはその漏れを補う。ここで終了すると、各コマンドのバッファにある
/// 出力は書き出されない。
///
/// 対象は、std が `capacity overflow` という文言で panic する `Vec`・`VecDeque`・`String` の拡張と、
/// `repeat` (文字列の payload が `String` になる)。`HashMap` のあふれは別の文言
/// (`Hash table capacity overflow`) なので対象にしない (要素が 1 バイトでも 2^29 個ほど要る)。
///
/// アロケーターが失敗した場合 (`handle_alloc_error`) は panic にならず、安定版の Rust では変えられない。
#[cfg(target_pointer_width = "32")]
fn report_capacity_overflow(prog: &'static str) {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info.payload();
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str));
        if message == Some("capacity overflow") {
            crate::report_error(prog, "memory exhausted");
            exit(exit_failure());
        }
        default(info);
    }));
}

/// 終了時に標準出力を確認しないようにする。出力ファイルを指定されたコマンドが、そのファイルを開いた
/// 後に呼ぶ (GNU の sort・shuf・uniq・ptx は、出力ファイルを標準出力に付け替えるので、元の標準出力の
/// `close` のエラーは確認されない)。出力ファイルは [`crate::OutFile::close`] で確かめること。
pub fn ignore_stdout() {
    STDOUT_IGNORED.store(true, Ordering::Relaxed);
}

/// これまでに使った標準入力を、終了時に閉じて確かめないようにする。GNU が標準入力を閉じずに終了する経路
/// (`sort -c` など) や、閉じる対象にしない使い方 (`du -X -`) で、標準入力を使った後に呼ぶ。その後に
/// また使えば、確かめるようになる。
pub fn ignore_stdin() {
    #[cfg(unix)]
    set_stdin_used(false);
}

/// 標準出力への書き込みの失敗を表示したことを記録する (終了時の `close` も失敗したときに、同じ失敗を
/// 二重に表示しない)。
pub(crate) fn stdout_failure_reported() {
    STDOUT_REPORTED.store(true, Ordering::Relaxed);
}

/// 標準出力を閉じ、失敗したら表示して終了する (gnulib の `close_stdout` の前半)。
#[cfg(unix)]
fn close_stdout() {
    let Some(prog) = STDOUT_PROG.get() else {
        return;
    };
    if STDOUT_IGNORED.load(Ordering::Relaxed) {
        return;
    }
    // SAFETY: プロセスの終了時で、この後に標準出力を使う処理は無い (`OutFile` は fd 1 を借りるだけで
    // drop では閉じず、`atexit` のフックが動く時点で各コマンドの出力は終わっている)。
    if unsafe { libc::close(1) } == 0 {
        return;
    }
    let e = io::Error::last_os_error();
    if e.raw_os_error() == Some(libc::EBADF) || crate::is_broken_pipe(&e) {
        return;
    }
    if !STDOUT_REPORTED.load(Ordering::Relaxed) {
        crate::report_write_error(prog, &e);
    }
    // SAFETY: `on_exit` の `_exit` と同じ。
    unsafe { sys::_exit(exit_failure()) }
}

/// 標準入力を使ったことを記録するか、取り消す ([`crate::InFile`])。
#[cfg(unix)]
pub(crate) fn set_stdin_used(used: bool) {
    STDIN_USED.store(used, Ordering::Relaxed);
}

/// GNU 9.4 の `prog` が、使った標準入力を終了時に閉じて失敗を報告するなら、そのメッセージと、標準出力を
/// 書き終えてから閉じるか。
///
/// GNU は標準入力を先に閉じるが、出力を stdio のバッファに残しているコマンドでは、その書き込みの失敗は
/// 標準出力を閉じるときに分かる。
#[cfg(unix)]
fn stdin_close_message(prog: &str) -> Option<(&'static str, bool)> {
    Some(match prog {
        "cat" => ("closing standard input", true),
        "cksum" | "sum" | "md5sum" | "b2sum" | "sha1sum" | "sha224sum" | "sha256sum"
        | "sha384sum" | "sha512sum" | "tee" => ("standard input", true),
        "sort" => ("close failed: -", true),
        "split" | "wc" => ("-", true),
        "base32" | "base64" | "basenc" | "fmt" => ("closing standard input", false),
        "date" => ("'standard input'", false),
        "od" | "pr" | "tr" | "tsort" => ("standard input", false),
        "comm" | "cut" | "dircolors" | "expand" | "fold" | "head" | "join" | "nl" | "paste"
        | "tac" | "tail" | "unexpand" => ("-", false),
        "csplit" | "shuf" => ("read error", false),
        "du" | "uniq" => ("error reading '-'", false),
        "cp" | "install" | "ln" | "mv" | "rm" => ("error closing file", false),
        _ => return None,
    })
}

/// GNU 9.4 の `prog` が、使わなくても標準入力を閉じるか (`atexit (close_stdin)`)。
#[cfg(unix)]
fn always_closes_stdin(prog: &str) -> bool {
    matches!(prog, "cp" | "install" | "ln" | "mv" | "rm")
}

/// 標準入力を、GNU が閉じる場合なら閉じる。失敗したら表示して偽を返す。
#[cfg(unix)]
fn close_stdin(before_stdout: bool) -> bool {
    let Some(prog) = STDOUT_PROG.get() else {
        return true;
    };
    if !STDIN_USED.load(Ordering::Relaxed) && !always_closes_stdin(prog) {
        return true;
    }
    let Some((message, first)) = stdin_close_message(prog) else {
        return true;
    };
    // SAFETY: プロセスの終了時で、この後に標準入力を使う処理は無い (`InFile` は fd 0 を借りるだけで
    // drop では閉じない)。
    if first != before_stdout || unsafe { libc::close(0) } == 0 {
        return true;
    }
    let e = io::Error::last_os_error();
    if e.raw_os_error() == Some(libc::EBADF) {
        return true;
    }
    if STDOUT_REPORTED.load(Ordering::Relaxed) {
        return false;
    }
    if *prog == "du" {
        // GNU は `errno` を渡さない
        crate::report_error(prog, message);
    } else {
        let e = crate::io_error_message(&e);
        crate::report_error(prog, format_args!("{message}: {e}"));
    }
    false
}

/// 標準エラーに書いていれば閉じる。`close` が失敗したら偽を返す (gnulib の `close_stdout` の後半)。
#[cfg(unix)]
fn close_stderr() -> bool {
    !STDERR_WRITTEN.load(Ordering::Relaxed)
        // SAFETY: プロセスの終了時で、この後に標準エラーを使う処理は無い ([`raw_write`] は fd 2 を借りる
        // だけで閉じない)。
        || unsafe { libc::close(2) } == 0
        || io::Error::last_os_error().raw_os_error() == Some(libc::EBADF)
}

/// 終了時のフック (gnulib の `close_stdout`)。標準入出力を閉じるのに失敗したか、標準エラーへの書き込みに
/// 失敗していれば `exit_failure` で終了する。
extern "C" fn on_exit() {
    #[cfg(unix)]
    let closed = {
        let mut ok = close_stdin(true);
        close_stdout();
        ok &= close_stdin(false);
        ok & close_stderr()
    };
    #[cfg(not(unix))]
    let closed = true;
    if !closed || stderr_failed() {
        // SAFETY: `_exit` はプロセスを直ちに終了するだけで、メモリの安全性に関わる前提は無い。
        // fast-shell は `std::io::stdout()` を使わず、標準出力のバッファは各コマンドが `main` から
        // 戻る前 (または [`exit`] の前) に書き出す。`atexit` で他の後始末を登録しないので、`_exit` で
        // 飛ばす処理は無い (`#![no_main]` のコマンドでは std の後始末も動かないが、頼っていない)。
        unsafe { sys::_exit(exit_failure()) }
    }
}

/// 終了時のフックを (まだなら) 登録する。
fn register_hook() {
    HOOK.call_once(|| {
        // SAFETY: `on_exit` は引数を取らない `extern "C"` の関数で、プロセスの終了まで有効。
        // 登録に失敗しても (戻り値が 0 以外)、[`exit`] と [`status`] での反映は残る。
        unsafe {
            sys::atexit(on_exit);
        }
    });
}

/// 標準エラーへの書き込みの失敗を記録する。
///
/// `std::io::stderr()` 以外の経路で標準エラーに書き、失敗したとき (timeout のシグナルハンドラーの
/// 外での確認など) に使う。シグナルハンドラーからは呼ばないこと (`atexit` の登録を行うため)。
pub fn record_stderr_failure() {
    FAILED.store(true, Ordering::Relaxed);
    register_hook();
}

/// `data` を標準エラーにそのまま書く。失敗したら記録する ([`stderr_failed`])。
///
/// Windows のコンソールは非 UTF-8 のバイト列を書けないため、Windows では不正な部分を U+FFFD に
/// 置き換える。
pub fn write_stderr(data: &[u8]) {
    let ok = write_recording(data, raw_write, &FAILED);
    // Unix では、書けていても終了時に閉じて確かめる
    if !ok || cfg!(unix) {
        register_hook();
    }
}

/// `write` で `data` を書き、失敗したら `failed` に記録する (一度立てた記録は消さない。GNU の
/// `ferror`)。書けたら真。
///
/// Windows では非 UTF-8 の部分を U+FFFD に置き換えてから書く。
fn write_recording(
    data: &[u8],
    write: impl FnOnce(&[u8]) -> io::Result<()>,
    failed: &AtomicBool,
) -> bool {
    #[cfg(windows)]
    let data = String::from_utf8_lossy(data);
    #[cfg(windows)]
    let data = data.as_bytes();
    let ok = write(data).is_ok();
    if !ok {
        failed.store(true, Ordering::Relaxed);
    }
    ok
}

/// 標準エラーへ書く。Unix では fd 2 に直接書く (`std::io::Stderr` は `EBADF` を握りつぶすため)。
#[cfg(unix)]
fn raw_write(data: &[u8]) -> io::Result<()> {
    use std::fs::File;
    use std::mem::ManuallyDrop;
    use std::os::fd::FromRawFd;
    // SAFETY: fd 2 を借りるだけで、`ManuallyDrop` により閉じない。fd 2 が閉じていれば書き込みが
    // `EBADF` で失敗する (起動時に閉じていた場合は `stdfds` が読み込み専用で埋めている)。
    let mut f = ManuallyDrop::new(unsafe { File::from_raw_fd(2) });
    STDERR_WRITTEN.store(true, Ordering::Relaxed);
    f.write_all(data)
}

/// 標準エラーへ書く。Windows ではコンソールへの UTF-16 での書き込みを `std::io::Stderr` に任せる。
///
/// `std::io::Stderr` はハンドルが無い場合の書き込みを成功として扱うので、その場合は先に
/// `ERROR_INVALID_HANDLE` で失敗にする。
#[cfg(windows)]
fn raw_write(data: &[u8]) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    /// `ERROR_INVALID_HANDLE`。
    const ERROR_INVALID_HANDLE: i32 = 6;
    #[expect(
        clippy::disallowed_methods,
        reason = "コンソールへの書き込みを std に任せる。失敗はここで記録する"
    )]
    let err = io::stderr();
    let handle = err.as_raw_handle();
    // INVALID_HANDLE_VALUE は -1
    if handle.is_null() || handle as isize == -1 {
        return Err(io::Error::from_raw_os_error(ERROR_INVALID_HANDLE));
    }
    let mut err = err.lock();
    err.write_all(data)
}

/// [`write_stderr`] で書く [`Write`] (書き込みの失敗は記録して、呼び出し側には成功として返す。
/// GNU の `fprintf (stderr, ...)` と同じく、失敗は終了時に反映する)。
///
/// `write` の 1 回ごとに 1 回の書き込みにするので、`write_all` で 1 行ずつ書くこと
/// (`write!` で書式を使う場合は、先に `Vec` や `String` に組み立てる)。
#[derive(Debug, Default, Clone, Copy)]
pub struct Stderr;

impl Write for Stderr {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        write_stderr(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// 標準エラーの失敗を反映して終了する ([`status`] を `std::process::exit` に渡す)。
///
/// `main` から戻らずに終了するときは `std::process::exit` の代わりにこれを使う (Windows では
/// `std::process::exit` で `atexit` のフックが動かないため)。
pub fn exit(code: i32) -> ! {
    #[expect(
        clippy::disallowed_methods,
        reason = "標準エラーの失敗を反映した終了コードで終了する"
    )]
    std::process::exit(status(code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_write_failures() {
        let flag = AtomicBool::new(false);
        let mut out = Vec::new();
        let ok = write_recording(
            b"ok\n",
            |d| {
                out.extend_from_slice(d);
                Ok(())
            },
            &flag,
        );
        assert!(ok);
        assert_eq!(out, b"ok\n");
        assert!(!flag.load(Ordering::Relaxed));

        let ok = write_recording(
            b"x",
            |_| Err(io::Error::from(io::ErrorKind::BrokenPipe)),
            &flag,
        );
        assert!(!ok);
        assert!(flag.load(Ordering::Relaxed));
        // 一度立った記録は、後の書き込みが成功しても消えない (GNU の `ferror`)
        assert!(write_recording(b"y", |_| Ok(()), &flag));
        assert!(flag.load(Ordering::Relaxed));
    }

    #[test]
    fn keeps_or_replaces_invalid_utf8() {
        let flag = AtomicBool::new(false);
        let mut out = Vec::new();
        write_recording(
            b"a\xffb",
            |d| {
                out.extend_from_slice(d);
                Ok(())
            },
            &flag,
        );
        // Unix ではそのまま、Windows では U+FFFD に置き換える
        if cfg!(windows) {
            assert_eq!(out, "a\u{fffd}b".as_bytes());
        } else {
            assert_eq!(out, b"a\xffb");
        }
    }

    // 注意: グローバルな `FAILED` を読む。このクレートのテストで標準エラーへ書く処理を呼ぶテストを
    // 足すと、並行して動くこのテストが失敗しうる。
    #[test]
    fn status_without_failures() {
        assert!(!stderr_failed());
        assert_eq!(exit_failure(), 1);
        assert_eq!(status(3), 3);
        assert_eq!(status(0), 0);
    }
}
