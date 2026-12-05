//! コマンドライン引数の解析 (GNU coreutils 9.4 の tsort.c と同じ解釈)。
//!
//! GNU は `parse_gnu_standard_options_only` で `--help` と `--version` だけを解釈し、
//! 短いオプションは持たない (`tsort -x` は `invalid option -- 'x'`)。`getopt_long` を 1 回だけ
//! 呼ぶので、最初に現れたオプションで結果が決まる。オペランドは 0 個か 1 個で、2 個目以降が
//! あれば `extra operand` のエラーになる。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// 入力のファイル (`None` なら標準入力)。
    Run(Option<OsString>),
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
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱う。
/// エラーは `Try 'tsort --help' ...` を続けて表示するもの。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, UsageError>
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
    if let Some(extra) = operands.get(1) {
        return Err(UsageError(format!(
            "extra operand {}",
            locale_quote_bytes(&osstr::to_bytes(extra), utf8)
        )));
    }
    Ok(Command::Run(operands.pop()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str], posixly_correct: bool) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), posixly_correct, false)
    }

    fn file(name: &str) -> Result<Command, UsageError> {
        Ok(Command::Run(Some(name.into())))
    }

    #[test]
    fn operands() {
        assert_eq!(run(&[], false), Ok(Command::Run(None)));
        assert_eq!(run(&["a"], false), file("a"));
        assert_eq!(run(&["-"], false), file("-"));
        assert_eq!(run(&["--", "--help"], false), file("--help"));
        assert_eq!(
            run(&["a", "b", "c"], false),
            Err(UsageError("extra operand 'b'".into()))
        );
        assert_eq!(
            run(&["a", "--help"], true),
            Err(UsageError("extra operand '--help'".into()))
        );
    }

    #[test]
    fn options() {
        assert_eq!(run(&["a", "--he"], false), Ok(Command::Help));
        assert_eq!(run(&["a", "b", "--vers"], false), Ok(Command::Version));
        assert_eq!(run(&["--vers", "--foo"], false), Ok(Command::Version));
        assert_eq!(
            run(&["-x", "--help"], false),
            Err(UsageError("invalid option -- 'x'".into()))
        );
        assert_eq!(
            run(&["--foo"], false),
            Err(UsageError("unrecognized option '--foo'".into()))
        );
    }
}
