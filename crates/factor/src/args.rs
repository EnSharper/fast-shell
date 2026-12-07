//! コマンドライン引数の解析 (GNU coreutils 9.4 の factor.c と同じ解釈)。
//!
//! 短いオプションは `-h` (`--exponents`) だけ。開発用の `---debug` (長いオプション名 `-debug`)
//! も受け付ける。`--help`・`--version` は現れた時点で結果が決まる (`getopt_long` の途中で
//! `usage` を呼んで終了するため、それより前の不正なオプションはエラーになる)。
//! `-1` のような負の数はオプションとして解釈され、`invalid option -- '1'` になる。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// 実行の設定。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Config {
    /// `-h`: 重複する因数を `p^e` の形で出力する。
    pub exponents: bool,
    /// `---debug`: 使う演算の種類を標準エラーに出力する。
    pub debug: bool,
    /// 分解する数 (空なら標準入力から読む)。
    pub numbers: Vec<OsString>,
}

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run(Config),
    Help,
    Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Exponents,
    Debug,
    Help,
    Version,
}

const SHORT_OPTS: [ShortOpt<Opt>; 1] = [ShortOpt {
    ch: b'h',
    has_arg: HasArg::No,
    id: Opt::Exponents,
}];

const LONG_OPTS: [LongOpt<Opt>; 4] = [
    LongOpt {
        name: "exponents",
        has_arg: HasArg::No,
        id: Opt::Exponents,
    },
    LongOpt {
        name: "-debug",
        has_arg: HasArg::No,
        id: Opt::Debug,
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

/// 引数 (プログラム名を除く) を解析する。
pub fn parse<I>(args: I, posixly_correct: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut config = Config::default();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(s) => config.numbers.push(s),
            Arg::Opt(Opt::Exponents, _) => config.exponents = true,
            Arg::Opt(Opt::Debug, _) => config.debug = true,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    Ok(Command::Run(config))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str], posixly_correct: bool) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), posixly_correct)
    }

    fn config(exponents: bool, debug: bool, numbers: &[&str]) -> Result<Command, UsageError> {
        Ok(Command::Run(Config {
            exponents,
            debug,
            numbers: numbers.iter().map(OsString::from).collect(),
        }))
    }

    #[test]
    fn options() {
        assert_eq!(run(&[], false), config(false, false, &[]));
        assert_eq!(run(&["6", "-h"], false), config(true, false, &["6"]));
        assert_eq!(run(&["6", "-h"], true), config(false, false, &["6", "-h"]));
        assert_eq!(run(&["--exp", "6"], false), config(true, false, &["6"]));
        assert_eq!(run(&["---d", "6"], false), config(false, true, &["6"]));
        assert_eq!(run(&["--", "-h"], false), config(false, false, &["-h"]));
        assert_eq!(run(&["6", "--he"], false), Ok(Command::Help));
        assert_eq!(run(&["--vers", "--foo"], false), Ok(Command::Version));
        assert_eq!(
            run(&["-1"], false),
            Err(UsageError("invalid option -- '1'".into()))
        );
        assert_eq!(
            run(&["--foo", "--help"], false),
            Err(UsageError("unrecognized option '--foo'".into()))
        );
    }
}
