//! コマンドライン引数の解析 (GNU coreutils 9.4 の logname.c と同じ解釈)。
//!
//! GNU は `parse_gnu_standard_options_only` で `--help` と `--version` だけを解釈し、
//! 短いオプションは持たない (`logname -x` は `invalid option -- 'x'`)。`getopt_long` を 1 回だけ
//! 呼ぶので、最初に現れたオプションで結果が決まる (`logname a --help` はヘルプ)。
//! オプションが無ければ、最初のオペランドを `extra operand` として報告する。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run,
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
/// `posixly_correct` が真なら最初のオペランド以降をオペランドとして扱う。
/// `utf8` は `extra operand` の引用符 ('…' / ‘…’) を決める。
/// エラーは `Try '... --help' ...` を続けて表示するもの。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let shorts: &[ShortOpt<Opt>] = &[];
    let mut first_operand = None;
    for arg in Parser::new(args, shorts, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(s) => {
                first_operand.get_or_insert(s);
            }
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    match first_operand {
        Some(extra) => Err(UsageError(format!(
            "extra operand {}",
            locale_quote_bytes(&osstr::to_bytes(&extra), utf8)
        ))),
        None => Ok(Command::Run),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str], posixly_correct: bool) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), posixly_correct, false)
    }

    fn err(msg: &str) -> Result<Command, UsageError> {
        Err(UsageError(msg.into()))
    }

    #[test]
    fn no_arguments() {
        assert_eq!(run(&[], false), Ok(Command::Run));
        assert_eq!(run(&["--"], false), Ok(Command::Run));
    }

    #[test]
    fn first_option_wins() {
        assert_eq!(run(&["--he"], false), Ok(Command::Help));
        assert_eq!(run(&["a", "--help"], false), Ok(Command::Help));
        assert_eq!(run(&["--v", "--help"], false), Ok(Command::Version));
        assert_eq!(run(&["--help", "--foo"], false), Ok(Command::Help));
        assert_eq!(
            run(&["--foo", "--help"], false),
            err("unrecognized option '--foo'")
        );
        assert_eq!(run(&["-h"], false), err("invalid option -- 'h'"));
        assert_eq!(
            run(&["--help=x"], false),
            err("option '--help' doesn't allow an argument")
        );
    }

    #[test]
    fn extra_operand() {
        assert_eq!(run(&["a", "b"], false), err("extra operand 'a'"));
        assert_eq!(run(&["--", "--help"], false), err("extra operand '--help'"));
        assert_eq!(run(&["a", "--", "b"], false), err("extra operand 'a'"));
        assert_eq!(run(&["-"], false), err("extra operand '-'"));
        // POSIXLY_CORRECT なら最初のオペランドで解析を止める
        assert_eq!(run(&["a", "--help"], true), err("extra operand 'a'"));
        assert_eq!(
            parse([OsString::from("x")], false, true),
            err("extra operand \u{2018}x\u{2019}")
        );
    }
}
