//! コマンドライン引数の解析 (GNU coreutils 9.4 の hostname.c と同じ解釈)。
//!
//! GNU は `parse_gnu_standard_options_only` (`scan_all` が真) で `--help` と `--version` だけを
//! 解釈し、短いオプションは持たない (`hostname -x` は `invalid option -- 'x'`)。`getopt_long` を
//! 1 回だけ呼ぶので、最初に現れたオプションで結果が決まる (`hostname a --help` はヘルプ)。
//! オプションが無ければ、オペランドが 1 つならホスト名の設定、2 つ以上なら 2 つめを
//! `extra operand` として報告する。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// ホスト名を表示する。
    Print,
    /// ホスト名を設定する。
    Set(OsString),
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
    let mut operands = Vec::new();
    for arg in Parser::new(args, shorts, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(s) => operands.push(s),
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    let mut operands = operands.into_iter();
    match (operands.next(), operands.next()) {
        (None, _) => Ok(Command::Print),
        (Some(name), None) => Ok(Command::Set(name)),
        (Some(_), Some(extra)) => Err(UsageError(format!(
            "extra operand {}",
            locale_quote_bytes(&osstr::to_bytes(&extra), utf8)
        ))),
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

    fn set(name: &str) -> Result<Command, UsageError> {
        Ok(Command::Set(name.into()))
    }

    #[test]
    fn operands() {
        assert_eq!(run(&[], false), Ok(Command::Print));
        assert_eq!(run(&["--"], false), Ok(Command::Print));
        assert_eq!(run(&["a"], false), set("a"));
        assert_eq!(run(&[""], false), set(""));
        assert_eq!(run(&["-"], false), set("-"));
        assert_eq!(run(&["--", "--help"], false), set("--help"));
    }

    #[test]
    fn first_option_wins() {
        assert_eq!(run(&["--he"], false), Ok(Command::Help));
        assert_eq!(run(&["a", "--help"], false), Ok(Command::Help));
        assert_eq!(run(&["a", "b", "--ver"], false), Ok(Command::Version));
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
        assert_eq!(run(&["a", "b", "-x"], false), err("invalid option -- 'x'"));
    }

    #[test]
    fn extra_operand() {
        assert_eq!(run(&["a", "b"], false), err("extra operand 'b'"));
        assert_eq!(run(&["a", "b", "c"], false), err("extra operand 'b'"));
        assert_eq!(run(&["a", "--", "b"], false), err("extra operand 'b'"));
        assert_eq!(run(&["--", "a", "-x"], false), err("extra operand '-x'"));
        // POSIXLY_CORRECT なら最初のオペランドで解析を止める
        assert_eq!(run(&["a", "--help"], true), err("extra operand '--help'"));
        assert_eq!(run(&["a", "-x"], true), err("extra operand '-x'"));
        assert_eq!(
            parse(["x", "y"].map(OsString::from), false, true),
            err("extra operand \u{2018}y\u{2019}")
        );
    }
}
