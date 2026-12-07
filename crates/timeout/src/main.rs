//! `timeout`: 時間を制限してコマンドを実行する (GNU coreutils 互換)。
//!
//! 起動時間を短くするため、Rust の標準の起動処理 (`lang_start`) を省いて `#![no_main]` で
//! C の `main` を直接定義する (`true` と同じ。理由は true の README を参照)。標準の起動処理は
//! SIGPIPE を無視に変えてしまい、それが `fork`・`exec` したコマンドに引き継がれる点でも都合が悪い。

#![cfg_attr(not(test), no_main)]

// `#![no_main]` のとき std が引数を受け取れるのは、glibc の Linux (`.init_array`) と
// Apple (`_NSGetArgv`) と Windows (`GetCommandLineW`) だけ。それ以外の Unix (musl の Linux 等) では
// `args_os()` が黙って空になるため、ビルドを止める
#[cfg(all(
    unix,
    not(target_vendor = "apple"),
    not(all(target_os = "linux", target_env = "gnu"))
))]
compile_error!("#![no_main] で引数を受け取れるのは glibc の Linux・Apple・Windows だけ");

mod args;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use std::io::Write;

use args::{ArgError, Command};
use fsh_common::{io_error_message, is_broken_pipe, locale};

#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
use windows as platform;

const PROG: &str = "timeout";

/// timeout 自体のエラー (GNU の `EXIT_CANCELED`)。
const EXIT_CANCELED: i32 = 125;
/// 時間切れ (`EXIT_TIMEDOUT`)。
const EXIT_TIMEDOUT: i32 = 124;
/// コマンドが見つかったが実行できない (`EXIT_CANNOT_INVOKE`)。
const EXIT_CANNOT_INVOKE: i32 = 126;
/// コマンドが見つからない (`EXIT_ENOENT`)。
const EXIT_ENOENT: i32 = 127;

const HELP: &str = "\
Usage: timeout [OPTION] DURATION COMMAND [ARG]...
  or:  timeout [OPTION]
Start COMMAND, and kill it if still running after DURATION.

Mandatory arguments to long options are mandatory for short options too.
      --preserve-status
                 exit with the same status as COMMAND, even when the
                   command times out
      --foreground
                 when not running timeout directly from a shell prompt,
                   allow COMMAND to read from the TTY and get TTY signals;
                   in this mode, children of COMMAND will not be timed out
  -k, --kill-after=DURATION
                 also send a KILL signal if COMMAND is still running
                   this long after the initial signal was sent
  -s, --signal=SIGNAL
                 specify the signal to be sent on timeout;
                   SIGNAL may be a name like 'HUP' or a number;
                   see 'kill -l' for a list of signals
  -v, --verbose  diagnose to stderr any signal sent upon timeout
      --help        display this help and exit
      --version     output version information and exit

DURATION is a floating point number with an optional suffix:
's' for seconds (the default), 'm' for minutes, 'h' for hours or 'd' for days.
A duration of 0 disables the associated timeout.

Upon timeout, send the TERM signal to COMMAND, if no other SIGNAL specified.
The TERM signal kills any process that does not block or catch that signal.
It may be necessary to use the KILL signal, since this signal can't be caught.

Exit status:
  124  if COMMAND times out, and --preserve-status is not specified
  125  if the timeout command itself fails
  126  if COMMAND is found but cannot be invoked
  127  if COMMAND cannot be found
  137  if COMMAND (or timeout itself) is sent the KILL (9) signal (128+9)
  -    the exit status of COMMAND otherwise

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    run()
}

/// コマンド本体。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    // GNU は起動時に setlocale するため、引用符は環境のロケールで決まる
    let utf8 = locale::ctype_is_utf8();
    match args::parse(std::env::args_os().skip(1), utf8) {
        Ok(Command::Run(opts)) => platform::run(&opts, utf8),
        Ok(Command::Help) => write_stdout(HELP.as_bytes()),
        Ok(Command::Version) => {
            let v = format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION"));
            write_stdout(v.as_bytes())
        }
        Err(ArgError(msg)) => {
            if let Some(msg) = msg {
                fsh_common::report_error(PROG, msg);
            }
            let _ = writeln!(
                std::io::stderr().lock(),
                "Try '{PROG} --help' for more information."
            );
            EXIT_CANCELED
        }
    }
}

/// 標準出力に `data` を書く。GNU の close_stdout と同じく、失敗したら終了コード 125。
fn write_stdout(data: &[u8]) -> i32 {
    // コマンドを実行しないので、他のコマンドと同じく SIGPIPE を無視して EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    match fsh_common::stdout_file().and_then(|mut f| f.write_all(data)) {
        Ok(()) => 0,
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            EXIT_CANCELED
        }
    }
}

/// コマンドを起動できなかったときのメッセージ (`failed to run command 'X': 理由`) を表示し、
/// 終了コード (見つからなければ 127、それ以外は 126) を返す。
fn report_exec_failure(command: &std::ffi::OsStr, err: &std::io::Error, utf8: bool) -> i32 {
    let name = fsh_common::osstr::to_bytes(command);
    let mut msg = b"failed to run command ".to_vec();
    msg.extend_from_slice(fsh_common::quote::locale_quote_bytes(&name, utf8).as_bytes());
    msg.extend_from_slice(b": ");
    msg.extend_from_slice(io_error_message(err).as_bytes());
    fsh_common::report_error_bytes(PROG, &msg);
    if err.kind() == std::io::ErrorKind::NotFound {
        EXIT_ENOENT
    } else {
        EXIT_CANNOT_INVOKE
    }
}

/// `sending signal NAME to command 'X'` (`-v` の表示。`timeout: ` と改行を含む)。
fn verbose_message(signame: &str, command: &std::ffi::OsStr, utf8: bool) -> Vec<u8> {
    let name = fsh_common::osstr::to_bytes(command);
    let mut msg = format!("{PROG}: sending signal {signame} to command ").into_bytes();
    msg.extend_from_slice(fsh_common::quote::locale_quote_bytes(&name, utf8).as_bytes());
    msg.push(b'\n');
    msg
}
