//! コマンドライン引数の解析 (GNU coreutils 9.4 の runcon.c と同じ解釈)。
//!
//! 短いオプションは `-c`・`-u USER`・`-r ROLE`・`-t TYPE`・`-l RANGE`。長いオプションは
//! `--role`・`--type`・`--user`・`--range`・`--compute`・`--help`・`--version`。GNU と同じく
//! (`getopt_long` の `"+..."`) 最初のオペランド以降はすべてオペランド (`CONTEXT`・`COMMAND`・
//! その引数) として扱う。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;

/// 実行の設定。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub user: Option<Vec<u8>>,
    pub role: Option<Vec<u8>>,
    pub type_: Option<Vec<u8>>,
    pub range: Option<Vec<u8>>,
    /// `-c`: 実行するファイルへの遷移のコンテキストを計算する。
    pub compute: bool,
    /// `CONTEXT`・`COMMAND`・その引数。
    pub operands: Vec<OsString>,
}

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run(Options),
    Help,
    Version,
}

/// 引数のエラー (どちらも終了コード 125)。
#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    /// `Try '... --help'` を続けて表示するもの。
    Usage(UsageError),
    /// それだけを表示するもの (`multiple roles` 等)。
    Fatal(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Role,
    Type,
    User,
    Range,
    Compute,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

/// GNU の短いオプションの文字列 `"+r:t:u:l:c"`。
const SHORT_OPTS: [ShortOpt<Opt>; 5] = [
    short(b'r', HasArg::Required, Opt::Role),
    short(b't', HasArg::Required, Opt::Type),
    short(b'u', HasArg::Required, Opt::User),
    short(b'l', HasArg::Required, Opt::Range),
    short(b'c', HasArg::No, Opt::Compute),
];

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// runcon の `long_options` と同じ順序。
const LONG_OPTS: [LongOpt<Opt>; 7] = [
    long("role", HasArg::Required, Opt::Role),
    long("type", HasArg::Required, Opt::Type),
    long("user", HasArg::Required, Opt::User),
    long("range", HasArg::Required, Opt::Range),
    long("compute", HasArg::No, Opt::Compute),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。同じ部分を 2 度指定したら、その時点でエラーにする。
pub fn parse<I>(args: I) -> Result<Command, ParseError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options::default();
    // 最初のオペランドで止める (`POSIXLY_CORRECT` と同じ扱い)
    let parser = Parser::new(args, &SHORT_OPTS, &LONG_OPTS, true);
    for arg in parser {
        let (slot, msg, value) = match arg.map_err(ParseError::Usage)? {
            Arg::Operand(s) => {
                opts.operands.push(s);
                continue;
            }
            Arg::Opt(Opt::Compute, _) => {
                opts.compute = true;
                continue;
            }
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
            Arg::Opt(Opt::Role, v) => (&mut opts.role, "multiple roles", v),
            Arg::Opt(Opt::Type, v) => (&mut opts.type_, "multiple types", v),
            Arg::Opt(Opt::User, v) => (&mut opts.user, "multiple users", v),
            Arg::Opt(Opt::Range, v) => (&mut opts.range, "multiple levelranges", v),
        };
        if slot.is_some() {
            return Err(ParseError::Fatal(msg));
        }
        *slot = Some(osstr::to_bytes(&value.expect("引数を必ず取るオプション")).into_owned());
    }
    Ok(Command::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, ParseError> {
        parse(args.iter().map(OsString::from))
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn options_and_operands() {
        let o = opts(&[
            "-c", "-u", "x", "--role=y", "-tz", "--range", "s0", "cmd", "-r", "a",
        ]);
        assert!(o.compute);
        assert_eq!(o.user.as_deref(), Some(&b"x"[..]));
        assert_eq!(o.role.as_deref(), Some(&b"y"[..]));
        assert_eq!(o.type_.as_deref(), Some(&b"z"[..]));
        assert_eq!(o.range.as_deref(), Some(&b"s0"[..]));
        // 最初のオペランド以降はすべてオペランド
        assert_eq!(o.operands, ["cmd", "-r", "a"]);
        assert_eq!(opts(&["--", "-c", "x"]).operands, ["-c", "x"]);
        assert_eq!(opts(&["ctx", "--", "x"]).operands, ["ctx", "--", "x"]);
        assert_eq!(opts(&[]), Options::default());
    }

    #[test]
    fn errors() {
        assert_eq!(
            run(&["-r", "a", "-r", "b", "-x"]),
            Err(ParseError::Fatal("multiple roles"))
        );
        assert_eq!(
            run(&["-l", "a", "--range=b"]),
            Err(ParseError::Fatal("multiple levelranges"))
        );
        assert_eq!(
            run(&["-uu", "-uu"]),
            Err(ParseError::Fatal("multiple users"))
        );
        assert_eq!(
            run(&["-t", "", "-t", ""]),
            Err(ParseError::Fatal("multiple types"))
        );
        assert_eq!(
            run(&["-x"]),
            Err(ParseError::Usage(UsageError(
                "invalid option -- 'x'".into()
            )))
        );
        assert_eq!(
            run(&["-r"]),
            Err(ParseError::Usage(UsageError(
                "option requires an argument -- 'r'".into()
            )))
        );
        assert_eq!(run(&["--help", "-x"]), Ok(Command::Help));
        assert_eq!(run(&["--v"]), Ok(Command::Version));
        // オペランドの後ろのオプションは解釈しない
        assert!(matches!(run(&["a", "--help"]), Ok(Command::Run(_))));
    }
}
