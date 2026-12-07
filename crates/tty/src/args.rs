//! コマンドライン引数の解析 (GNU coreutils 9.4 の tty.c と同じ解釈)。
//!
//! GNU の短いオプションは `"s"`。`POSIXLY_CORRECT` でなければオペランドの後ろのオプションも
//! 解釈し、オペランドが 1 つでもあれば最初のものを `extra operand` として報告する。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// `silent` が真なら何も出力せず、終了コードだけを返す。
    Run {
        silent: bool,
    },
    Help,
    Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Silent,
    Help,
    Version,
}

const fn long(name: &'static str, id: Opt) -> LongOpt<Opt> {
    LongOpt {
        name,
        has_arg: HasArg::No,
        id,
    }
}

const SHORT_OPTS: [ShortOpt<Opt>; 1] = [ShortOpt {
    ch: b's',
    has_arg: HasArg::No,
    id: Opt::Silent,
}];

/// GNU と同じ並び。
const LONG_OPTS: [LongOpt<Opt>; 4] = [
    long("silent", Opt::Silent),
    long("quiet", Opt::Silent),
    long("help", Opt::Help),
    long("version", Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `utf8` は `extra operand` の引用符 ('…' / ‘…’) を決める。
/// エラーは `Try 'tty --help' ...` を続けて表示するもの (終了コードは 2)。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut silent = false;
    let mut first_operand = None;
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(s) => {
                first_operand.get_or_insert(s);
            }
            Arg::Opt(Opt::Silent, _) => silent = true,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    match first_operand {
        Some(extra) => Err(UsageError(format!(
            "extra operand {}",
            locale_quote_bytes(&osstr::to_bytes(&extra), utf8)
        ))),
        None => Ok(Command::Run { silent }),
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
    fn options() {
        assert_eq!(run(&[], false), Ok(Command::Run { silent: false }));
        assert_eq!(run(&["--"], false), Ok(Command::Run { silent: false }));
        for s in ["-s", "--silent", "--quiet", "--si", "--q", "-ss"] {
            assert_eq!(run(&[s], false), Ok(Command::Run { silent: true }), "{s}");
        }
        assert_eq!(run(&["-s", "--help"], false), Ok(Command::Help));
        assert_eq!(run(&["--help", "-x"], false), Ok(Command::Help));
        assert_eq!(run(&["--vers"], false), Ok(Command::Version));
        assert_eq!(run(&["-x", "--help"], false), err("invalid option -- 'x'"));
        assert_eq!(run(&["-sx"], false), err("invalid option -- 'x'"));
        assert_eq!(run(&["--foo"], false), err("unrecognized option '--foo'"));
        assert_eq!(
            run(&["--quiet=1"], false),
            err("option '--quiet' doesn't allow an argument")
        );
    }

    #[test]
    fn extra_operand() {
        assert_eq!(run(&["a", "b"], false), err("extra operand 'a'"));
        assert_eq!(run(&["-s", "a"], false), err("extra operand 'a'"));
        assert_eq!(run(&["a", "--help"], false), Ok(Command::Help));
        assert_eq!(run(&["a", "--help"], true), err("extra operand 'a'"));
        assert_eq!(run(&["a", "-x"], true), err("extra operand 'a'"));
        assert_eq!(run(&["--", "-s"], false), err("extra operand '-s'"));
    }
}
