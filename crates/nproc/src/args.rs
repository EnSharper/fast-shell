//! コマンドライン引数の解析 (GNU coreutils 9.4 の nproc.c と同じ解釈)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;
use fsh_common::xstrtol;

use crate::nproc::{Query, ULONG_MAX};

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// 数え方 (`--all` なら [`Query::All`])。
    pub query: Query,
    /// `--ignore=N` の N (最後の指定)。
    pub ignore: u64,
}

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run(Options),
    Help,
    Version,
}

/// 引数解析のエラー。
#[derive(Debug, PartialEq, Eq)]
pub enum ArgError {
    /// `Try 'nproc --help' ...` を続けて表示するもの。
    Usage(UsageError),
    /// メッセージだけを表示して終了するもの (`--ignore` の不正な値)。
    Fatal(String),
}

impl From<UsageError> for ArgError {
    fn from(e: UsageError) -> Self {
        ArgError::Usage(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    All,
    Ignore,
    Help,
    Version,
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の optstring は `""` (短いオプションは無い)。
const SHORT_OPTS: [ShortOpt<Opt>; 0] = [];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 4] = [
    long("all", HasArg::No, Opt::All),
    long("ignore", HasArg::Required, Opt::Ignore),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` は `POSIXLY_CORRECT` が設定されているか (最初のオペランド以降は
/// オプションとみなさない)。`utf8` はエラーメッセージの引用符 ('…' / ‘…’) を決める。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut query = Query::CurrentOverridable;
    let mut ignore = 0;
    let mut first_operand = None;
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(op) => {
                first_operand.get_or_insert(op);
            }
            Arg::Opt(Opt::All, _) => query = Query::All,
            Arg::Opt(Opt::Ignore, value) => {
                // GNU は値を読んだ時点で検査する (後ろの --help より先にエラーになる)
                let value = value.unwrap_or_default();
                ignore = parse_ignore(&osstr::to_bytes(&value), utf8)?;
            }
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    if let Some(op) = first_operand {
        return Err(ArgError::Usage(UsageError(format!(
            "extra operand {}",
            locale_quote_bytes(&osstr::to_bytes(&op), utf8)
        ))));
    }
    Ok(Command::Run(Options { query, ignore }))
}

/// GNU の `xdectoumax (optarg, 0, ULONG_MAX, "", _("invalid number"), 0)`。
///
/// 上限は C の `unsigned long` (LP64 の Unix は 64 ビット、Windows と 32 ビットの環境は 32 ビット)。
fn parse_ignore(s: &[u8], utf8: bool) -> Result<u64, ArgError> {
    xstrtol::xdectoumax(s, 0, ULONG_MAX, "")
        .map_err(|e| ArgError::Fatal(xstrtol::error_message("invalid number", s, e, utf8)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, ArgError> {
        parse(args.iter().map(OsString::from), false, false)
    }

    fn opts(args: &[&str]) -> (Query, u64) {
        match run(args) {
            Ok(Command::Run(o)) => (o.query, o.ignore),
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn fatal(args: &[&str]) -> String {
        match run(args) {
            Err(ArgError::Fatal(msg)) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn usage(args: &[&str]) -> String {
        match run(args) {
            Err(ArgError::Usage(UsageError(msg))) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn options() {
        assert_eq!(opts(&[]), (Query::CurrentOverridable, 0));
        assert_eq!(opts(&["--all"]), (Query::All, 0));
        assert_eq!(opts(&["--al", "--i=3"]), (Query::All, 3));
        assert_eq!(
            opts(&["--ignore", "2", "--ignore= 5"]),
            (Query::CurrentOverridable, 5)
        );
        assert_eq!(opts(&["--ignore=+7"]), (Query::CurrentOverridable, 7));
        assert_eq!(opts(&["--ignore=4294967295"]).1, 4_294_967_295);
    }

    #[test]
    fn ignore_errors() {
        assert_eq!(fatal(&["--ignore=x"]), "invalid number: 'x'");
        assert_eq!(fatal(&["--ignore="]), "invalid number: ''");
        assert_eq!(fatal(&["--ignore=-1"]), "invalid number: '-1'");
        assert_eq!(fatal(&["--ignore=1k"]), "invalid number: '1k'");
        assert_eq!(
            fatal(&["--ignore=99999999999999999999"]),
            "invalid number: '99999999999999999999': Value too large for defined data type"
        );
        // 値の誤りは読んだ時点で報告する
        assert_eq!(fatal(&["--ignore=x", "--help"]), "invalid number: 'x'");
        assert_eq!(run(&["--help", "--ignore=x"]), Ok(Command::Help));
        assert_eq!(fatal(&["a", "--ignore=x"]), "invalid number: 'x'");
    }

    #[cfg(all(unix, target_pointer_width = "64"))]
    #[test]
    fn ignore_max_lp64() {
        assert_eq!(opts(&["--ignore=18446744073709551615"]).1, u64::MAX);
    }

    #[cfg(any(windows, target_pointer_width = "32"))]
    #[test]
    fn ignore_max_32bit_long() {
        assert_eq!(
            fatal(&["--ignore=4294967296"]),
            "invalid number: '4294967296': Value too large for defined data type"
        );
    }

    #[test]
    fn usage_errors() {
        assert_eq!(usage(&["a", "b"]), "extra operand 'a'");
        assert_eq!(
            usage(&["--ignore"]),
            "option '--ignore' requires an argument"
        );
        assert_eq!(usage(&["-x"]), "invalid option -- 'x'");
        assert_eq!(
            usage(&["--all=1"]),
            "option '--all' doesn't allow an argument"
        );
        assert_eq!(run(&["a", "--help"]), Ok(Command::Help));
        assert_eq!(usage(&["--", "--help"]), "extra operand '--help'");
        match parse(["a"].iter().map(OsString::from), false, true) {
            Err(ArgError::Usage(UsageError(msg))) => assert_eq!(msg, "extra operand ‘a’"),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn posixly_correct() {
        let r = parse(["a", "--help"].iter().map(OsString::from), true, false);
        assert_eq!(
            r,
            Err(ArgError::Usage(UsageError("extra operand 'a'".into())))
        );
    }
}
