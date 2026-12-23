//! `sum`: ファイルの 16 ビットチェックサムとブロック数を出力する (GNU coreutils 互換)。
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

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Write};

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::mapread::{for_each_chunk, Mapping};
use fsh_common::out::LineOut;
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, locale, IN_BUF_SIZE};
use fsh_common::{osstr, sum};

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
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let cmd = match parse(std::env::args_os().skip(1), posixly_correct) {
        Ok(cmd) => cmd,
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    let mut out = match fsh_common::stdout_file() {
        Ok(f) => LineOut::new(f),
        Err(e) => {
            fsh_common::report_error(PROG, io_error_message(&e));
            return 1;
        }
    };
    let ok = match cmd {
        Command::Help => {
            out.write(HELP.as_bytes());
            true
        }
        Command::Version => {
            out.write(fsh_common::version_text(PROG).as_bytes());
            true
        }
        Command::Run(sysv, files) => run(sysv, &files, &mut out, utf8),
    };
    if out.failed() {
        // GNU (close_stdout) と同じく、行ごとの書き込みで失敗していれば原因は表示しない
        // (起動時に標準出力が閉じていた場合は、fclose の失敗の EBADF を付ける)
        fsh_common::report_close_stdout_write_error(PROG);
        return 1;
    }
    if ok {
        0
    } else {
        1
    }
}

fn run(sysv: bool, files: &[OsString], out: &mut LineOut, utf8: bool) -> bool {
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
    if sysv {
        let mut s = 0u32;
        let (length, result) =
            for_each_chunk(&mut file, buf, Mapping::Allowed, &mut s, |s, data, _| {
                *s = sum::sysv_update(*s, data);
                data.len()
            });
        result.map(|()| (sum::sysv_finish(s), length))
    } else {
        // 計算が律速なので、写像しても速くならない
        let mut c = 0u16;
        let (length, result) =
            for_each_chunk(&mut file, buf, Mapping::Never, &mut c, |c, data, _| {
                *c = sum::bsd_update(*c, data);
                data.len()
            });
        result.map(|()| (c, length))
    }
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
