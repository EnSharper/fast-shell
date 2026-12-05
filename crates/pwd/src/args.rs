//! コマンドライン引数の解析 (GNU coreutils 9.4 の pwd.c と同じ解釈)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// `-L` (`$PWD` を使う) なら真。どちらも無ければ `POSIXLY_CORRECT` のときだけ真。
    pub logical: bool,
    /// オプションでない引数があったか (警告して無視する)。
    pub has_operands: bool,
}

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run(Options),
    Help,
    Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Logical,
    Physical,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"LP"`。
const SHORT_OPTS: [ShortOpt<Opt>; 2] = [
    short(b'L', HasArg::No, Opt::Logical),
    short(b'P', HasArg::No, Opt::Physical),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 4] = [
    long("logical", HasArg::No, Opt::Logical),
    long("physical", HasArg::No, Opt::Physical),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` は `POSIXLY_CORRECT` が設定されているか (既定が `-L` になり、
/// 最初のオペランド以降はオプションとみなさない)。
/// エラーは `Try 'pwd --help' ...` を続けて表示するもの。
pub fn parse<I>(args: I, posixly_correct: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut logical = posixly_correct;
    let mut has_operands = false;
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(_) => has_operands = true,
            Arg::Opt(Opt::Logical, _) => logical = true,
            Arg::Opt(Opt::Physical, _) => logical = false,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    Ok(Command::Run(Options {
        logical,
        has_operands,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str], posixly_correct: bool) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), posixly_correct)
    }

    fn opts(args: &[&str], posixly_correct: bool) -> (bool, bool) {
        match run(args, posixly_correct) {
            Ok(Command::Run(o)) => (o.logical, o.has_operands),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn logical_and_physical() {
        assert_eq!(opts(&[], false), (false, false));
        assert_eq!(opts(&[], true), (true, false));
        assert_eq!(opts(&["-L"], false), (true, false));
        assert_eq!(opts(&["-LP"], true), (false, false));
        assert_eq!(opts(&["--log", "x"], false), (true, true));
        // オペランドの後ろのオプションも解釈する (POSIXLY_CORRECT なら解釈しない)
        assert_eq!(opts(&["x", "-L"], false), (true, true));
        assert_eq!(opts(&["x", "-P"], true), (true, true));
    }

    #[test]
    fn errors_and_help() {
        assert_eq!(
            run(&["-x"], false),
            Err(UsageError("invalid option -- 'x'".into()))
        );
        assert_eq!(run(&["x", "--he"], false), Ok(Command::Help));
        assert_eq!(run(&["--v", "-x"], false), Ok(Command::Version));
        assert_eq!(opts(&["x", "--help"], true), (true, true));
    }
}
