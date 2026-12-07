//! コマンドライン引数の解析 (GNU coreutils 9.4 の nice.c と同じ解釈)。
//!
//! GNU は引数を 1 つずつ見て、次のように解釈する。
//!
//! - `-` に数字が続く要素 (`-5`)、`--`・`-+` に数字が続く要素 (`--5`・`-+5`) は古い形式の
//!   調整値で、先頭の `-` を除いた残り (`5`・`-5`・`+5`) を調整値にする。数字の後ろは
//!   ここでは確かめない (`-1x` は後で `invalid adjustment '1x'` になる)。
//! - それ以外は `getopt_long` (短いオプション `"+n:"`) を 1 回だけ呼んでオプションを 1 つ読む。
//!   オペランドに当たったら (`POSIXLY_CORRECT` に関わらず) そこから後ろがコマンドになる。
//!
//! 調整値は最後に指定したものが使われる。値の検査は解析を終えた後に行うので、
//! `nice -n x --help` はヘルプを表示する。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// 調整値 (指定されていれば文字列のまま) とコマンド (空なら現在の nice 値を出力する)。
    Run {
        adjustment: Option<OsString>,
        command: Vec<OsString>,
    },
    Help,
    Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Adjustment,
    Help,
    Version,
}

const SHORT_OPTS: [ShortOpt<Opt>; 1] = [ShortOpt {
    ch: b'n',
    has_arg: HasArg::Required,
    id: Opt::Adjustment,
}];

const LONG_OPTS: [LongOpt<Opt>; 3] = [
    LongOpt {
        name: "adjustment",
        has_arg: HasArg::Required,
        id: Opt::Adjustment,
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

/// 古い形式の調整値 (`-5`・`--5`・`-+5`) なら、先頭の `-` を除いた残りを返す。
///
/// GNU の `s[0] == '-' && ISDIGIT (s[1 + (s[1] == '-' || s[1] == '+')])`。
fn obsolete_adjustment(arg: &[u8]) -> Option<&[u8]> {
    let rest = arg.strip_prefix(b"-")?;
    let skip = usize::from(matches!(rest.first(), Some(b'-' | b'+')));
    rest.get(skip)
        .is_some_and(u8::is_ascii_digit)
        .then_some(rest)
}

/// 引数 (プログラム名を除く) を解析する。エラーは `Try 'nice --help' ...` を続けて表示するもの。
pub fn parse(args: Vec<OsString>) -> Result<Command, UsageError> {
    let mut adjustment = None;
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        let bytes = osstr::to_bytes(arg);
        if let Some(value) = obsolete_adjustment(&bytes) {
            adjustment = Some(osstr::from_bytes(value));
            i += 1;
            continue;
        }
        if *bytes == *b"--" {
            i += 1;
            break;
        }
        // getopt_long が 1 回で読むのは、この要素と (引数を別に取る場合の) 次の要素だけ
        let end = args.len().min(i + 2);
        let mut parser = Parser::new(args[i..end].iter().cloned(), &SHORT_OPTS, &LONG_OPTS, true);
        match parser.next() {
            None | Some(Ok(Arg::Operand(_))) => break,
            Some(Err(e)) => return Err(e),
            Some(Ok(Arg::Opt(Opt::Help, _))) => return Ok(Command::Help),
            Some(Ok(Arg::Opt(Opt::Version, _))) => return Ok(Command::Version),
            Some(Ok(Arg::Opt(Opt::Adjustment, value))) => {
                // 引数を次の要素から取ったのは `-n` と、`=` の無い `--adjustment` (の省略形) だけ
                let separate =
                    *bytes == *b"-n" || (bytes.starts_with(b"--") && !bytes.contains(&b'='));
                adjustment = value;
                i += if separate { 2 } else { 1 };
            }
        }
    }
    Ok(Command::Run {
        adjustment,
        command: args.into_iter().skip(i).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from).collect())
    }

    fn cmd(adjustment: Option<&str>, command: &[&str]) -> Result<Command, UsageError> {
        Ok(Command::Run {
            adjustment: adjustment.map(OsString::from),
            command: command.iter().map(OsString::from).collect(),
        })
    }

    fn err(msg: &str) -> Result<Command, UsageError> {
        Err(UsageError(msg.into()))
    }

    #[test]
    fn options() {
        assert_eq!(run(&[]), cmd(None, &[]));
        assert_eq!(run(&["-n", "5", "ls", "-l"]), cmd(Some("5"), &["ls", "-l"]));
        assert_eq!(run(&["-n5", "ls"]), cmd(Some("5"), &["ls"]));
        assert_eq!(run(&["-n", "-5", "ls"]), cmd(Some("-5"), &["ls"]));
        assert_eq!(run(&["--adj", "3", "ls"]), cmd(Some("3"), &["ls"]));
        assert_eq!(run(&["--adjustment=", "ls"]), cmd(Some(""), &["ls"]));
        assert_eq!(run(&["--a=x"]), cmd(Some("x"), &[]));
        assert_eq!(run(&["-n", "--", "ls"]), cmd(Some("--"), &["ls"]));
        // 最後の指定が使われる
        assert_eq!(run(&["-5", "-n", "3", "ls"]), cmd(Some("3"), &["ls"]));
        // コマンドの後ろのオプションはコマンドの引数
        assert_eq!(run(&["ls", "-n", "3"]), cmd(None, &["ls", "-n", "3"]));
        assert_eq!(run(&["--", "-5"]), cmd(None, &["-5"]));
        assert_eq!(run(&["-", "5"]), cmd(None, &["-", "5"]));
        assert_eq!(run(&["-n", "x", "--help"]), Ok(Command::Help));
        assert_eq!(run(&["--vers", "ls"]), Ok(Command::Version));
    }

    #[test]
    fn obsolete_form() {
        assert_eq!(run(&["-5", "ls"]), cmd(Some("5"), &["ls"]));
        assert_eq!(run(&["--5", "ls"]), cmd(Some("-5"), &["ls"]));
        assert_eq!(run(&["-+5", "ls"]), cmd(Some("+5"), &["ls"]));
        assert_eq!(run(&["-1x"]), cmd(Some("1x"), &[]));
        assert_eq!(run(&["-12", "-3", "ls"]), cmd(Some("3"), &["ls"]));
        // `-n` の後ろの数字の要素は -n の引数
        assert_eq!(run(&["-n", "-12", "ls"]), cmd(Some("-12"), &["ls"]));
        assert_eq!(run(&["-+", "ls"]), err("invalid option -- '+'"));
    }

    #[test]
    fn errors() {
        assert_eq!(run(&["-n"]), err("option requires an argument -- 'n'"));
        assert_eq!(
            run(&["--adj"]),
            err("option '--adjustment' requires an argument")
        );
        assert_eq!(run(&["-x"]), err("invalid option -- 'x'"));
        assert_eq!(
            run(&["--hel=3"]),
            err("option '--help' doesn't allow an argument")
        );
        assert_eq!(run(&["--foo"]), err("unrecognized option '--foo'"));
    }
}
