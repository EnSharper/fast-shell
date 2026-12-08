//! 標準エラーへの書き込みの失敗の記録と、終了時のその反映 (gnulib の `close_stdout` の標準エラーの
//! 確認と `exit_failure`)。
//!
//! GNU の各コマンドは `atexit (close_stdout)` を登録し、終了時に標準エラーを `close_stream` で閉じる。
//! それまでに標準エラーへの書き込みに失敗していれば (`ferror (stderr)`)、本来の終了コードに関係なく
//! `_exit (exit_failure)` で終了する (`2>/dev/full` や `2>&-` で警告を出すと、成功していても 1 になる)。
//!
//! fast-shell では、標準エラーへの書き込みをすべてこのモジュール ([`write_stderr`]・[`Stderr`]・
//! [`crate::report_error`] など) で行い、失敗を記録する。`std::io::stderr()` は `EBADF` を成功として
//! 扱うため直接使わない (`clippy.toml` で禁止している)。
//!
//! 終了時の反映は次のとおり。
//!
//! - 初めて失敗を記録したときに `atexit` でフックを登録し、フックが `_exit (exit_failure)` で終了する。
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

/// 終了時のフック。標準エラーへの書き込みに失敗していれば `exit_failure` で終了する。
extern "C" fn on_exit() {
    if stderr_failed() {
        // SAFETY: `_exit` はプロセスを直ちに終了するだけで、メモリの安全性に関わる前提は無い。
        // Rust の標準出力のバッファは `main` から戻るとき (または `std::process::exit` の中) に
        // 先に書き出されている。
        unsafe { sys::_exit(exit_failure()) }
    }
}

/// 標準エラーへの書き込みの失敗を記録する。
///
/// `std::io::stderr()` 以外の経路で標準エラーに書き、失敗したとき (timeout のシグナルハンドラーの
/// 外での確認など) に使う。シグナルハンドラーからは呼ばないこと (`atexit` の登録を行うため)。
pub fn record_stderr_failure() {
    FAILED.store(true, Ordering::Relaxed);
    HOOK.call_once(|| {
        // SAFETY: `on_exit` は引数を取らない `extern "C"` の関数で、プロセスの終了まで有効。
        // 登録に失敗しても (戻り値が 0 以外)、[`exit`] と [`status`] での反映は残る。
        unsafe {
            sys::atexit(on_exit);
        }
    });
}

/// `data` を標準エラーにそのまま書く。失敗したら記録する ([`stderr_failed`])。
///
/// Windows のコンソールは非 UTF-8 のバイト列を書けないため、Unix 以外では不正な部分を U+FFFD に
/// 置き換える。
pub fn write_stderr(data: &[u8]) {
    if raw_write(data).is_err() {
        record_stderr_failure();
    }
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
    f.write_all(data)
}

/// 標準エラーへ書く。Windows ではコンソールへの UTF-16 での書き込みを `std::io::Stderr` に任せる
/// (ハンドルが無い場合の失敗は `std::io::Stderr` が成功として扱うので、記録できない)。
#[cfg(not(unix))]
fn raw_write(data: &[u8]) -> io::Result<()> {
    let data = String::from_utf8_lossy(data);
    #[expect(
        clippy::disallowed_methods,
        reason = "コンソールへの書き込みを std に任せる。失敗はここで記録する"
    )]
    let mut err = io::stderr().lock();
    err.write_all(data.as_bytes())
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
