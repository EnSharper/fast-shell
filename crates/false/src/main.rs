//! `false`: 何もせず、失敗の終了コード (1) で終了する (GNU coreutils 互換)。
//!
//! GNU と同じく、引数が `--help` か `--version` の 1 つだけのときに限りそれを解釈し、
//! それ以外の引数はすべて無視する (省略形の `--he` 等も無視する)。
//!
//! 起動時間がすべてなので、Rust の標準の起動処理 (`lang_start`: 標準入出力の確認、
//! スタックあふれの検出の準備、SIGPIPE の無視など) を省くため `#![no_main]` で
//! C の `main` を直接定義する。標準の起動処理が無いので、閉じられた標準出力
//! (`false --version >&-`) も GNU と同じく書き込みエラーになる。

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

use std::ffi::OsStr;
use std::io::Write;

use fsh_common::{io_error_message, is_broken_pipe};

const PROG: &str = "false";

/// 終了コード。
const EXIT_STATUS: i32 = 1;

const HELP: &str = "\
Usage: false [ignored command line arguments]
  or:  false OPTION
Exit with a status code indicating failure.

      --help        display this help and exit
      --version     output version information and exit

NOTE: your shell may have its own version of false, which usually supersedes
the version described here.  Please refer to your shell's documentation
for details about the options it supports.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    // 引数が 1 つでなければ引数の文字列を取り出さずに終了する (確保も不要)
    if argc != 2 {
        return EXIT_STATUS;
    }
    match std::env::args_os().nth(1) {
        Some(arg) => run(&arg),
        None => EXIT_STATUS,
    }
}

/// 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する。
fn ignore_sigpipe() {
    #[cfg(unix)]
    // SAFETY: SIGPIPE の処理を SIG_IGN (無視) にするだけで、ハンドラは登録しない。
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
}

/// 唯一の引数 `arg` を解釈して終了コードを返す。
fn run(arg: &OsStr) -> i32 {
    let text = if arg == "--help" {
        HELP.to_owned()
    } else if arg == "--version" {
        format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    } else {
        return EXIT_STATUS;
    };
    // 書き込むときだけ設定する (引数を無視する通常の場合にシステムコールを増やさない)
    ignore_sigpipe();
    // GNU の close_stdout と同じく、書き込みに失敗したら EXIT_FAILURE (1) で終了する
    match fsh_common::stdout_file().and_then(|mut out| out.write_all(text.as_bytes())) {
        Ok(()) => EXIT_STATUS,
        // 読み手が先に終了した場合は静かに終了する (SIGPIPE が無視されている場合だけ起きる)
        Err(e) if is_broken_pipe(&e) => EXIT_STATUS,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_arguments_are_ignored() {
        for arg in ["--he", "--versio", "-h", "x", "--help=x", ""] {
            assert_eq!(run(OsStr::new(arg)), EXIT_STATUS, "{arg}");
        }
    }
}
