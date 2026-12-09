//! コマンドライン引数の解析 (GNU coreutils 9.4 の mkdir.c と同じ解釈)。
//!
//! 短いオプションは `-m MODE`・`-p`・`-v`・`-Z`、長いオプションは `--context[=CTX]`・
//! `--mode=MODE`・`--parents`・`--verbose`・`--help`・`--version`。GNU の `getopt_long` と同じく
//! 先頭から順に処理し、`--help`・`--version` やエラーは現れた時点で結果が決まる。
//! `--context=CTX` の警告は解析の途中で表示する (後ろのオプションのエラーより先に出る)。

use std::ffi::OsStr;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// 作成の設定。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// `-m`: 最後に指定されたモード。
    pub mode: Option<&'static OsStr>,
    /// `-p`: 途中のディレクトリも作り、既存のディレクトリをエラーにしない。
    pub parents: bool,
    /// `-v`: 作ったディレクトリごとに `created directory …` を表示する。
    pub verbose: bool,
    /// 作るディレクトリ (1 個以上)。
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
    Context,
    Mode,
    Parents,
    Verbose,
    Help,
    Version,
}

/// GNU の短いオプションの文字列 `"pm:vZ"` と同じ。
const SHORT_OPTS: [ShortOpt<Opt>; 4] = [
    ShortOpt {
        ch: b'p',
        has_arg: HasArg::No,
        id: Opt::Parents,
    },
    ShortOpt {
        ch: b'm',
        has_arg: HasArg::Required,
        id: Opt::Mode,
    },
    ShortOpt {
        ch: b'v',
        has_arg: HasArg::No,
        id: Opt::Verbose,
    },
    ShortOpt {
        ch: b'Z',
        has_arg: HasArg::No,
        id: Opt::Context,
    },
];

/// GNU の `longopts` と同じ順序 (省略形が複数に一致したときの候補の順に効く)。
const LONG_OPTS: [LongOpt<Opt>; 6] = [
    LongOpt {
        name: "context",
        has_arg: HasArg::Optional,
        id: Opt::Context,
    },
    LongOpt {
        name: "mode",
        has_arg: HasArg::Required,
        id: Opt::Mode,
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

/// `--context=CTX` を無視するときの警告 (SELinux・SMACK が無効な場合の GNU の文面)。
pub const CONTEXT_WARNING: &str =
    "warning: ignoring --context; it requires an SELinux/SMACK-enabled kernel";

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱う。
/// 警告 (`--context=CTX`) は見つけた時点で `warn` に渡す。
/// エラーは `Try 'mkdir --help' ...` を続けて表示するもの。
pub fn parse<I>(
    args: I,
    posixly_correct: bool,
    mut warn: impl FnMut(&str),
) -> Result<Command, UsageError>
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
            Arg::Opt(Opt::Mode, value) => opts.mode = value,
            Arg::Opt(Opt::Parents, _) => opts.parents = true,
            Arg::Opt(Opt::Verbose, _) => opts.verbose = true,
            // SELinux・SMACK には対応しないため、GNU で両方が無効な場合と同じく
            // `-Z` は何もせず、`--context=CTX` は警告だけ表示する
            Arg::Opt(Opt::Context, value) => {
                if value.is_some() {
                    warn(CONTEXT_WARNING);
                }
            }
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

    fn run(args: &[&'static str], posixly_correct: bool) -> (Result<Command, UsageError>, usize) {
        let mut warnings = 0;
        let r = parse(
            args.iter().copied().map(OsStr::new),
            posixly_correct,
            |_| warnings += 1,
        );
        (r, warnings)
    }

    fn ok(
        mode: Option<&'static str>,
        parents: bool,
        verbose: bool,
        dirs: &[&'static str],
    ) -> Command {
        Command::Run(Options {
            mode: mode.map(OsStr::new),
            parents,
            verbose,
            dirs: dirs.iter().copied().map(OsStr::new).collect(),
        })
    }

    fn err(msg: &str) -> Result<Command, UsageError> {
        Err(UsageError(msg.into()))
    }

    #[test]
    fn options() {
        assert_eq!(
            run(&["a", "b"], false),
            (Ok(ok(None, false, false, &["a", "b"])), 0)
        );
        assert_eq!(
            run(&["-pvm", "755", "a"], false),
            (Ok(ok(Some("755"), true, true, &["a"])), 0)
        );
        assert_eq!(
            run(&["a", "-m1", "--mode=2", "--par", "--verb"], false),
            (Ok(ok(Some("2"), true, true, &["a"])), 0)
        );
        assert_eq!(
            run(&["-Z", "--context", "a"], false),
            (Ok(ok(None, false, false, &["a"])), 0)
        );
        assert_eq!(
            run(&["--context=x", "a"], false),
            (Ok(ok(None, false, false, &["a"])), 1)
        );
        assert_eq!(
            run(&["a", "-p"], true),
            (Ok(ok(None, false, false, &["a", "-p"])), 0)
        );
        assert_eq!(
            run(&["--", "-p"], false),
            (Ok(ok(None, false, false, &["-p"])), 0)
        );
    }

    #[test]
    fn errors() {
        assert_eq!(run(&[], false), (err("missing operand"), 0));
        assert_eq!(run(&["-p", "-m", "1"], false), (err("missing operand"), 0));
        assert_eq!(
            run(&["a", "-m"], false),
            (err("option requires an argument -- 'm'"), 0)
        );
        assert_eq!(
            run(&["--context=x", "-x"], false),
            (err("invalid option -- 'x'"), 1)
        );
        assert_eq!(run(&["--help", "-x"], false), (Ok(Command::Help), 0));
        assert_eq!(run(&["--vers"], false), (Ok(Command::Version), 0));
    }
}
