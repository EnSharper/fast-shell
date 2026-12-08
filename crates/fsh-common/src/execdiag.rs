//! `exec` でコマンドに置き換わるコマンド (nice・nohup・runcon・stdbuf・chroot・env) の、標準エラーへの
//! メッセージの表示と、その書き込みの失敗の記録。
//!
//! GNU は `error ()` の書き込みに失敗すると `stderr` のエラー表示 (`ferror`) が立ち、終了時の
//! `close_stdout` (標準エラーも `close_stream` で閉じる) が終了コードを `exit_failure` に変える
//! ([`exit_status`])。`std::io::stderr()` は `EBADF` を握りつぶすため、ここでは fd 2 の複製に直接
//! 書いて失敗を記録する。
//!
//! `exec` の前に `ferror (stderr)` を確かめるか ([`failed`]) はコマンドごとに違うので、呼び出し側で
//! 決める (GNU 9.4)。
//!
//! | コマンド | `exec` の前の `ferror (stderr)` |
//! |---|---|
//! | nohup | 確かめる (失敗していれば `exit_internal_failure`) |
//! | nice | 権限の不足で nice 値を変えられなかった警告の後だけ確かめる |
//! | runcon・stdbuf・chroot | 確かめない (`exec` に失敗したときに [`exit_status`] で反映する) |
//!
//! `exec` に失敗した後は、どのコマンドも `exec` の失敗のメッセージを出して終了するので、終了時に
//! [`exit_status`] が書き込みの失敗を反映する。env は GNU の `devmsg` (`-v` の出力) も含め、
//! 標準エラーへのすべての書き込みをここで行う ([`write_stderr`]・[`Stderr`])。
//!
//! ## `--help`・`--version` の EPIPE
//!
//! GNU 9.4 は SIGPIPE を既定の処理のまま書くので、`cmd --help | true` の読み手が先に終了すると
//! どのコマンドも SIGPIPE で終了する (終了コード 141)。fast-shell では、[`write_help`] の前に
//! SIGPIPE を無視するかどうかがコマンドごとに違う (`exec` したコマンドに無視の設定を引き継がない
//! よう、起動時には無視しない)。
//!
//! | コマンド | `--help` の EPIPE |
//! |---|---|
//! | nice・runcon・env | SIGPIPE を無視しないので、GNU と同じく 141 |
//! | nohup・stdbuf・chroot・timeout | 書く前に SIGPIPE を無視するので、EPIPE を静かに扱って 0 |

use std::fs::File;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::exec::exec_status;
use crate::{io_error_message, is_broken_pipe};

/// 標準エラーへの書き込みに失敗したか (GNU の `ferror (stderr)`)。
static FAILED: AtomicBool = AtomicBool::new(false);

/// これまでに標準エラーへの書き込みに失敗したか (GNU の `ferror (stderr)`)。
pub fn failed() -> bool {
    FAILED.load(Ordering::Relaxed)
}

/// 終了コード (GNU の `close_stdout` の標準エラーの確認)。
///
/// 標準エラーへの書き込みに失敗していたら `failure`、そうでなければ `status`。
/// C の `main` の最後で、コマンド本体の終了コードに対して使う。
pub fn exit_status(status: i32, failure: i32) -> i32 {
    if failed() {
        failure
    } else {
        status
    }
}

/// 標準エラーの複製を作る (書き込みの失敗を `std::io::Stderr` に握りつぶさせないため)。
fn stderr_file() -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        Ok(File::from(io::stderr().as_fd().try_clone_to_owned()?))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle;
        Ok(File::from(io::stderr().as_handle().try_clone_to_owned()?))
    }
}

/// `write` で `data` を書き、失敗したら `failed` に記録する。
///
/// Windows のコンソールは非 UTF-8 のバイト列を書けないため、Unix 以外では不正な部分を U+FFFD に
/// 置き換える。
fn write_recording(data: &[u8], write: impl FnOnce(&[u8]) -> io::Result<()>, failed: &AtomicBool) {
    #[cfg(not(unix))]
    let data = String::from_utf8_lossy(data);
    #[cfg(not(unix))]
    let data = data.as_bytes();
    if write(data).is_err() {
        failed.store(true, Ordering::Relaxed);
    }
}

/// `data` を 1 回の書き込みで標準エラーにそのまま書く。失敗したら記録する ([`failed`])。
///
/// `prog: ` を付けない出力 (env の `-v` の出力など) に使う。
pub fn write_stderr(data: &[u8]) {
    write_recording(
        data,
        |data| stderr_file().and_then(|mut f| f.write_all(data)),
        &FAILED,
    );
}

/// `prog: msg` と改行。
fn error_line(prog: &str, msg: &[u8]) -> Vec<u8> {
    let mut line = Vec::with_capacity(prog.len() + msg.len() + 3);
    line.extend_from_slice(prog.as_bytes());
    line.extend_from_slice(b": ");
    line.extend_from_slice(msg);
    line.push(b'\n');
    line
}

/// `msg: <errno の説明>`。
fn with_errno(msg: &[u8], err: &io::Error) -> Vec<u8> {
    let mut msg = msg.to_vec();
    msg.extend_from_slice(b": ");
    msg.extend_from_slice(io_error_message(err).as_bytes());
    msg
}

