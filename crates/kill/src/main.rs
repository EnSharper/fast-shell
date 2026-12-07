//! `kill`: プロセスにシグナルを送る・シグナルの一覧を表示する (GNU coreutils 互換)。
//!
//! 起動時間を短くするため、Rust の標準の起動処理 (`lang_start`) を省いて `#![no_main]` で
//! C の `main` を直接定義する (`true` と同じ。理由は true の README を参照)。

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
mod signal;

use std::io::Write;

use args::{ArgError, Command};
use fsh_common::quote::locale_quote_bytes;
use fsh_common::signal::{operand2sig, sig2str, SIGNUM_BOUND};
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};

const PROG: &str = "kill";

const HELP: &str = "\
Usage: kill [-s SIGNAL | -SIGNAL] PID...
  or:  kill -l [SIGNAL]...
  or:  kill -t [SIGNAL]...
Send signals to processes, or list signals.

Mandatory arguments to long options are mandatory for short options too.
  -s, --signal=SIGNAL, -SIGNAL
                   specify the name or number of the signal to be sent
  -l, --list       list signal names, or convert signal names to/from numbers
  -t, --table      print a table of signal information
      --help        display this help and exit
      --version     output version information and exit

SIGNAL may be a signal name like 'HUP', or a signal number like '1',
or the exit status of a process terminated by a signal.
PID is an integer; if negative it identifies a process group.

NOTE: your shell may have its own version of kill, which usually supersedes
the version described here.  Please refer to your shell's documentation
for details about the options it supports.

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
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let args = std::env::args_os()
        .skip(1)
        .map(|a| osstr::to_bytes(&a).into_owned());
    let (out, status) = match args::parse(args, posixly_correct, utf8) {
        Ok(Command::Help) => (HELP.as_bytes().to_vec(), 0),
        Ok(Command::Version) => (
            format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).into_bytes(),
            0,
        ),
        Ok(Command::List { table, operands }) => list_signals(table, operands.as_deref(), utf8),
        Ok(Command::Send { signum, pids }) => return send_signals(signum, &pids, utf8),
        Err(ArgError(messages)) => {
            for msg in &messages {
                fsh_common::report_error_bytes(PROG, msg);
            }
            let _ = writeln!(
                std::io::stderr().lock(),
                "Try '{PROG} --help' for more information."
            );
            return 1;
        }
    };
    // 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    // GNU の close_stdout と同じく、書き込みに失敗したら終了コード 1
    match fsh_common::write_stdout(&out) {
        Ok(()) => status,
        Err(e) if is_broken_pipe(&e) => status,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

/// `-l`・`-t` の出力 (GNU の `list_signals`)。`operands` が `None` ならすべてのシグナル。
/// 出力と終了コードを返す (不正なシグナルはその場で標準エラーに報告し、終了コードを 1 にする)。
fn list_signals(table: bool, operands: Option<&[Vec<u8>]>, utf8: bool) -> (Vec<u8>, i32) {
    let mut out = Vec::new();
    let mut status = 0;
    let all = || (1..=SIGNUM_BOUND).filter_map(|n| sig2str(n).map(|name| (n, name)));
    // 各オペランドをシグナルにする。不正なら報告して飛ばす
    let mut each_operand = |f: &mut dyn FnMut(&[u8], i32, String)| {
        for operand in operands.unwrap_or_default() {
            match operand2sig(operand).and_then(|n| sig2str(n).map(|name| (n, name))) {
                Some((n, name)) => f(operand, n, name),
                None => {
                    fsh_common::report_error(
                        PROG,
                        format!("{}: invalid signal", locale_quote_bytes(operand, utf8)),
                    );
                    status = 1;
                }
            }
        }
    };
    if table {
        // 番号の幅 (SIGNUM_BOUND の桁数) と名前の幅 (すべての名前の最大)
        let num_width = SIGNUM_BOUND.to_string().len();
        let name_width = all().map(|(_, name)| name.len()).max().unwrap_or(0);
        let mut row = |n: i32, name: &str| {
            out.extend_from_slice(format!("{n:>num_width$} {name:<name_width$} ").as_bytes());
            out.extend_from_slice(&signal::description(n));
            out.push(b'\n');
        };
        if operands.is_some() {
            each_operand(&mut |_, n, name| row(n, &name));
        } else {
            all().for_each(|(n, name)| row(n, &name));
        }
    } else if operands.is_some() {
        each_operand(&mut |operand, n, name| {
            // 番号を渡せば名前を、名前を渡せば番号を出力する
            if operand.first().is_some_and(u8::is_ascii_digit) {
                out.extend_from_slice(name.as_bytes());
            } else {
                out.extend_from_slice(n.to_string().as_bytes());
            }
            out.push(b'\n');
        });
    } else {
        for (_, name) in all() {
            out.extend_from_slice(name.as_bytes());
            out.push(b'\n');
        }
    }
    (out, status)
}

/// シグナル `signum` を `pids` のそれぞれに送る (GNU の `send_signals`)。終了コードを返す。
fn send_signals(signum: i32, pids: &[Vec<u8>], utf8: bool) -> i32 {
    let mut status = 0;
    for arg in pids {
        // GNU は strtoimax で読み (先頭の空白と符号を許す)、pid_t (int) に収まるものだけを受け付ける
        let r = fsh_common::xstrtol::strtoimax(arg, 10);
        let pid = (!r.overflow && r.end != 0 && r.end == arg.len())
            .then(|| i32::try_from(r.value).ok())
            .flatten();
        let Some(pid) = pid else {
            fsh_common::report_error(
                PROG,
                format!("{}: invalid process id", locale_quote_bytes(arg, utf8)),
            );
            status = 1;
            continue;
        };
        if let Err(e) = signal::send(pid, signum) {
            fsh_common::report_error(
                PROG,
                format!(
                    "{}: {}",
                    locale_quote_bytes(arg, utf8),
                    io_error_message(&e)
                ),
            );
            status = 1;
        }
    }
    status
}
