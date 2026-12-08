//! `printenv`: 環境変数の値を出力する (GNU coreutils 互換)。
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

use std::io::Write;

use args::{Command, Options};
use fsh_common::{environ, io_error_message, is_broken_pipe, osstr};

const PROG: &str = "printenv";

/// 使い方のエラーと書き込みエラーの終了コード (GNU の `PRINTENV_FAILURE`)。
const EXIT_TROUBLE: i32 = 2;

const HELP: &str = "\
Usage: printenv [OPTION]... [VARIABLE]...
Print the values of the specified environment VARIABLE(s).
If no VARIABLE is specified, print name and value pairs for them all.

  -0, --null     end each output line with NUL, not newline
      --help        display this help and exit
      --version     output version information and exit

NOTE: your shell may have its own version of printenv, which usually supersedes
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
    // GNU の initialize_exit_failure: 標準エラーへの書き込みに失敗したときの終了コード
    fsh_common::closeout::set_exit_failure(EXIT_TROUBLE);
    // 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    let (out, status) = match args::parse(std::env::args_os().skip(1)) {
        Ok(Command::Help) => (HELP.as_bytes().to_vec(), 0),
        Ok(Command::Version) => (
            format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).into_bytes(),
            0,
        ),
        Ok(Command::Run(opts)) => print_env(&opts),
        Ok(Command::TryHelp) => {
            // `-i`・`-u NAME`: GNU は getopt のメッセージ無しで usage を呼ぶ
            fsh_common::report_try_help(PROG);
            return EXIT_TROUBLE;
        }
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return EXIT_TROUBLE;
        }
    };
    // GNU の close_stdout と同じく、書き込みに失敗したら終了コード 2 (exit_failure)
    match fsh_common::stdout_file().and_then(|mut f| f.write_all(&out)) {
        Ok(()) => status,
        // 読み手が先に終了した場合は静かに終了する (SIGPIPE が無視されている場合だけ起きる)
        Err(e) if is_broken_pipe(&e) => status,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            EXIT_TROUBLE
        }
    }
}

/// 出力する内容と終了コード (指定した変数が 1 つでも無ければ 1)。
fn print_env(opts: &Options) -> (Vec<u8>, i32) {
    let mut out = Vec::new();
    if opts.names.is_empty() {
        // SAFETY: printenv は単一スレッドで環境を変更しない (渡す関数も出力用のバッファに書くだけ)。
        unsafe {
            environ::for_each_entry(|entry| {
                out.extend_from_slice(entry);
                out.push(opts.line_end);
            });
        }
        return (out, 0);
    }
    let mut matches = 0;
    for name in &opts.names {
        let name = osstr::to_bytes(name);
        // `printenv a=b` は (環境に `a=b=c` があっても) 何も出力しない
        if name.contains(&b'=') {
            continue;
        }
        // SAFETY: 同上。
        let found = unsafe {
            environ::lookup(&name, |value| {
                out.extend_from_slice(value);
                out.push(opts.line_end);
            })
        };
        matches += usize::from(found);
    }
    let status = if matches == opts.names.len() { 0 } else { 1 };
    (out, status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_with_equals_are_silent_failures() {
        let opts = Options {
            line_end: b'\n',
            names: vec!["PATH=x".into()],
        };
        assert_eq!(print_env(&opts), (Vec::new(), 1));
    }
}
