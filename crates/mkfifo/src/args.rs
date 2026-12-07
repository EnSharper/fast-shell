//! コマンドライン引数の解析 (GNU coreutils 9.4 の mkfifo.c と同じ解釈)。
//!
//! 短いオプションは `-m MODE`・`-Z`、長いオプションは `--context[=CTX]`・`--mode=MODE`・
//! `--help`・`--version`。オプションは先頭から順に処理し、`--context=CTX` の警告は解析の途中で
//! 表示する (GNU と同じく、後ろのオプションのエラーより先に出る)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// FIFO を作る。`mode` は最後に指定された `-m` の値。
    Run {
        mode: Option<OsString>,
        names: Vec<OsString>,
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
/// エラーは `Try 'mkfifo --help' ...` を続けて表示するもの。
pub fn parse<I>(
    args: I,
    posixly_correct: bool,
    mut warn: impl FnMut(&str),
) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut mode = None;
    let mut names = Vec::new();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(s) => names.push(s),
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
    if names.is_empty() {
        return Err(UsageError("missing operand".to_owned()));
    }
    Ok(Command::Run { mode, names })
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

    fn ok(mode: Option<&str>, names: &[&str]) -> Result<Command, UsageError> {
        Ok(Command::Run {
            mode: mode.map(OsString::from),
            names: names.iter().map(OsString::from).collect(),
        })
    }

    fn err(msg: &str) -> Result<Command, UsageError> {
        Err(UsageError(msg.into()))
    }

    #[test]
    fn options() {
        assert_eq!(run(&["a", "b"], false), (ok(None, &["a", "b"]), 0));
        assert_eq!(
            run(&["-m", "644", "a"], false),
            (ok(Some("644"), &["a"]), 0)
        );
        assert_eq!(
            run(&["a", "-m1", "--mode=2"], false),
            (ok(Some("2"), &["a"]), 0)
        );
        assert_eq!(run(&["--mo", "x", "a"], false), (ok(Some("x"), &["a"]), 0));
        assert_eq!(run(&["-Zm", "1", "a"], false), (ok(Some("1"), &["a"]), 0));
        assert_eq!(run(&["--context", "a"], false), (ok(None, &["a"]), 0));
        assert_eq!(run(&["--context=x", "a"], false), (ok(None, &["a"]), 1));
        assert_eq!(run(&["--co=", "a"], false), (ok(None, &["a"]), 1));
        assert_eq!(
            run(&["a", "-m", "1"], true),
            (ok(None, &["a", "-m", "1"]), 0)
        );
    }

    #[test]
    fn errors() {
        assert_eq!(run(&[], false), (err("missing operand"), 0));
        assert_eq!(run(&["-m", "1"], false), (err("missing operand"), 0));
        assert_eq!(
            run(&["a", "-m"], false),
            (err("option requires an argument -- 'm'"), 0)
        );
        assert_eq!(
            run(&["--context=x", "-x"], false),
            (err("invalid option -- 'x'"), 1)
        );
        assert_eq!(run(&["--help", "-x"], false), (Ok(Command::Help), 0));
        assert_eq!(run(&["--vers"], false), (Ok(Command::Version), 0));
    }
}
