//! `comm`: ソート済みの 2 つのファイルを行ごとに比較する (GNU coreutils 互換)。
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
mod comm;

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufWriter, Write};

use args::{ArgError, Command, Env, Options};
use comm::{Comm, Config, Error};
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, OUT_BUF_SIZE};

pub(crate) const PROG: &str = "comm";

const HELP: &str = "\
Usage: comm [OPTION]... FILE1 FILE2
Compare sorted files FILE1 and FILE2 line by line.

When FILE1 or FILE2 (not both) is -, read standard input.

With no options, produce three-column output.  Column one contains
lines unique to FILE1, column two contains lines unique to FILE2,
and column three contains lines common to both files.

  -1                      suppress column 1 (lines unique to FILE1)
  -2                      suppress column 2 (lines unique to FILE2)
  -3                      suppress column 3 (lines that appear in both files)

      --check-order       check that the input is correctly sorted, even
                            if all input lines are pairable
      --nocheck-order     do not check that the input is correctly sorted
      --output-delimiter=STR  separate columns with STR
      --total             output a summary
  -z, --zero-terminated   line delimiter is NUL, not newline
      --help        display this help and exit
      --version     output version information and exit

Note, comparisons honor the rules specified by 'LC_COLLATE'.

Examples:
  comm -12 file1 file2  Print only lines present in both file1 and file2.
  comm -3 file1 file2  Print lines in file1 not in file2, and vice versa.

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
    let env = Env {
        posixly_correct: std::env::var_os("POSIXLY_CORRECT").is_some(),
        utf8,
    };
    let cmd = match args::parse(std::env::args_os().skip(1), env) {
        Ok(cmd) => cmd,
        Err(ArgError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
        Err(ArgError::Fatal(msg)) => {
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };
    let result = match cmd {
        Command::Help => write_stdout(HELP.as_bytes()),
        Command::Version => write_stdout(fsh_common::version_text(PROG).as_bytes()),
        Command::Run(opts) => return run(opts, utf8),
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

/// GNU の `error (EXIT_FAILURE, errno, "%s", quotef (name))` の文面。
fn file_error(name: &OsStr, msg: &str, utf8: bool) -> String {
    format!("{}: {msg}", shell_quote_os(name, Style::IfNeeded, utf8))
}

/// 入力を開く。Windows ではディレクトリを開くとアクセス拒否になるため、
/// Unix (開けるが読むと EISDIR) と同じ文面にする。
fn open_input(name: &OsStr, utf8: bool) -> Result<File, String> {
    match fsh_common::open_input(name) {
        Ok(Some(f)) => Ok(f),
        Ok(None) => Err(file_error(
            name,
            &io_error_message(&fsh_common::is_a_directory()),
            utf8,
        )),
        Err(e) => Err(file_error(name, &io_error_message(&e), utf8)),
    }
}

fn is_interactive(file: &File) -> bool {
    !matches!(fsh_common::regular_file_metadata(file), Ok(Some(_)))
}

/// 出力を書き出してからエラーを表示し、終了コード 1 を返す (GNU の `error`)。
///
/// 書き出せなかった場合は、GNU (終了時の `close_stdout`) と同じく続けて
/// `write error` を表示する (理由は起動時に標準出力が閉じていた場合だけ付ける)。
fn fail<W: Write>(comm: &mut Comm<File, W>, msg: impl std::fmt::Display) -> i32 {
    let flushed = comm.flush();
    if flushed.as_ref().is_err_and(is_broken_pipe) {
        return 0;
    }
    fsh_common::report_error(PROG, msg);
    if flushed.is_err() {
        fsh_common::report_close_stdout_write_error(PROG);
    }
    1
}

/// コマンド本体 (GNU の `compare_files`)。
fn run(opts: Options, utf8: bool) -> i32 {
    let output = match fsh_common::stdout_file() {
        Ok(f) => f,
        Err(e) => return write_failure(&e),
    };
    let out = BufWriter::with_capacity(OUT_BUF_SIZE, output);
    let cfg = Config {
        only_file_1: opts.only_file_1,
        only_file_2: opts.only_file_2,
        both: opts.both,
        check_order: opts.check_order,
        col_sep: opts.col_sep.clone(),
        delim: opts.delim,
    };
    let mut comm = Comm::new(cfg, out);
    let both_stdin = is_dash(&opts.files[0]) && is_dash(&opts.files[1]);

    // GNU と同じく、FILE1 の最初の行を読んでから FILE2 を開く
    for (i, name) in opts.files.iter().enumerate() {
        let started = if i == 1 && both_stdin {
            comm.share()
        } else {
            let file = match open_input(name, utf8) {
                Ok(f) => f,
                Err(msg) => return fail(&mut comm, msg),
            };
            let interactive = is_interactive(&file);
            comm.open(i, file, interactive)
        };
        if let Err(e) = started {
            return report(&mut comm, &opts, e, utf8);
        }
    }

    let summary = match comm.run() {
        Ok(s) => s,
        Err(e) => return report(&mut comm, &opts, e, utf8),
    };

    // GNU は標準入力を 2 回 fclose するため、2 回目が EBADF になる
    if both_stdin {
        return fail(
            &mut comm,
            file_error(&opts.files[1], "Bad file descriptor", utf8),
        );
    }

    if opts.total {
        let [a, b, c] = summary.totals;
        let sep = &opts.col_sep;
        let mut line = Vec::with_capacity(64);
        for n in [a, b, c] {
            line.extend_from_slice(n.to_string().as_bytes());
            line.extend_from_slice(sep);
        }
        line.extend_from_slice(b"total");
        line.push(opts.delim);
        if let Err(e) = comm.output().write_all(&line) {
            return write_failure(&e);
        }
    }
    if summary.disorder {
        return fail(&mut comm, "input is not in sorted order");
    }
    if let Err(e) = comm.flush() {
        return write_failure(&e);
    }
    0
}

/// 処理中のエラーを表示する。
fn report<W: Write>(comm: &mut Comm<File, W>, opts: &Options, e: Error, utf8: bool) -> i32 {
    match e {
        Error::Write(e) => write_failure(&e),
        Error::Read(i, e) => fail(
            comm,
            file_error(&opts.files[i], &io_error_message(&e), utf8),
        ),
        Error::NoMemory => fail(comm, "memory exhausted"),
        Error::Disorder(i) => fail(comm, format_args!("file {} is not in sorted order", i + 1)),
    }
}
