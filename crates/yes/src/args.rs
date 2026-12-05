//! コマンドライン引数の解析 (GNU coreutils 9.4 の yes.c と同じ解釈)。
//!
//! GNU は `parse_gnu_standard_options_only` で `--help` と `--version` だけを解釈し、
//! 短いオプションは持たない (`yes -n` は `invalid option -- 'n'`)。`getopt_long` を 1 回だけ
//! 呼ぶので、最初に現れたオプションで結果が決まる。区切りの `--` は最初の 1 つだけを取り除く。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// 出力する文字列 (空なら `y`)。
    Run(Vec<OsString>),
    Help,
    Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Help,
    Version,
}

const LONG_OPTS: [LongOpt<Opt>; 2] = [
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
///
/// `posixly_correct` が真なら、最初の STRING 以降をすべて STRING として扱う。
/// エラーは `Try 'yes --help' ...` を続けて表示するもの。
pub fn parse<I>(args: I, posixly_correct: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let shorts: &[ShortOpt<Opt>] = &[];
    let mut operands = Vec::new();
    for arg in Parser::new(args, shorts, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(s) => operands.push(s),
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    Ok(Command::Run(operands))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str], posixly_correct: bool) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), posixly_correct)
    }

    fn operands(args: &[&str], posixly_correct: bool) -> Vec<OsString> {
        match run(args, posixly_correct) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn operands_and_double_dash() {
        assert!(operands(&[], false).is_empty());
        assert_eq!(operands(&["a", "-", "b"], false), ["a", "-", "b"]);
        assert_eq!(operands(&["a", "--", "--help"], false), ["a", "--help"]);
        assert_eq!(operands(&["--", "--", "a"], false), ["--", "a"]);
        assert_eq!(operands(&["a", "--help"], true), ["a", "--help"]);
        assert_eq!(operands(&["a", "-x"], true), ["a", "-x"]);
    }

    #[test]
    fn options() {
        assert_eq!(run(&["a", "--he"], false), Ok(Command::Help));
        assert_eq!(run(&["--vers", "--help"], false), Ok(Command::Version));
        assert_eq!(
            run(&["a", "-x", "--help"], false),
            Err(UsageError("invalid option -- 'x'".into()))
        );
        assert_eq!(
            run(&["--foo"], false),
            Err(UsageError("unrecognized option '--foo'".into()))
        );
    }
}
