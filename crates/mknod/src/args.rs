//! コマンドライン引数の解析 (GNU coreutils 9.4 の mknod.c と同じ解釈)。
//!
//! 短いオプションは `-m MODE`・`-Z`、長いオプションは `--context[=CTX]`・`--mode=MODE`・
//! `--help`・`--version`。オプションは先頭から順に処理し、`--context=CTX` の警告は解析の途中で
//! 表示する (GNU と同じく、後ろのオプションのエラーより先に出る)。
//!
//! オペランドの数の検査は、GNU と同じく `-m` のモードの検査の後で行うため、[`parse`] では行わず
//! [`check_operands`] に分けている。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// 特殊ファイルを作る。`mode` は最後に指定された `-m` の値。
    /// `operands` の数はまだ検査していない ([`check_operands`] で検査する)。
    Run {
        mode: Option<OsString>,
        operands: Vec<OsString>,
    },
    Help,
    Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Context,
    Mode,
    Help,
    Version,
}

const SHORT_OPTS: [ShortOpt<Opt>; 2] = [
    ShortOpt {
        ch: b'm',
        has_arg: HasArg::Required,
        id: Opt::Mode,
    },
    ShortOpt {
        ch: b'Z',
        has_arg: HasArg::No,
        id: Opt::Context,
    },
];

