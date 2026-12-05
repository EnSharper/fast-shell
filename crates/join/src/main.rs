//! `join`: 2 つのファイルの行を共通のフィールドで結合する (GNU coreutils 互換)。

mod args;
mod join;

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::process::ExitCode;

use args::{ArgError, Command, Options};
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr, OUT_BUF_SIZE};

const PROG: &str = "join";

const HELP: &str = "\
Usage: join [OPTION]... FILE1 FILE2
For each pair of input lines with identical join fields, write a line to
standard output.  The default join field is the first, delimited by blanks.

When FILE1 or FILE2 (not both) is -, read standard input.

  -a FILENUM             also print unpairable lines from file FILENUM, where
                           FILENUM is 1 or 2, corresponding to FILE1 or FILE2
  -e STRING              replace missing (empty) input fields with STRING;
                           I.e., missing fields specified with '-12jo' options
  -i, --ignore-case      ignore differences in case when comparing fields
  -j FIELD               equivalent to '-1 FIELD -2 FIELD'
  -o FORMAT              obey FORMAT while constructing output line
  -t CHAR                use CHAR as input and output field separator
  -v FILENUM             like -a FILENUM, but suppress joined output lines
  -1 FIELD               join on this FIELD of file 1
  -2 FIELD               join on this FIELD of file 2
      --check-order      check that the input is correctly sorted, even
                           if all input lines are pairable
      --nocheck-order    do not check that the input is correctly sorted
      --header           treat the first line in each file as field headers,
                           print them without trying to pair them
  -z, --zero-terminated  line delimiter is NUL, not newline
      --help        display this help and exit
      --version     output version information and exit

Unless -t CHAR is given, leading blanks separate fields and are ignored,
else fields are separated by CHAR.  Any FIELD is a field number counted
from 1.  FORMAT is one or more comma or blank separated specifications,
each being 'FILENUM.FIELD' or '0'.  Default FORMAT outputs the join field,
the remaining fields from FILE1, the remaining fields from FILE2, all
separated by CHAR.  If FORMAT is the keyword 'auto', then the first
line of each file determines the number of fields output for each line.

Important: FILE1 and FILE2 must be sorted on the join fields.
E.g., use \"sort -k 1b,1\" if 'join' has no options,
or use \"join -t ''\" if 'sort' has no options.
Note, comparisons honor the rules specified by 'LC_COLLATE'.
If the input is not sorted and some lines cannot be joined, a
warning message will be given.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

fn main() -> ExitCode {
    let utf8 = locale::ctype_is_utf8();
    let cmd = match args::parse(std::env::args_os().skip(1), utf8) {
        Ok(cmd) => cmd,
        Err(ArgError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return ExitCode::FAILURE;
        }
        Err(ArgError::Fatal(msg)) => {
            fsh_common::report_error_bytes(PROG, &msg);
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
    // `join ... | head` のように読み手が先に終了した場合は静かに終了する
    if is_broken_pipe(e) {
        return ExitCode::SUCCESS;
    }
    fsh_common::report_error(PROG, format!("write error: {}", io_error_message(e)));
    ExitCode::FAILURE
}

/// 開いた入力。Windows でディレクトリを開こうとした場合は、Unix (開けるが読むと
/// `EISDIR`) と同じく読み込みエラーとして報告するため、読み込み時に失敗させる。
enum Input {
    File(File),
    Directory,
}

impl io::Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Input::File(f) => f.read(buf),
            Input::Directory => Err(io::Error::other("Is a directory")),
        }
    }
}

fn open_input(name: &OsStr, utf8: bool) -> Result<Input, String> {
    let opened = if name == "-" {
        fsh_common::stdin_file()
    } else {
        File::open(name)
    };
    match opened {
        Ok(f) => Ok(Input::File(f)),
        Err(e)
            if cfg!(windows)
                && e.kind() == io::ErrorKind::PermissionDenied
                && std::fs::metadata(name).is_ok_and(|m| m.is_dir()) =>
        {
            Ok(Input::Directory)
        }
        Err(e) => Err(format!(
            "{}: {}",
            shell_quote_os(name, Style::IfNeeded, utf8),
            io_error_message(&e)
        )),
    }
}

