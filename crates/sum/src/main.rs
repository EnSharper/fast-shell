//! `sum`: ファイルの 16 ビットチェックサムとブロック数を出力する (GNU coreutils 互換)。

mod sum;

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::process::ExitCode;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, locale, IN_BUF_SIZE};

const PROG: &str = "sum";

const HELP: &str = "\
Usage: sum [OPTION]... [FILE]...
Print or check BSD (16-bit) checksums.

With no FILE, or when FILE is -, read standard input.

  -r              use BSD sum algorithm (the default), use 1K blocks
  -s, --sysv      use System V sum algorithm, use 512 bytes blocks
      --help        display this help and exit
      --version     output version information and exit

fast-shell: <https://github.com/EnSharper/fast-shell>
";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Bsd,
    Sysv,
    Help,
    Version,
}

const SHORT_OPTS: [ShortOpt<Opt>; 2] = [
    ShortOpt {
        ch: b'r',
        has_arg: HasArg::No,
        id: Opt::Bsd,
    },
    ShortOpt {
        ch: b's',
        has_arg: HasArg::No,
        id: Opt::Sysv,
    },
];

const LONG_OPTS: [LongOpt<Opt>; 3] = [
    LongOpt {
        name: "sysv",
        has_arg: HasArg::No,
        id: Opt::Sysv,
    },
    LongOpt {
        name: "help",
        has_arg: HasArg::No,
        id: Opt::Help,
    },
    LongOpt {
        name: "version",
        has_arg: HasArg::No,
        id: Opt::Version,
    },
];

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
enum Command {
    /// (System V 形式か, ファイル)
    Run(bool, Vec<OsString>),
    Help,
    Version,
}

fn parse<I>(args: I, posixly_correct: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut sysv = false;
    let mut files = Vec::new();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(f) => files.push(f),
            Arg::Opt(Opt::Bsd, _) => sysv = false,
            Arg::Opt(Opt::Sysv, _) => sysv = true,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    Ok(Command::Run(sysv, files))
}

fn main() -> ExitCode {
    let utf8 = locale::ctype_is_utf8();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let cmd = match parse(std::env::args_os().skip(1), posixly_correct) {
        Ok(cmd) => cmd,
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return ExitCode::FAILURE;
        }
    };
    let mut out = match fsh_common::stdout_file() {
        Ok(f) => Out {
            file: f,
            failed: false,
        },
        Err(e) => {
            fsh_common::report_error(PROG, io_error_message(&e));
            return ExitCode::FAILURE;
        }
    };
    let ok = match cmd {
        Command::Help => {
            out.write(HELP.as_bytes());
            true
        }
        Command::Version => {
            out.write(format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes());
            true
        }
        Command::Run(sysv, files) => run(sysv, &files, &mut out, utf8),
    };
    if out.failed {
        // GNU (close_stdout) と同じく、行ごとの書き込みで失敗していれば原因は表示しない
        fsh_common::report_error(PROG, "write error");
        return ExitCode::FAILURE;
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// 標準出力。GNU と同じく行ごとに書き出す。
struct Out {
    file: File,
    /// 書き込みに失敗したか (EPIPE 以外)。以降は書き込まない。
    failed: bool,
}

impl Out {
    /// `data` を書く。EPIPE なら静かに終了する。その他のエラーは覚えておき、
    /// 終了時に報告する (GNU と同じく残りのファイルの処理は続ける)。
    fn write(&mut self, data: &[u8]) {
        if self.failed {
            return;
        }
        if let Err(e) = self.file.write_all(data) {
            if fsh_common::is_broken_pipe(&e) {
                std::process::exit(0);
            }
            self.failed = true;
        }
    }
}

fn run(sysv: bool, files: &[OsString], out: &mut Out, utf8: bool) -> bool {
    let stdin_only = [OsStr::new("-").to_owned()];
    let names = if files.is_empty() {
        &stdin_only[..]
    } else {
        files
    };
    let mut buf = vec![0u8; IN_BUF_SIZE];
    let mut ok = true;
    let mut line = Vec::new();
    for name in names {
        let (checksum, length) = match sum_file(name, sysv, &mut buf) {
            Ok(r) => r,
            Err(e) => {
                fsh_common::report_error(
                    PROG,
                    format!(
                        "{}: {}",
                        shell_quote_os(name, Style::IfNeeded, utf8),
                        io_error_message(&e)
                    ),
                );
                ok = false;
                continue;
            }
        };
        line.clear();
        if sysv {
            let _ = write!(line, "{checksum} {}", sum::blocks(length, 512));
        } else {
            let _ = write!(line, "{checksum:05} {:>5}", sum::blocks(length, 1024));
        }
        if !files.is_empty() {
            line.push(b' ');
            line.extend_from_slice(&osstr::to_bytes(name));
        }
        line.push(b'\n');
        out.write(&line);
    }
    ok
}

/// `name` (`-` は標準入力) の (チェックサム, バイト数) を返す。
fn sum_file(name: &OsStr, sysv: bool, buf: &mut [u8]) -> io::Result<(u16, u64)> {
    let mut file = if name == "-" {
        fsh_common::stdin_file()?
    } else {
        File::open(name)?
    };
    let mut bsd = 0u16;
    let mut sysv_sum = 0u32;
    let mut length = 0u64;
    loop {
        let n = match file.read(buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if sysv {
            sysv_sum = sum::sysv_update(sysv_sum, &buf[..n]);
        } else {
            bsd = sum::bsd_update(bsd, &buf[..n]);
        }
        length += n as u64;
    }
    let checksum = if sysv {
        sum::sysv_finish(sysv_sum)
    } else {
        bsd
    };
    Ok((checksum, length))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), false)
    }

    #[test]
    fn options() {
        assert_eq!(run(&[]), Ok(Command::Run(false, vec![])));
        assert_eq!(
            run(&["-s", "-r", "a"]),
            Ok(Command::Run(false, vec!["a".into()]))
        );
        assert_eq!(
            run(&["--sys", "a"]),
            Ok(Command::Run(true, vec!["a".into()]))
        );
        assert_eq!(run(&["--help", "-x"]), Ok(Command::Help));
        assert_eq!(
            run(&["-x"]),
            Err(UsageError("invalid option -- 'x'".to_owned()))
        );
    }
}
