//! `nl`: 行番号を付けて出力する (GNU coreutils 互換)。

mod args;
mod nl;
mod regex;

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::process::ExitCode;

use args::{Env, Outcome};
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, OUT_BUF_SIZE};

const PROG: &str = "nl";

const HELP: &str = "\
Usage: nl [OPTION]... [FILE]...
Write each FILE to standard output, with line numbers added.

With no FILE, or when FILE is -, read standard input.

Mandatory arguments to long options are mandatory for short options too.
  -b, --body-numbering=STYLE      use STYLE for numbering body lines
  -d, --section-delimiter=CC      use CC for logical page delimiters
  -f, --footer-numbering=STYLE    use STYLE for numbering footer lines
  -h, --header-numbering=STYLE    use STYLE for numbering header lines
  -i, --line-increment=NUMBER     line number increment at each line
  -l, --join-blank-lines=NUMBER   group of NUMBER empty lines counted as one
  -n, --number-format=FORMAT      insert line numbers according to FORMAT
  -p, --no-renumber               do not reset line numbers for each section
  -s, --number-separator=STRING   add STRING after (possible) line number
  -v, --starting-line-number=NUMBER  first line number for each section
  -w, --number-width=NUMBER       use NUMBER columns for line numbers
      --help        display this help and exit
      --version     output version information and exit

Default options are: -bt -d'\\:' -fn -hn -i1 -l1 -n'rn' -s<TAB> -v1 -w6

CC are two delimiter characters used to construct logical page delimiters;
a missing second character implies ':'.  As a GNU extension one can specify
more than two characters, and also specifying the empty string (-d '')
disables section matching.

STYLE is one of:

  a      number all lines
  t      number only nonempty lines
  n      number no lines
  pBRE   number only lines that contain a match for the basic regular
         expression, BRE

FORMAT is one of:

  ln     left justified, no leading zeros
  rn     right justified, no leading zeros
  rz     right justified, leading zeros

fast-shell: <https://github.com/EnSharper/fast-shell>
";

fn main() -> ExitCode {
    let utf8 = locale::ctype_is_utf8();
    let env = Env {
        posixly_correct: std::env::var_os("POSIXLY_CORRECT").is_some(),
        utf8,
    };
    let parsed = args::parse(std::env::args_os().skip(1), env);
    for msg in &parsed.messages {
        fsh_common::report_error_bytes(PROG, msg);
    }
    let result = match parsed.outcome {
        Outcome::Run(opts) => return run(&opts, utf8),
        Outcome::Usage => {
            let _ = writeln!(
                io::stderr().lock(),
                "Try '{PROG} --help' for more information."
            );
            return ExitCode::FAILURE;
        }
        Outcome::Fatal(msg) => {
            fsh_common::report_error_bytes(PROG, &msg);
            return ExitCode::FAILURE;
        }
        Outcome::Help => write_stdout(HELP.as_bytes()),
        Outcome::Version => {
            write_stdout(format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes())
        }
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

/// 書き込みエラーの終了処理 (GNU の `close_stdout`)。
fn write_failure(e: &io::Error) -> ExitCode {
    // `nl ... | head` のように読み手が先に終了した場合は静かに終了する
    if is_broken_pipe(e) {
        return ExitCode::SUCCESS;
    }
    fsh_common::report_error(PROG, format!("write error: {}", io_error_message(e)));
    ExitCode::FAILURE
}

/// `nl: FILE: MSG` を出す (GNU の `error (0, errno, "%s", quotef (file))`)。
fn report_file_error(name: &OsStr, e: &io::Error, utf8: bool) {
    fsh_common::report_error(
        PROG,
        format!(
            "{}: {}",
            shell_quote_os(name, Style::IfNeeded, utf8),
            file_error_message(name, e)
        ),
    );
}

/// Windows ではディレクトリを開くとアクセス拒否になるため、Unix (開けるが読むと EISDIR) と
/// 同じ文言にする。
fn file_error_message(name: &OsStr, e: &io::Error) -> String {
    if cfg!(windows)
        && e.kind() == io::ErrorKind::PermissionDenied
        && std::fs::metadata(name).is_ok_and(|m| m.is_dir())
    {
        return "Is a directory".to_owned();
    }
    io_error_message(e)
}

/// コマンド本体 (GNU の `main` の後半と `nl_file`)。
fn run(opts: &args::Options, utf8: bool) -> ExitCode {
    let stdout = match fsh_common::stdout_file() {
        Ok(f) => f,
        Err(e) => return write_failure(&e),
    };
    let mut out = BufWriter::with_capacity(OUT_BUF_SIZE, stdout);
    let mut numberer = nl::Numberer::new(opts);
    let stdin_name = [std::ffi::OsString::from("-")];
    let files: &[std::ffi::OsString] = if opts.files.is_empty() {
        &stdin_name
    } else {
        &opts.files
    };
    let mut ok = true;
    for name in files {
        match nl_file(name, &mut numberer, &mut out, utf8) {
            Ok(true) => {}
            Ok(false) => ok = false,
            Err(code) => return code,
        }
    }
    match out.flush() {
        Ok(()) if ok => ExitCode::SUCCESS,
        Ok(()) => ExitCode::FAILURE,
        Err(e) => write_failure(&e),
    }
}

/// 1 つのファイルを処理する。読み込みのエラーなら `Ok(false)`。
fn nl_file(
    name: &OsStr,
    numberer: &mut nl::Numberer<'_>,
    out: &mut BufWriter<File>,
    utf8: bool,
) -> Result<bool, ExitCode> {
    let opened = if name == "-" {
        fsh_common::stdin_file()
    } else {
        File::open(name)
    };
    let mut input = match opened {
        Ok(f) => f,
        Err(e) => {
            flush_before_error(out);
            report_file_error(name, &e, utf8);
            return Ok(false);
        }
    };
    // 通常ファイル以外 (パイプ・端末) からの入力は、読み込みを待つ前に出力を書き出す
    let interactive = !matches!(fsh_common::regular_file_metadata(&input), Ok(Some(_)));
    match numberer.process(&mut input, out, interactive) {
        Ok(()) => Ok(true),
        Err(nl::Error::Write(e)) => Err(write_failure(&e)),
        Err(nl::Error::Read(e)) => {
            flush_before_error(out);
            report_file_error(name, &e, utf8);
            Ok(false)
        }
        Err(nl::Error::Overflow) => {
            flush_before_error(out);
            fsh_common::report_error(PROG, "line number overflow");
            Err(ExitCode::FAILURE)
        }
        Err(nl::Error::RegexSearch) => {
            // GNU は errno (メモリ不足の ENOMEM。文言は glibc のもの) を付けて終了する
            flush_before_error(out);
            fsh_common::report_error(
                PROG,
                "error in regular expression search: Cannot allocate memory",
            );
            Err(ExitCode::FAILURE)
        }
    }
}

/// GNU の `error()` はメッセージの前に標準出力を書き出す。書き込みのエラーは、GNU と
/// 同じく後の書き込み (終了時の書き出し) で報告する。
fn flush_before_error(out: &mut BufWriter<File>) {
    let _ = out.flush();
}