const LONG_OPTS: [LongOpt<Opt>; 4] = [
    LongOpt {
        name: "context",
        has_arg: HasArg::Optional,
        id: Opt::Context,
    },
    LongOpt {
        name: "mode",
        has_arg: HasArg::Required,
        id: Opt::Mode,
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

/// `--context=CTX` を無視するときの警告 (SELinux・SMACK が無効な場合の GNU の文面)。
pub const CONTEXT_WARNING: &str =
    "warning: ignoring --context; it requires an SELinux/SMACK-enabled kernel";

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱う。
/// 警告 (`--context=CTX`) は見つけた時点で `warn` に渡す。
/// エラーは `Try 'mknod --help' ...` を続けて表示するもの。
pub fn parse<I>(
    args: I,
    posixly_correct: bool,
    mut warn: impl FnMut(&str),
) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut mode = None;
    let mut operands = Vec::new();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(s) => operands.push(s),
            Arg::Opt(Opt::Mode, value) => mode = value,
            // SELinux・SMACK には対応しないため、GNU で両方が無効な場合と同じく
            // `-Z` は何もせず、`--context=CTX` は警告だけ表示する
            Arg::Opt(Opt::Context, value) => {
                if value.is_some() {
                    warn(CONTEXT_WARNING);
                }
            }
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    Ok(Command::Run { mode, operands })
}

/// オペランドの数を検査する (GNU と同じ判定と文面)。
///
/// オペランドが 2 つ以上あって 2 つ目 (TYPE) が `p` で始まれば 2 つ (`NAME TYPE`)、
/// そうでなければ 4 つ (`NAME TYPE MAJOR MINOR`) を求める。
/// 引用はロケールに応じた `quote` (`utf8` が真なら ‘…’)。
pub fn check_operands(operands: &[OsString], utf8: bool) -> Result<(), UsageError> {
    let quote = |s: &OsString| locale_quote_bytes(&osstr::to_bytes(s), utf8);
    let n = operands.len();
    let fifo = n >= 2 && osstr::to_bytes(&operands[1]).first() == Some(&b'p');
    let expected = if n == 0 || fifo { 2 } else { 4 };
    if n < expected {
        let Some(last) = operands.last() else {
            return Err(UsageError("missing operand".to_owned()));
        };
        let mut msg = format!("missing operand after {}", quote(last));
        if expected == 4 && n == 2 {
            msg.push_str("\nSpecial files require major and minor device numbers.");
        }
        return Err(UsageError(msg));
    }
    if expected < n {
        let mut msg = format!("extra operand {}", quote(&operands[expected]));
        if expected == 2 && n == 4 {
            msg.push_str("\nFifos do not have major and minor device numbers.");
        }
        return Err(UsageError(msg));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str], posixly_correct: bool) -> (Result<Command, UsageError>, usize) {
        let mut warnings = 0;
        let r = parse(args.iter().map(OsString::from), posixly_correct, |_| {
            warnings += 1
        });
        (r, warnings)
    }

    fn ok(mode: Option<&str>, operands: &[&str]) -> Result<Command, UsageError> {
        Ok(Command::Run {
            mode: mode.map(OsString::from),
            operands: operands.iter().map(OsString::from).collect(),
        })
    }

    fn err(msg: &str) -> Result<Command, UsageError> {
        Err(UsageError(msg.into()))
    }

    #[test]
    fn options() {
        assert_eq!(run(&["a", "p"], false), (ok(None, &["a", "p"]), 0));
        assert_eq!(run(&[], false), (ok(None, &[]), 0));
        assert_eq!(
            run(&["-m", "644", "a", "p"], false),
            (ok(Some("644"), &["a", "p"]), 0)
        );
        assert_eq!(
            run(&["a", "-m1", "p", "--mode=2"], false),
            (ok(Some("2"), &["a", "p"]), 0)
        );
        assert_eq!(run(&["-Zm", "1", "a"], false), (ok(Some("1"), &["a"]), 0));
        assert_eq!(run(&["--context", "a"], false), (ok(None, &["a"]), 0));
        assert_eq!(run(&["--context=x", "a"], false), (ok(None, &["a"]), 1));
        assert_eq!(
            run(&["a", "-m", "1"], true),
            (ok(None, &["a", "-m", "1"]), 0)
        );
        assert_eq!(
            run(&["a", "c", "--", "-1", "2"], false),
            (ok(None, &["a", "c", "-1", "2"]), 0)
        );
    }

    #[test]
    fn errors() {
        assert_eq!(
            run(&["a", "-m"], false),
            (err("option requires an argument -- 'm'"), 0)
        );
        assert_eq!(
            run(&["a", "c", "-1", "2"], false),
            (err("invalid option -- '1'"), 0)
        );
        assert_eq!(
            run(&["--context=x", "-x"], false),
            (err("invalid option -- 'x'"), 1)
        );
        assert_eq!(run(&["--help", "-x"], false), (Ok(Command::Help), 0));
        assert_eq!(run(&["--vers"], false), (Ok(Command::Version), 0));
    }

    fn check(operands: &[&str], utf8: bool) -> Result<(), UsageError> {
        let v: Vec<OsString> = operands.iter().map(OsString::from).collect();
        check_operands(&v, utf8)
    }

    #[test]
    fn operand_count() {
        assert_eq!(check(&["a", "p"], false), Ok(()));
        assert_eq!(check(&["a", "pipe"], false), Ok(()));
        assert_eq!(check(&["a", "c", "1", "2"], false), Ok(()));
        assert_eq!(check(&["a", "x", "1", "2"], false), Ok(()));
        assert_eq!(check(&["a", "", "1", "2"], false), Ok(()));
        assert_eq!(check(&[], false), Err(UsageError("missing operand".into())));
        assert_eq!(
            check(&["a"], false),
            Err(UsageError("missing operand after 'a'".into()))
        );
        assert_eq!(
            check(&["a", "c"], true),
            Err(UsageError(
                "missing operand after \u{2018}c\u{2019}\nSpecial files require major and minor device numbers.".into()
            ))
        );
        assert_eq!(
            check(&["a", "b", "1"], false),
            Err(UsageError("missing operand after '1'".into()))
        );
        assert_eq!(
            check(&["a", "p", "1"], false),
            Err(UsageError("extra operand '1'".into()))
        );
        assert_eq!(
            check(&["a", "p", "1", "2"], false),
            Err(UsageError(
                "extra operand '1'\nFifos do not have major and minor device numbers.".into()
            ))
        );
        assert_eq!(
            check(&["a", "p", "1", "2", "3"], false),
            Err(UsageError("extra operand '1'".into()))
        );
        assert_eq!(
            check(&["a", "c", "1", "2", "3"], false),
            Err(UsageError("extra operand '3'".into()))
        );
    }
}
