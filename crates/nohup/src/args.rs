//! コマンドライン引数の解析 (GNU coreutils 9.4 の nohup.c と同じ解釈)。
//!
//! GNU は `parse_gnu_standard_options_only` (`scan_all` が偽) で `--help` と `--version` だけを
//! 解釈する。短いオプションは持たず、`getopt_long` を (`"+"` で) 1 回だけ呼ぶので、最初の要素が
//! オペランドならそこから後ろがすべてコマンドになる (`nohup ls --help` は ls のヘルプ)。
//! 最初の要素がオプションなら、それで結果が決まる (`nohup --help --foo` はヘルプ)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// 実行するコマンド (空なら `missing operand`)。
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

/// 引数 (プログラム名を除く) を解析する。エラーは `Try 'nohup --help' ...` を続けて表示するもの。
pub fn parse<I>(args: I) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let shorts: &[ShortOpt<Opt>] = &[];
    // POSIXLY_CORRECT と同じ扱いにすれば、最初のオペランド以降はすべてオペランドになる
    let mut parser = Parser::new(args, shorts, &LONG_OPTS, true);
    let first = match parser.next() {
        None => return Ok(Command::Run(Vec::new())),
        Some(arg) => arg?,
    };
    match first {
        Arg::Opt(Opt::Help, _) => Ok(Command::Help),
        Arg::Opt(Opt::Version, _) => Ok(Command::Version),
        Arg::Operand(cmd) => {
            let mut command = vec![cmd];
            for arg in parser {
                match arg? {
                    Arg::Operand(a) => command.push(a),
                    Arg::Opt(..) => unreachable!("最初のオペランドの後ろはすべてオペランド"),
                }
            }
            Ok(Command::Run(command))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from))
    }

    fn cmd(args: &[&str]) -> Result<Command, UsageError> {
        Ok(Command::Run(args.iter().map(OsString::from).collect()))
    }

    fn err(msg: &str) -> Result<Command, UsageError> {
        Err(UsageError(msg.into()))
    }

    #[test]
    fn operands() {
        assert_eq!(run(&[]), cmd(&[]));
        assert_eq!(run(&["--"]), cmd(&[]));
        assert_eq!(run(&["ls", "-l", "--help"]), cmd(&["ls", "-l", "--help"]));
        assert_eq!(run(&["--", "--help"]), cmd(&["--help"]));
        assert_eq!(run(&["--", "ls", "--"]), cmd(&["ls", "--"]));
        assert_eq!(run(&["-"]), cmd(&["-"]));
    }

    #[test]
    fn options() {
        assert_eq!(run(&["--help", "--foo"]), Ok(Command::Help));
        assert_eq!(run(&["--v", "ls"]), Ok(Command::Version));
        assert_eq!(run(&["-n", "ls"]), err("invalid option -- 'n'"));
        assert_eq!(
            run(&["--foo", "--help"]),
            err("unrecognized option '--foo'")
        );
        assert_eq!(
            run(&["--help=1"]),
            err("option '--help' doesn't allow an argument")
        );
    }
}