/// `Try 'prog --help' for more information.` と改行。
fn try_help_line(prog: &str) -> String {
    format!("Try '{prog} --help' for more information.\n")
}

/// `prog: msg` を表示する (GNU の `error (0, 0, "%s", msg)`)。
pub fn error(prog: &str, msg: &[u8]) {
    write_stderr(&error_line(prog, msg));
}

/// `prog: msg: <errno の説明>` を表示する (GNU の `error (0, errno, "%s", msg)`)。
pub fn error_with(prog: &str, msg: &[u8], err: &io::Error) {
    error(prog, &with_errno(msg, err));
}

/// `prog: msg` に続けて `Try 'prog --help' ...` を表示し、`status` を返す (GNU の `usage (status)`)。
///
/// 2 行は別々に書く (GNU の `stderr` はバッファリングしないので、2 回の書き込みになる)。
pub fn usage_error(prog: &str, msg: &str, status: i32) -> i32 {
    error(prog, msg.as_bytes());
    write_stderr(try_help_line(prog).as_bytes());
    status
}

/// コマンドを実行できなかったときに `prog: msg: <errno の説明>` を表示し、終了コード
/// ([`exec_status`]。見つからなければ 127、それ以外は 126) を返す。
///
/// `msg` (`'CMD'` や `failed to run command 'CMD'`) の形はコマンドごとに違うので、呼び出し側で作る。
pub fn exec_failed(prog: &str, msg: &[u8], err: &io::Error) -> i32 {
    error_with(prog, msg, err);
    exec_status(err)
}

/// `--help`・`--version` などを標準出力に 1 回で書き、終了コードを返す
/// ([`crate::write_stdout`] で書き、失敗を GNU の `close_stdout` と同じく報告する)。
///
/// 書けたら 0。EPIPE なら静かに 0 (SIGPIPE を無視していなければ、その前にシグナルで終了する。
/// 無視するかどうかは呼び出し側で決める。モジュールのドキュメントを参照)。それ以外の失敗は
/// `prog: write error: <errno の説明>` を表示して `failure`。
pub fn write_help(prog: &str, data: &[u8], failure: i32) -> i32 {
    match crate::write_stdout(data) {
        Ok(()) => 0,
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            error_with(prog, b"write error", &e);
            failure
        }
    }
}

/// [`write_stderr`] で書く [`Write`] (書き込みの失敗は記録して、呼び出し側には成功として返す。
/// GNU の `fprintf (stderr, ...)` と同じく、失敗は終了時に [`exit_status`] で反映する)。
///
/// `write` の 1 回ごとに 1 回の書き込みにするので、`write_all` で 1 行ずつ書くこと。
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_formats() {
        assert_eq!(error_line("nice", b"msg"), b"nice: msg\n");
        assert_eq!(error_line("nice", b""), b"nice: \n");
        // バイト列はそのまま
        assert_eq!(error_line("nohup", b"'\xff'"), b"nohup: '\xff'\n");
        let e = io::Error::from(io::ErrorKind::NotFound);
        let msg = with_errno(b"'cmd'", &e);
        assert!(msg.starts_with(b"'cmd': "), "{msg:?}");
        assert!(!String::from_utf8_lossy(&msg).contains("os error"));
        #[cfg(unix)]
        assert_eq!(
            with_errno(b"'cmd'", &io::Error::from_raw_os_error(libc::ENOENT)),
            b"'cmd': No such file or directory"
        );
        assert_eq!(
            try_help_line("stdbuf"),
            "Try 'stdbuf --help' for more information.\n"
        );
    }

    #[test]
    fn records_write_failures() {
        let flag = AtomicBool::new(false);
        let mut out = Vec::new();
        write_recording(
            b"ok\n",
            |d| {
                out.extend_from_slice(d);
                Ok(())
            },
            &flag,
        );
        assert_eq!(out, b"ok\n");
        assert!(!flag.load(Ordering::Relaxed));

        write_recording(
            b"x",
            |_| Err(io::Error::from(io::ErrorKind::BrokenPipe)),
            &flag,
        );
        assert!(flag.load(Ordering::Relaxed));
        // 一度立った記録は、後の書き込みが成功しても消えない (GNU の `ferror`)
        write_recording(b"y", |_| Ok(()), &flag);
        assert!(flag.load(Ordering::Relaxed));
    }

    #[cfg(not(unix))]
    #[test]
    fn replaces_invalid_utf8_on_windows() {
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
        assert_eq!(out, "a\u{fffd}b".as_bytes());
    }

    // 注意: グローバルな `FAILED` を読む。このクレートのテストで標準エラーへ書く処理
    // (error・write_stderr・Stderr など) を呼ぶテストを足すと、並行して動くこのテストが失敗しうる
    // (書き込みの失敗の記録は records_write_failures のように、局所の AtomicBool で試すこと)。
    #[test]
    fn exit_status_without_failures() {
        // このテストのプロセスでは標準エラーへの書き込みを行わない (FAILED は立たない)
        assert!(!failed());
        assert_eq!(exit_status(3, 125), 3);
        assert_eq!(exit_status(0, 127), 0);
    }
}