/// ロケールの環境変数が C・POSIX 以外のロケールを指しているか。
fn locale_is_set() -> bool {
    const CATEGORIES: [&str; 13] = [
        "LANG",
        "LC_CTYPE",
        "LC_NUMERIC",
        "LC_TIME",
        "LC_COLLATE",
        "LC_MONETARY",
        "LC_MESSAGES",
        "LC_PAPER",
        "LC_NAME",
        "LC_ADDRESS",
        "LC_TELEPHONE",
        "LC_MEASUREMENT",
        "LC_IDENTIFICATION",
    ];
    let non_c = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(|v| v != "C" && v != "POSIX")
    };
    match non_c("LC_ALL") {
        Some(set) => set,
        None => CATEGORIES.iter().any(|c| non_c(c) == Some(true)),
    }
}

/// コマンド本体。
fn run(opts: &Options, utf8: bool) -> ExitCode {
    let mut inputs = Vec::with_capacity(2);
    for name in &opts.files {
        match open_input(name, utf8) {
            Ok(f) => inputs.push(f),
            Err(msg) => {
                fsh_common::report_error(PROG, msg);
                return ExitCode::FAILURE;
            }
        }
    }
    if opts.files.iter().all(|n| n == "-") {
        // GNU は直前の errno を付けて表示する。最後の数値の解析がフィールド番号の
        // あふれなら ERANGE、成功なら 0。数値を解析していなければ、ロケールを設定した
        // (C・POSIX 以外の) 場合に glibc がロケールのファイルを探した後の ENOENT が残っている
        let mut msg = String::from("both files cannot be standard input");
        let errno = match opts.parse_errno_range {
            // Linux/glibc の文言に固定する (Windows 等でも同じ表示にする)
            Some(true) => Some(fsh_common::xstrtol::ERANGE_MESSAGE.to_owned()),
            Some(false) => None,
            None => locale_is_set().then(|| io_error_message(&io::Error::from_raw_os_error(2))),
        };
        if let Some(errno) = errno {
            msg.push_str(": ");
            msg.push_str(&errno);
        }
        fsh_common::report_error(PROG, msg);
        return ExitCode::FAILURE;
    }
    let output = match fsh_common::stdout_file() {
        Ok(f) => f,
        Err(e) => return write_failure(&e),
    };
    let out = BufWriter::with_capacity(OUT_BUF_SIZE, output);
    let name1 = osstr::to_bytes(&opts.files[0]);
    let name2 = osstr::to_bytes(&opts.files[1]);
    let cfg = join::Config {
        print_unpairables: opts.print_unpairables,
        print_pairables: opts.print_pairables,
        empty_filler: opts.empty_filler.as_deref(),
        ignore_case: opts.ignore_case,
        join_field: opts.join_field,
        outlist: &opts.outlist,
        autoformat: opts.autoformat,
        tab: opts.tab,
        eol: opts.eol,
        check_order: opts.check_order,
        header: opts.header,
        names: [&name1, &name2],
    };
    let mut inputs = inputs.into_iter();
    let (Some(in1), Some(in2)) = (inputs.next(), inputs.next()) else {
        return ExitCode::FAILURE;
    };
    match join::join(&cfg, in1, in2, out) {
        Ok(outcome) => {
            if outcome.disorder {
                fsh_common::report_error(PROG, "input is not in sorted order");
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(join::Error::Write(e)) => write_failure(&e),
        Err(join::Error::Read(e)) => {
            fsh_common::report_error(PROG, format!("read error: {}", io_error_message(&e)));
            ExitCode::FAILURE
        }
        Err(join::Error::Disorder) => ExitCode::FAILURE,
    }
}
