//! `fmt`: 段落を整形する (GNU coreutils 互換)。

mod args;
mod fmt;

use std::io::{self, Write};
use std::process::ExitCode;

use args::{ArgError, Command};
use fmt::{Fmt, Outcome};
use fsh_common::out::StickyOut;
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale};

const PROG: &str = "fmt";

const HELP: &str = "\
Usage: fmt [-WIDTH] [OPTION]... [FILE]...
Reformat each paragraph in the FILE(s), writing to standard output.
The option -WIDTH is an abbreviated form of --width=DIGITS.

With no FILE, or when FILE is -, read standard input.

Mandatory arguments to long options are mandatory for short options too.
  -c, --crown-margin        preserve indentation of first two lines
  -p, --prefix=STRING       reformat only lines beginning with STRING,
                              reattaching the prefix to reformatted lines
  -s, --split-only          split long lines, but do not refill
  -t, --tagged-paragraph    indentation of first line different from second
  -u, --uniform-spacing     one space between words, two after sentences
  -w, --width=WIDTH         maximum line width (default of 75 columns)
  -g, --goal=WIDTH          goal width (default of 93% of width)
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
        Ok(file) => StickyOut::new(PROG, file),
        Err(e) => {
            fsh_common::report_error(PROG, format!("standard output: {}", io_error_message(&e)));
            return ExitCode::FAILURE;
        }
    };

    let mut ok = true;
    {
        let mut fmt = Fmt::new(&opts, &mut out);
        for name in &opts.files {
            match fmt.fmt_file(name) {
                Outcome::Ok => {}
                Outcome::Open(e) => {
                    fmt.report_error(&format!(
                        "cannot open {} for reading: {}",
                        shell_quote_os(name, Style::Always, utf8),
                        io_error_message(&e)
                    ));
                    ok = false;
                }
                Outcome::Read => {
                    // GNU 9.4 はファイル名を付けずに表示する
                    fmt.report_error("read error");
                    ok = false;
                }
            }
            if fmt.write_failed() {
                break;
            }
        }
    }
    match out.finish() {
        Ok(()) if ok => ExitCode::SUCCESS,
        Ok(()) => ExitCode::FAILURE,
        Err(e) => write_failure(&e),
    }
}

fn write_stdout(data: &[u8]) -> ExitCode {
    let mut out = io::stdout().lock();
    match out.write_all(data).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => write_failure(&e),
    }
}

/// 書き込みエラーの終了処理 (GNU の `close_stdout`)。
fn write_failure(e: &io::Error) -> ExitCode {
    // `fmt ... | head` のように読み手が先に終了した場合は静かに終了する
    if is_broken_pipe(e) {
        return ExitCode::SUCCESS;
    }
    fsh_common::report_error(PROG, format!("write error: {}", io_error_message(e)));
    ExitCode::FAILURE
}
