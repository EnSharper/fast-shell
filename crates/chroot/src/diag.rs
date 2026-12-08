//! 標準エラーへのメッセージの表示と、その書き込みの失敗の記録。
//!
//! GNU は `error ()` の書き込みに失敗すると `stderr` のエラー表示 (`ferror`) が立ち、
//! 終了時の `close_stdout` が終了コードを `exit_failure` に変える (chroot.c は `exec` の前には
//! `ferror (stderr)` を確かめない)。`std::io::stderr()` は `EBADF` を握りつぶすため、
//! ここでは fd 2 の複製に直接書いて失敗を記録する。

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use fsh_common::io_error_message;

/// 標準エラーへの書き込みに失敗したか (GNU の `ferror (stderr)`)。
static FAILED: AtomicBool = AtomicBool::new(false);

/// これまでに標準エラーへの書き込みに失敗したか。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
pub fn failed() -> bool {
    FAILED.load(Ordering::Relaxed)
}

/// 標準エラーの複製を作る (書き込みの失敗を `std::io::Stderr` に握りつぶさせないため)。
fn stderr_file() -> io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        Ok(std::fs::File::from(
            io::stderr().as_fd().try_clone_to_owned()?,
        ))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle;
        Ok(std::fs::File::from(
            io::stderr().as_handle().try_clone_to_owned()?,
        ))
    }
}

/// `data` を 1 回の書き込みで標準エラーに書く。失敗したら記録する。
fn write_stderr(data: &[u8]) {
    #[cfg(not(unix))]
    let data = String::from_utf8_lossy(data);
    #[cfg(not(unix))]
    let data = data.as_bytes();
    if stderr_file().and_then(|mut f| f.write_all(data)).is_err() {
        FAILED.store(true, Ordering::Relaxed);
    }
}

/// `prog: msg` を表示する (GNU の `error (0, 0, "%s", msg)`)。
pub fn error(prog: &str, msg: &[u8]) {
    let mut line = Vec::with_capacity(prog.len() + msg.len() + 3);
    line.extend_from_slice(prog.as_bytes());
    line.extend_from_slice(b": ");
    line.extend_from_slice(msg);
    line.push(b'\n');
    write_stderr(&line);
}

/// `prog: msg: <errno の説明>` を表示する (GNU の `error (0, errno, "%s", msg)`)。
pub fn error_with(prog: &str, msg: &[u8], err: &io::Error) {
    let mut msg = msg.to_vec();
    msg.extend_from_slice(b": ");
    msg.extend_from_slice(io_error_message(err).as_bytes());
    error(prog, &msg);
}

/// `prog: msg` に続けて `Try 'prog --help' ...` を表示し、`status` を返す (GNU の `usage (status)`)。
pub fn usage_error(prog: &str, msg: &str, status: i32) -> i32 {
    error(prog, msg.as_bytes());
    write_stderr(format!("Try '{prog} --help' for more information.\n").as_bytes());
    status
}
