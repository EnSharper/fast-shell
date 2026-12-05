//! `cut`: 各行から選択した部分を出力する (GNU coreutils 互換)。

mod args;
mod cut;
mod list;
mod output;
mod scan;

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::process::ExitCode;

use args::{Command, Mode, Options};
use cut::{Cutter, Spec};
use fsh_common::quote::{shell_quote_os, Style};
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

fn main() -> ExitCode {
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let cmd = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(cmd) => cmd,
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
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
    let result = match cmd {
        Command::Help => {
            out.put(HELP.as_bytes());
            Ok(true)
        }
        Command::Version => {
            out.put(format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes());
            Ok(true)
        }
        Command::Run(opts) => run(&opts, &mut out, utf8),
    };
    // GNU の close_stdout と同じく、終了時に書き込みエラーを報告する
    let result = result.and_then(|ok| out.close().map(|()| ok));
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        // `cut ... | head` のように読み手が先に終了した場合は静かに終了する
        Err(WriteFailure::BrokenPipe) => ExitCode::SUCCESS,
        Err(WriteFailure::Error(e)) => {
            // GNU の write_error / close_stdout と同じ文面
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            ExitCode::FAILURE
        }
        Err(WriteFailure::NoErrno) => {
            fsh_common::report_error(PROG, "write error");
            ExitCode::FAILURE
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
    let opened = if name == "-" {
        fsh_common::stdin_file()
    } else {
        File::open(name)
    };
    let mut file = match opened {
        Ok(f) => f,
        // Windows ではディレクトリを開くとアクセス拒否になる。Unix (開けるが読むと EISDIR) と
        // 同じ結果にする
        Err(e)
            if cfg!(windows)
                && e.kind() == io::ErrorKind::PermissionDenied
                && fs::metadata(name).is_ok_and(|m| m.is_dir()) =>
        {
            return Ok(Err(io::Error::other("Is a directory")));
        }
        Err(e) => return Ok(Err(e)),
    };
    let result = loop {
        match file.read(buf) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                cutter.chunk(&buf[..n], out);
                out.flush();
                out.check()?;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            // GNU と同じく、読み込みエラーは入力の終わりとして処理してから報告する
            Err(e) => break Err(e),
        }
    };
    cutter.finish(out);
    Ok(result)
}
