//! コマンドライン引数の解析 (GNU coreutils 9.4 の rmdir.c と同じ解釈)。
//!
//! 短いオプションは `-p`・`-v`、長いオプションは `--ignore-fail-on-non-empty`・`--parents`・
//! `--path` (`--parents` の旧名)・`--verbose`・`--help`・`--version`。GNU の `getopt_long` と同じく
//! 先頭から順に処理し、`--help`・`--version` やエラーは現れた時点で結果が決まる
//! (`rmdir --help --foo` はヘルプ、`rmdir --foo --help` はエラー)。

use std::ffi::OsStr;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// 削除の設定。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// `-p`: 空になった親ディレクトリも順に削除する。
    pub parents: bool,
    /// `--ignore-fail-on-non-empty`: 空でないために削除できない場合を失敗としない。
    pub ignore_non_empty: bool,
    /// `-v`: 削除するディレクトリごとに `removing directory, …` を表示する。
    pub verbose: bool,
    /// 削除するディレクトリ (1 個以上)。
    pub dirs: Vec<&'static OsStr>,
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
    IgnoreNonEmpty,
    Parents,
    Verbose,
    Help,
    Version,
}

const SHORT_OPTS: [ShortOpt<Opt>; 2] = [
    ShortOpt {
        ch: b'p',
        has_arg: HasArg::No,
        id: Opt::Parents,
    },
    ShortOpt {
        ch: b'v',
        has_arg: HasArg::No,
        id: Opt::Verbose,
    },
];

/// GNU の `longopts` と同じ順序 (省略形が複数に一致したときの候補の順に効く)。
const LONG_OPTS: [LongOpt<Opt>; 6] = [
    LongOpt {
        name: "ignore-fail-on-non-empty",
        has_arg: HasArg::No,
        id: Opt::IgnoreNonEmpty,
    },
    LongOpt {
        name: "path",
        has_arg: HasArg::No,
        id: Opt::Parents,
    },
    LongOpt {
        name: "parents",
        has_arg: HasArg::No,
        id: Opt::Parents,
    },
    LongOpt {
        name: "verbose",
        has_arg: HasArg::No,
        id: Opt::Verbose,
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

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱う。
/// エラーは `Try 'rmdir --help' ...` を続けて表示するもの。
pub fn parse<I>(args: I, posixly_correct: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = &'static OsStr>,
{
    let args = args.into_iter();
    // オペランドの数は高々引数の数 (伸長のたびの再確保と触るページを減らす)
    let mut opts = Options {
        dirs: Vec::with_capacity(args.size_hint().0),
        ..Options::default()
    };
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(s) => opts.dirs.push(s),
            Arg::Opt(Opt::IgnoreNonEmpty, _) => opts.ignore_non_empty = true,
            Arg::Opt(Opt::Parents, _) => opts.parents = true,
            Arg::Opt(Opt::Verbose, _) => opts.verbose = true,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    if opts.dirs.is_empty() {
        return Err(UsageError("missing operand".to_owned()));
    }
    Ok(Command::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&'static str], posixly_correct: bool) -> Result<Command, UsageError> {
        parse(args.iter().copied().map(OsStr::new), posixly_correct)
    }

    fn err(msg: &str) -> Result<Command, UsageError> {
        Err(UsageError(msg.into()))
    }

    fn opts(
        parents: bool,
        ignore_non_empty: bool,
        verbose: bool,
        dirs: &[&'static str],
    ) -> Command {
        Command::Run(Options {
            parents,
            ignore_non_empty,
            verbose,
            dirs: dirs.iter().copied().map(OsStr::new).collect(),
        })
    }

    #[test]
    fn options() {
        assert_eq!(run(&["a"], false), Ok(opts(false, false, false, &["a"])));
        assert_eq!(
            run(&["-pv", "a", "b"], false),
            Ok(opts(true, false, true, &["a", "b"]))
        );
        assert_eq!(
            run(&["a", "--ign", "--pa", "--verb"], false),
            Ok(opts(true, true, true, &["a"]))
        );
        assert_eq!(
            run(&["--path", "a"], false),
            Ok(opts(true, false, false, &["a"]))
        );
        assert_eq!(
            run(&["--", "-p"], false),
            Ok(opts(false, false, false, &["-p"]))
        );
        // POSIXLY_CORRECT なら最初のオペランド以降はすべてオペランド
        assert_eq!(
            run(&["a", "-p"], true),
            Ok(opts(false, false, false, &["a", "-p"]))
        );
    }

    #[test]
    fn errors_and_help() {
        assert_eq!(run(&[], false), err("missing operand"));
        assert_eq!(run(&["-p"], false), err("missing operand"));
        assert_eq!(run(&["-x", "a"], false), err("invalid option -- 'x'"));
        assert_eq!(
            run(&["--foo", "--help"], false),
            err("unrecognized option '--foo'")
        );
        assert_eq!(
            run(&["--verbose=1"], false),
            err("option '--verbose' doesn't allow an argument")
        );
        assert_eq!(run(&["--help", "--foo"], false), Ok(Command::Help));
        assert_eq!(run(&["a", "--vers"], false), Ok(Command::Version));
        assert_eq!(
            run(&["--ve"], false),
            err("option '--ve' is ambiguous; possibilities: '--verbose' '--version'")
        );
    }
}
