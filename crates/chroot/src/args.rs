//! コマンドライン引数の解析 (GNU coreutils 9.4 の chroot.c と同じ解釈)。
//!
//! GNU は `getopt_long (argc, argv, "+", ...)` で長いオプションだけを解釈し、最初のオペランドで
//! 解析を止める (`POSIXLY_CORRECT` に関わらず)。オプションは現れた順に処理するので、`--help`・
//! `--version` やエラーは、それより前の要素の結果だけで決まる。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;

/// 実行の指定。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// `--userspec` の値 (末尾の `:` を 1 つ除いたもの)。
    pub userspec: Option<Vec<u8>>,
    /// `--groups` の値。
    pub groups: Option<Vec<u8>>,
    /// `--skip-chdir`。
    pub skip_chdir: bool,
    /// NEWROOT と COMMAND・ARG (空なら `missing operand`)。
    pub operands: Vec<OsString>,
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
    Groups,
    Userspec,
    SkipChdir,
    Help,
    Version,
}

const LONG_OPTS: [LongOpt<Opt>; 5] = [
    LongOpt {
        name: "groups",
        has_arg: HasArg::Required,
        id: Opt::Groups,
    },
    LongOpt {
        name: "userspec",
        has_arg: HasArg::Required,
        id: Opt::Userspec,
    },
    LongOpt {
        name: "skip-chdir",
        has_arg: HasArg::No,
        id: Opt::SkipChdir,
    },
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

/// 引数 (プログラム名を除く) を解析する。エラーは `Try 'chroot --help' ...` を続けて表示するもの。
pub fn parse<I>(args: I) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let shorts: &[ShortOpt<Opt>] = &[];
    // `"+"` なので、POSIXLY_CORRECT と同じく最初のオペランドから後ろはすべてオペランド
    let parser = Parser::new(args, shorts, &LONG_OPTS, true);
    let mut opts = Options::default();
    for arg in parser {
        match arg? {
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
            Arg::Opt(Opt::SkipChdir, _) => opts.skip_chdir = true,
            Arg::Opt(Opt::Groups, value) => {
                opts.groups = Some(osstr::to_bytes(&value.unwrap_or_default()).into_owned());
            }
            Arg::Opt(Opt::Userspec, value) => {
                let mut spec = osstr::to_bytes(&value.unwrap_or_default()).into_owned();
                // `USER:` は `USER` と同じ (どちらもログイングループを使う。数字の UID でも)
                if spec.last() == Some(&b':') {
                    spec.pop();
                }
                opts.userspec = Some(spec);
            }
            Arg::Operand(a) => opts.operands.push(a),
        }
    }
    Ok(Command::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from))
    }

    fn operands(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    fn err(msg: &str) -> Result<Command, UsageError> {
        Err(UsageError(msg.into()))
    }

    #[test]
    fn options() {
        assert_eq!(run(&[]), Ok(Command::Run(Options::default())));
        assert_eq!(
            run(&["--user=a:", "--gr", "x,y", "--skip", "/", "id", "--help"]),
            Ok(Command::Run(Options {
                userspec: Some(b"a".to_vec()),
                groups: Some(b"x,y".to_vec()),
                skip_chdir: true,
                operands: operands(&["/", "id", "--help"]),
            }))
        );
        // 末尾の `:` は 1 つだけ除く
        assert_eq!(
            run(&["--userspec=::", "/"]),
            Ok(Command::Run(Options {
                userspec: Some(b":".to_vec()),
                operands: operands(&["/"]),
                ..Options::default()
            }))
        );
        // 最後の指定が使われる
        assert_eq!(
            run(&["--groups=a", "--groups=", "--", "/"]),
            Ok(Command::Run(Options {
                groups: Some(Vec::new()),
                operands: operands(&["/"]),
                ..Options::default()
            }))
        );
        assert_eq!(run(&["--userspec=x", "--help", "--foo"]), Ok(Command::Help));
        assert_eq!(run(&["--vers", "/"]), Ok(Command::Version));
    }

    #[test]
    fn errors() {
        assert_eq!(run(&["-x", "/"]), err("invalid option -- 'x'"));
        assert_eq!(
            run(&["--foo", "--help"]),
            err("unrecognized option '--foo'")
        );
        assert_eq!(
            run(&["--skip-chdir=x"]),
            err("option '--skip-chdir' doesn't allow an argument")
        );
        assert_eq!(
            run(&["--groups"]),
            err("option '--groups' requires an argument")
        );
    }
}
