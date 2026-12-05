//! `fold`: 長い行を指定の幅で折り返す (GNU coreutils 互換)。

mod args;
mod fold;

use std::io::{self, Write};
use std::process::ExitCode;

use args::{ArgError, Command, Options};
use fold::Outcome;
use fsh_common::out::Out;
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale};

const PROG: &str = "fold";

const HELP: &str = "\
Usage: fold [OPTION]... [FILE]...
Wrap input lines in each FILE, writing to standard output.

With no FILE, or when FILE is -, read standard input.

Mandatory arguments to long options are mandatory for short options too.
  -b, --bytes         count bytes rather than columns
  -s, --spaces        break at spaces
  -w, --width=WIDTH   use WIDTH columns instead of 80
      --help        display this help and exit
      --version     output version information and exit

fast-shell: <https://github.com/EnSharper/fast-shell>
";

fn main() -> ExitCode {
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let opts = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(Command::Run(opts)) => opts,
        Ok(Command::Help) => return write_stdout(HELP.as_bytes()),
        Ok(Command::Version) => {
            return write_stdout(
                format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes(),
            )
        }
        Err(ArgError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return ExitCode::FAILURE;
        }
        Err(ArgError::Fatal(msg)) => {
            fsh_common::report_error(PROG, msg);
            return ExitCode::FAILURE;
        }
    };
    let mut out = match fsh_common::stdout_file() {
        Ok(file) => Out::new(file),
        Err(e) => {
            fsh_common::report_error(PROG, format!("standard output: {}", io_error_message(&e)));
            return ExitCode::FAILURE;
        }
    };
    match run(&opts, &mut out, utf8).and_then(|ok| out.flush().map(|()| ok)) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => write_failure(&e),
    }
}

/// コマンド本体。全入力を正常に処理できたら `Ok(true)`。書き込みエラーは `Err`。
fn run(opts: &Options, out: &mut Out, utf8: bool) -> io::Result<bool> {
    let mut ok = true;
    for name in &opts.files {
        let e = match fold::fold_file(name, opts, out)? {
            Outcome::Ok => continue,
            Outcome::Open(e) | Outcome::Read(e) => e,
        };
        out.report_error(
            PROG,
            &format!(
                "{}: {}",
                shell_quote_os(name, Style::IfNeeded, utf8),
                io_error_message(&e)
            ),
        );
        ok = false;
    }
    Ok(ok)
}

fn write_stdout(data: &[u8]) -> ExitCode {
    let mut out = io::stdout().lock();
    match out.write_all(data).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => write_failure(&e),
    }
}

/// 書き込みエラーの終了処理 (GNU の `write_error` / `close_stdout`)。
fn write_failure(e: &io::Error) -> ExitCode {
    // `fold ... | head` のように読み手が先に終了した場合は静かに終了する
    if is_broken_pipe(e) {
        return ExitCode::SUCCESS;
    }
    fsh_common::report_error(PROG, format!("write error: {}", io_error_message(e)));
    ExitCode::FAILURE
}
