//! `uniq`: 隣り合う重複行を取り除く (GNU coreutils 互換)。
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
mod uniq;

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufWriter, Write};

use args::{ArgError, Command, Env, Options};
use fsh_common::pipegrow::InputPipe;
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::OutFile;
use fsh_common::{io_error_message, is_broken_pipe, locale, posixver, InFile, OUT_BUF_SIZE};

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

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    fsh_common::closeout::close_stdout_at_exit(PROG);
    // 標準の起動処理が行っていた SIGPIPE の無視を自分で行う (読み手が終了したら EPIPE で静かに終了する)
    fsh_common::signal::ignore_sigpipe();
    start()
}

/// コマンドの入口。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn start() -> i32 {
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
            return 1;
        }
        Err(ArgError::Fatal(msg)) => {
            // GNU は値を引用せずに表示する (バイト列をそのまま出す)
            fsh_common::report_error_bytes(PROG, &msg);
            return 1;
        }
    };
    let result = match cmd {
        Command::Help => write_stdout(HELP.as_bytes()),
        Command::Version => write_stdout(fsh_common::version_text(PROG).as_bytes()),
        Command::Run(opts) => return run(&opts, utf8),
    };
    match result {
        Ok(()) => 0,
        Err(e) => write_failure(&e),
    }
}

fn write_stdout(data: &[u8]) -> io::Result<()> {
    fsh_common::write_stdout(data)
}

/// 書き込みエラーの終了処理 (GNU の `write_error` / `close_stdout`)。
fn write_failure(e: &io::Error) -> i32 {
    if fsh_common::report_write_failure(PROG, e) {
        1
    } else {
        0
    }
}

fn is_dash(name: &OsStr) -> bool {
    name == "-"
}

/// 入力を開く。Windows ではディレクトリを開くとアクセス拒否になるため、
/// Unix (開けるが読むと EISDIR) と同じく読み込みエラーとして報告する。
fn open_input(name: &OsStr, utf8: bool) -> Result<InFile, String> {
    match fsh_common::open_input(name) {
        Ok(Some(f)) => Ok(f),
        Ok(None) => Err(format!(
            "error reading {}: {}",
            shell_quote_os(name, Style::Always, utf8),
            io_error_message(&fsh_common::is_a_directory())
        )),
        Err(e) => Err(format!(
            "{}: {}",
            shell_quote_os(name, Style::IfNeeded, utf8),
            io_error_message(&e)
        )),
    }
}

/// コマンド本体 (GNU の `check_file`)。
fn run(opts: &Options, utf8: bool) -> i32 {
    let input = match open_input(&opts.input, utf8) {
        Ok(f) => f,
        Err(msg) => {
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };
    let output = if is_dash(&opts.output) {
        fsh_common::stdout_file()
    } else {
        File::create(&opts.output).map(OutFile::from)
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
            return 1;
        }
    };
    if !is_dash(&opts.output) {
        fsh_common::closeout::ignore_stdout();
    }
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
    match uniq::uniq(&cfg, &mut InputPipe::new(&input), &mut out, interactive) {
        Ok(()) => {
            let written = out.into_inner().map_err(|e| e.into_error());
            match written.and_then(OutFile::close) {
                Ok(()) => 0,
                Err(e) => write_failure(&e),
            }
        }
        Err(uniq::Error::Write(e)) => write_failure(&e),
        Err(uniq::Error::Read(e)) => {
            // GNU の error() は表示の前に標準出力を書き出す
            if let Err(we) = out.flush() {
                if is_broken_pipe(&we) {
                    return 0;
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
            1
        }
    }
}
