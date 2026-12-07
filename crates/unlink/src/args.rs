//! コマンドライン引数の解析 (GNU coreutils 9.4 の unlink.c と同じ解釈)。
//!
//! GNU は `parse_gnu_standard_options_only` で `--help` と `--version` だけを解釈し、
//! 短いオプションは持たない (`unlink -f a` は `invalid option -- 'f'`)。`getopt_long` を 1 回だけ
//! 呼ぶので、最初に現れたオプションで結果が決まる (`unlink a --help` はヘルプ)。
//! オプションが無ければ、オペランドはちょうど 1 個でなければならない。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// ファイルを削除する。
    Unlink(OsString),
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
/// `utf8` はエラーメッセージの引用符 ('…' / ‘…’) を決める。
/// エラーは `Try 'unlink --help' ...` を続けて表示するもの。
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
    let quote = |s: &OsString| locale_quote_bytes(&osstr::to_bytes(s), utf8);
    if let Some(extra) = operands.get(1) {
        return Err(UsageError(format!("extra operand {}", quote(extra))));
    }
    match operands.pop() {
        Some(file) => Ok(Command::Unlink(file)),
        None => Err(UsageError("missing operand".to_owned())),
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

    fn unlink(file: &str) -> Result<Command, UsageError> {
        Ok(Command::Unlink(file.into()))
    }

    #[test]
    fn operands() {
        assert_eq!(run(&["a"], false), unlink("a"));
        assert_eq!(run(&["--", "-a"], false), unlink("-a"));
        assert_eq!(run(&["-"], false), unlink("-"));
        assert_eq!(run(&[], false), err("missing operand"));
        assert_eq!(run(&["--"], false), err("missing operand"));
        assert_eq!(run(&["a", "b", "c"], false), err("extra operand 'b'"));
        assert_eq!(run(&["a", "--"], false), unlink("a"));
        // POSIXLY_CORRECT なら最初のオペランド以降はすべてオペランド
        assert_eq!(run(&["a", "--"], true), err("extra operand '--'"));
        assert_eq!(run(&["a", "--help"], true), err("extra operand '--help'"));
        assert_eq!(
            parse(["x", "y"].map(OsString::from), false, true),
            err("extra operand \u{2018}y\u{2019}")
        );
    }

    #[test]
    fn first_option_wins() {
        assert_eq!(run(&["--he"], false), Ok(Command::Help));
        assert_eq!(run(&["a", "b", "--help"], false), Ok(Command::Help));
        assert_eq!(run(&["--v", "--help"], false), Ok(Command::Version));
        assert_eq!(run(&["--help", "--foo"], false), Ok(Command::Help));
        assert_eq!(
            run(&["--foo", "--help"], false),
            err("unrecognized option '--foo'")
        );
        assert_eq!(run(&["-f", "a"], false), err("invalid option -- 'f'"));
        assert_eq!(
            run(&["--version=x"], false),
            err("option '--version' doesn't allow an argument")
        );
    }
}
