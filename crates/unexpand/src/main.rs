//! `unexpand`: 空白をタブに変換する (GNU coreutils 互換)。

mod args;
mod input;
mod out;
mod scan;
mod tabstops;
mod unexpand;

use std::io::{self, Write};
use std::process::ExitCode;

use args::{ArgError, Command};
use fsh_common::{io_error_message, is_broken_pipe, locale};
use input::Stop;
use out::Out;
use unexpand::Unexpander;

const PROG: &str = "unexpand";

const HELP: &str = "\
Usage: unexpand [OPTION]... [FILE]...
Convert blanks in each FILE to tabs, writing to standard output.

With no FILE, or when FILE is -, read standard input.

Mandatory arguments to long options are mandatory for short options too.
  -a, --all        convert all blanks, instead of just initial blanks
      --first-only  convert only leading sequences of blanks (overrides -a)
  -t, --tabs=N     have tabs N characters apart instead of 8 (enables -a)
  -t, --tabs=LIST  use comma separated list of tab positions.
                     The last specified position can be prefixed with '/'
                     to specify a tab size to use after the last
                     explicitly specified tab stop.  Also a prefix of '+'
                     can be used to align remaining tab stops relative to
                     the last specified tab stop instead of the first column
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
        Err(ArgError::Fatal(msgs)) => {
            for msg in msgs {
                fsh_common::report_error(PROG, msg);
            }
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
    let mut unexpander = Unexpander::new(opts.tabs, opts.all);
    match input::run(&opts.files, &mut unexpander, &mut out, utf8)
        .and_then(|ok| out.flush().map(|()| ok).map_err(Stop::Write))
    {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(Stop::Write(e)) => write_failure(&e),
        Err(Stop::Fatal(msg)) => {
            // GNU の `error (EXIT_FAILURE, ...)` と同じく、出力を書き出してから表示する
            if let Err(e) = out.flush() {
                return write_failure(&e);
            }
            fsh_common::report_error(PROG, msg);
            ExitCode::FAILURE
        }
    }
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
    // `unexpand ... | head` のように読み手が先に終了した場合は静かに終了する
    if is_broken_pipe(e) {
        return ExitCode::SUCCESS;
    }
    fsh_common::report_error(PROG, format!("write error: {}", io_error_message(e)));
    ExitCode::FAILURE
}
