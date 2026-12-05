//! `uniq`: 隣り合う重複行を取り除く (GNU coreutils 互換)。

mod args;
mod uniq;

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::process::ExitCode;

use args::{ArgError, Command, Env, Options};
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, posixver, OUT_BUF_SIZE};

const PROG: &str = "uniq";

const HELP: &str = "\
Usage: uniq [OPTION]... [INPUT [OUTPUT]]
Filter adjacent matching lines from INPUT (or standard input),
writing to OUTPUT (or standard output).

With no options, matching lines are merged to the first occurrence.

Mandatory arguments to long options are mandatory for short options too.
  -c, --count           prefix lines by the number of occurrences
  -d, --repeated        only print duplicate lines, one for each group
  -D                    print all duplicate lines
      --all-repeated[=METHOD]  like -D, but allow separating groups
                                 with an empty line;
                                 METHOD={none(default),prepend,separate}
  -f, --skip-fields=N   avoid comparing the first N fields
      --group[=METHOD]  show all items, separating groups with an empty line;
                          METHOD={separate(default),prepend,append,both}
  -i, --ignore-case     ignore differences in case when comparing
  -s, --skip-chars=N    avoid comparing the first N characters
  -u, --unique          only print unique lines
  -z, --zero-terminated     line delimiter is NUL, not newline
  -w, --check-chars=N   compare no more than N characters in lines
      --help        display this help and exit
      --version     output version information and exit

A field is a run of blanks (usually spaces and/or TABs), then non-blank
characters.  Fields are skipped before chars.

Note: 'uniq' does not detect repeated lines unless they are adjacent.
You may want to sort the input first, or use 'sort -u' without 'uniq'.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

fn main() -> ExitCode {
    let utf8 = locale::ctype_is_utf8();
    let posix_ver = posixver::posix2_version();
    let env = Env {
        posixly_correct: std::env::var_os("POSIXLY_CORRECT").is_some(),
        strict_posix2: (200112..200809).contains(&posix_ver),
        utf8,
    };
    let cmd = match args::parse(std::env::args_os().skip(1), env) {
        Ok(cmd) => cmd,
        Err(ArgError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return ExitCode::FAILURE;
        }
        Err(ArgError::Fatal(msg)) => {
            // ファイル名と同じく、値のバイト列をそのまま表示する (GNU と同じ)
            let mut line = format!("{PROG}: ").into_bytes();
            line.extend_from_slice(&msg);
            line.push(b'\n');
            let _ = io::stderr().lock().write_all(&line);
            return ExitCode::FAILURE;
        }
    };
    let result = match cmd {
        Command::Help => write_stdout(HELP.as_bytes()),
        Command::Version => {
            write_stdout(format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes())
        }
        Command::Run(opts) => return run(&opts, utf8),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => write_failure(&e),
    }
}

fn write_stdout(data: &[u8]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(data)?;
    out.flush()
}

/// 書き込みエラーの終了処理 (GNU の `write_error` / `close_stdout`)。
fn write_failure(e: &io::Error) -> ExitCode {
    // `uniq ... | head` のように読み手が先に終了した場合は静かに終了する
    if is_broken_pipe(e) {
        return ExitCode::SUCCESS;
    }
    fsh_common::report_error(PROG, format!("write error: {}", io_error_message(e)));
    ExitCode::FAILURE
}

fn is_dash(name: &OsStr) -> bool {
    name == "-"
}

/// 入力を開く。Windows ではディレクトリを開くとアクセス拒否になるため、
/// Unix (開けるが読むと EISDIR) と同じく読み込みエラーとして報告する。
fn open_input(name: &OsStr, utf8: bool) -> Result<File, String> {
    let opened = if is_dash(name) {
        fsh_common::stdin_file()
    } else {
        File::open(name)
    };
    opened.map_err(|e| {
        if cfg!(windows)
            && e.kind() == io::ErrorKind::PermissionDenied
            && std::fs::metadata(name).is_ok_and(|m| m.is_dir())
        {
            format!(
                "error reading {}: Is a directory",
                shell_quote_os(name, Style::Always, utf8)
            )
        } else {
            format!(
                "{}: {}",
                shell_quote_os(name, Style::IfNeeded, utf8),
                io_error_message(&e)
            )
        }
    })
}

/// コマンド本体 (GNU の `check_file`)。
fn run(opts: &Options, utf8: bool) -> ExitCode {
    let mut input = match open_input(&opts.input, utf8) {
        Ok(f) => f,
        Err(msg) => {
            fsh_common::report_error(PROG, msg);
            return ExitCode::FAILURE;
        }
    };
    let output = if is_dash(&opts.output) {
        fsh_common::stdout_file()
    } else {
        File::create(&opts.output)
    };
    let output = match output {
        Ok(f) => f,
        Err(e) => {
            fsh_common::report_error(
                PROG,
                format!(
                    "{}: {}",
                    shell_quote_os(&opts.output, Style::IfNeeded, utf8),
                    io_error_message(&e)
                ),
            );
            return ExitCode::FAILURE;
        }
    };
    // 通常ファイル以外 (パイプ・端末) からの入力は、読み込みを待つ前に出力を書き出す
    let interactive = !matches!(fsh_common::regular_file_metadata(&input), Ok(Some(_)));
    let mut out = BufWriter::with_capacity(OUT_BUF_SIZE, output);
    let cfg = uniq::Config {
        skip_fields: opts.skip_fields,
        skip_chars: opts.skip_chars,
        check_chars: opts.check_chars,
        ignore_case: opts.ignore_case,
        delim: opts.delim,
        count: opts.count,
        output_unique: opts.output_unique,
        output_first_repeated: opts.output_first_repeated,
        output_later_repeated: opts.output_later_repeated,
        delimit: opts.delimit,
        grouping: opts.grouping,
    };
    match uniq::uniq(&cfg, &mut input, &mut out, interactive) {
        Ok(()) => match out.flush() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => write_failure(&e),
        },
        Err(uniq::Error::Write(e)) => write_failure(&e),
        Err(uniq::Error::Read(e)) => {
            // GNU の error() は表示の前に標準出力を書き出す
            if let Err(we) = out.flush() {
                if is_broken_pipe(&we) {
                    return ExitCode::SUCCESS;
                }
            }
            fsh_common::report_error(
                PROG,
                format!(
                    "error reading {}: {}",
                    shell_quote_os(&opts.input, Style::Always, utf8),
                    io_error_message(&e)
                ),
            );
            ExitCode::FAILURE
        }
    }
}
