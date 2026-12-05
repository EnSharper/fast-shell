//! コマンドライン引数の解析 (GNU coreutils 9.4 の printenv.c と同じ解釈)。
//!
//! GNU の短いオプションは `"+iu:0"` なので、`POSIXLY_CORRECT` に関わらず最初の VARIABLE 以降は
//! すべて VARIABLE として扱う。`-i` と `-u NAME` は (`env` と共通の名残で) 受け付けるが、
//! 使い方のエラー (`Try 'printenv --help' ...` だけを表示) になる。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// 各行の終わり (`-0` なら NUL)。
    pub line_end: u8,
    /// 値を出力する変数名。空なら全変数を `NAME=VALUE` で出力する。
    pub names: Vec<OsString>,
}

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run(Options),
    Help,
    Version,
    /// `-i`・`-u NAME`: メッセージ無しで `Try 'printenv --help' ...` だけを表示する使い方のエラー。
    TryHelp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Ignore,
    Unset,
    Null,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"+iu:0"`。
const SHORT_OPTS: [ShortOpt<Opt>; 3] = [
    short(b'i', HasArg::No, Opt::Ignore),
    short(b'u', HasArg::Required, Opt::Unset),
    short(b'0', HasArg::No, Opt::Null),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 3] = [
    long("null", HasArg::No, Opt::Null),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// エラーは `Try 'printenv --help' ...` を続けて表示するもの。`-i`・`-u NAME` は
/// [`Command::TryHelp`] (`Try ...` の行だけを表示する) を返す。
pub fn parse<I>(args: I) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut line_end = b'\n';
    let mut names = Vec::new();
    // "+" で始まる optstring なので常に最初のオペランドで止まる
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, true) {
        match arg? {
            Arg::Operand(name) => names.push(name),
            Arg::Opt(Opt::Null, _) => line_end = 0,
            Arg::Opt(Opt::Ignore | Opt::Unset, _) => return Ok(Command::TryHelp),
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    Ok(Command::Run(Options { line_end, names }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from))
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn usage(args: &[&str]) -> String {
        match run(args) {
            Err(UsageError(msg)) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn names_and_null() {
        let o = opts(&[]);
        assert_eq!((o.line_end, o.names.len()), (b'\n', 0));
        let o = opts(&["-0", "HOME", "-0"]);
        assert_eq!((o.line_end, o.names), (0, vec!["HOME".into(), "-0".into()]));
        let o = opts(&["--nu", "--", "--help"]);
        assert_eq!((o.line_end, o.names), (0, vec!["--help".into()]));
    }

    #[test]
    fn errors_and_help() {
        assert_eq!(run(&["-i"]), Ok(Command::TryHelp));
        assert_eq!(run(&["-u", "x"]), Ok(Command::TryHelp));
        assert_eq!(run(&["-0i"]), Ok(Command::TryHelp));
        assert_eq!(usage(&["-u"]), "option requires an argument -- 'u'");
        assert_eq!(usage(&["-x"]), "invalid option -- 'x'");
        assert_eq!(
            usage(&["--null=x"]),
            "option '--null' doesn't allow an argument"
        );
        assert_eq!(run(&["-0", "--he"]), Ok(Command::Help));
        assert_eq!(run(&["--v", "-i"]), Ok(Command::Version));
        assert_eq!(run(&["-i", "--help"]), Ok(Command::TryHelp));
    }
}
