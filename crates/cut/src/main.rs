//! `cut`: 各行から選択した部分を出力する (GNU coreutils 互換)。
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
mod cut;
mod list;
mod output;

use std::ffi::OsStr;
use std::io;

use args::{Command, Mode, Options};
use cut::{Cutter, Spec};
use fsh_common::pipegrow::InputPipe;
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::safeio::safe_read;
use fsh_common::{io_error_message, locale, IN_BUF_SIZE};
use output::{Out, WriteFailure};

const PROG: &str = "cut";

const HELP: &str = "\
Usage: cut OPTION... [FILE]...
Print selected parts of lines from each FILE to standard output.

With no FILE, or when FILE is -, read standard input.

Mandatory arguments to long options are mandatory for short options too.
  -b, --bytes=LIST        select only these bytes
  -c, --characters=LIST   select only these characters
  -d, --delimiter=DELIM   use DELIM instead of TAB for field delimiter
  -f, --fields=LIST       select only these fields;  also print any line
                            that contains no delimiter character, unless
                            the -s option is specified
  -n                      (ignored)
      --complement        complement the set of selected bytes, characters
                            or fields
  -s, --only-delimited    do not print lines not containing delimiters
      --output-delimiter=STRING  use STRING as the output delimiter
                            the default is to use the input delimiter
  -z, --zero-terminated   line delimiter is NUL, not newline
      --help        display this help and exit
      --version     output version information and exit

Use one, and only one of -b, -c or -f.  Each LIST is made up of one
range, or many ranges separated by commas.  Selected input is written
in the same order that it is read, and is written exactly once.
Each range is one of:

  N     N'th byte, character or field, counted from 1
  N-    from N'th byte, character or field, to end of line
  N-M   from N'th to M'th (included) byte, character or field
  -M    from first to M'th (included) byte, character or field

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
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let cmd = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(cmd) => cmd,
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    let mut out = match fsh_common::stdout_file() {
        Ok(file) => Out::new(file),
        Err(e) => {
            fsh_common::report_error(PROG, format!("standard output: {}", io_error_message(&e)));
            return 1;
        }
    };
    let result = match cmd {
        Command::Help => {
            out.put(HELP.as_bytes());
            Ok(true)
        }
        Command::Version => {
            out.put(fsh_common::version_text(PROG).as_bytes());
            Ok(true)
        }
        Command::Run(opts) => run(&opts, &mut out, utf8),
    };
    // GNU の close_stdout と同じく、終了時に書き込みエラーを報告する
    let result = result.and_then(|ok| out.close().map(|()| ok));
    match result {
        Ok(true) => 0,
        Ok(false) => 1,
        // `cut ... | head` のように読み手が先に終了した場合は静かに終了する
        Err(WriteFailure::BrokenPipe) => 0,
        Err(WriteFailure::Error(e)) => {
            // GNU の write_error / close_stdout と同じ文面
            fsh_common::report_write_error(PROG, &e);
            1
        }
        Err(WriteFailure::NoErrno) => {
            fsh_common::report_close_stdout_write_error(PROG);
            1
        }
        Err(WriteFailure::NoMemory) => {
            fsh_common::report_error(PROG, "memory exhausted");
            1
        }
    }
}

/// コマンド本体。全入力を正常に処理できたら `Ok(true)`。
fn run(opts: &Options, out: &mut Out, utf8: bool) -> Result<bool, WriteFailure> {
    let default_delim = [opts.delim];
    let byte_mode = opts.mode == Mode::Bytes;
    let output_delim = match (&opts.output_delim, byte_mode) {
        (Some(od), _) => Some(&od[..]),
        // -b では指定されたときだけ範囲の間に区切りを出力する
        (None, true) => None,
        (None, false) => Some(&default_delim[..]),
    };
    let spec = Spec {
        ranges: &opts.ranges,
        line_delim: opts.line_delim,
        delim: opts.delim,
        output_delim,
        suppress: opts.suppress,
    };
    let mut cutter = Cutter::new(spec, byte_mode);
    let mut buf = vec![0u8; IN_BUF_SIZE];

    let stdin_only = [OsStr::new("-").to_owned()];
    let files = if opts.files.is_empty() {
        &stdin_only[..]
    } else {
        &opts.files[..]
    };
    let mut ok = true;
    for name in files {
        if let Err(e) = cut_file(name, &mut cutter, out, &mut buf)? {
            // GNU の error() と同じく、先に標準出力を書き出す
            out.flush_before_error()?;
            fsh_common::report_error(
                PROG,
                format!(
                    "{}: {}",
                    shell_quote_os(name, Style::IfNeeded, utf8),
                    io_error_message(&e)
                ),
            );
            ok = false;
        }
    }
    Ok(ok)
}

/// 1 つのファイルを処理する。開けない・読めない場合は内側の `Err`。
fn cut_file(
    name: &OsStr,
    cutter: &mut Cutter,
    out: &mut Out,
    buf: &mut [u8],
) -> Result<Result<(), io::Error>, WriteFailure> {
    let file = match fsh_common::open_input(name) {
        Ok(Some(f)) => f,
        // Windows のディレクトリ。Unix (開けるが読むと EISDIR) と同じ結果にする
        Ok(None) => return Ok(Err(fsh_common::is_a_directory())),
        Err(e) => return Ok(Err(e)),
    };
    let mut input = InputPipe::new(&file);
    let result = loop {
        match safe_read(&mut input, buf) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                cutter.chunk(&buf[..n], out);
                out.flush();
                out.check()?;
            }
            // GNU と同じく、読み込みエラーは入力の終わりとして処理してから報告する
            Err(e) => break Err(e),
        }
    };
    cutter.finish(out);
    Ok(result)
}
