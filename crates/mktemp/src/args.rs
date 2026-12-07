//! コマンドライン引数の解析 (GNU coreutils 9.4 の mktemp.c と同じ解釈)。
//!
//! 短いオプションは `dp:qtuV` (`-p` は引数が必須)、長いオプションの `--tmpdir` は引数を
//! 省略できる (`--tmpdir=DIR` の形のときだけ取る)。`-p`・`--tmpdir` は後のものが優先で、
//! 引数の無い `--tmpdir` は前の `-p DIR` を取り消す (GNU の `dest_dir_arg = optarg` と同じ)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// 解析済みのオプション。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// ディレクトリを作る (`-d`)。
    pub directory: bool,
    /// 作らずに名前だけを出力する (`-u`)。
    pub dry_run: bool,
    /// 作成の失敗のメッセージを出さない (`-q`)。
    pub quiet: bool,
    /// `--suffix` の値。
    pub suffix: Option<OsString>,
    /// `-p`・`--tmpdir` の値 (引数の無い `--tmpdir` なら `None`)。
    pub tmpdir: Option<OsString>,
    /// TEMPLATE をディレクトリからの相対で解釈する (`-p`・`--tmpdir`・`-t`)。
    pub use_dest_dir: bool,
    /// `-t` が指定された。
    pub deprecated_t: bool,
    /// TEMPLATE (省略したら `None`)。
    pub template: Option<OsString>,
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
    Directory,
    Quiet,
    DryRun,
    Suffix,
    TmpDir,
    T,
    Help,
    Version,
}

const SHORT_OPTS: [ShortOpt<Opt>; 6] = [
    ShortOpt {
        ch: b'd',
        has_arg: HasArg::No,
        id: Opt::Directory,
    },
    ShortOpt {
        ch: b'p',
        has_arg: HasArg::Required,
        id: Opt::TmpDir,
    },
    ShortOpt {
        ch: b'q',
        has_arg: HasArg::No,
        id: Opt::Quiet,
    },
    ShortOpt {
        ch: b't',
        has_arg: HasArg::No,
        id: Opt::T,
    },
    ShortOpt {
        ch: b'u',
        has_arg: HasArg::No,
        id: Opt::DryRun,
    },
    // 元の mktemp との互換のための、ヘルプに載らない --version の別名
    ShortOpt {
        ch: b'V',
        has_arg: HasArg::No,
        id: Opt::Version,
    },
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 7] = [
    LongOpt {
        name: "directory",
        has_arg: HasArg::No,
        id: Opt::Directory,
    },
    LongOpt {
        name: "quiet",
        has_arg: HasArg::No,
        id: Opt::Quiet,
    },
    LongOpt {
        name: "dry-run",
        has_arg: HasArg::No,
        id: Opt::DryRun,
    },
    LongOpt {
        name: "suffix",
        has_arg: HasArg::Required,
        id: Opt::Suffix,
    },
    LongOpt {
        name: "tmpdir",
        has_arg: HasArg::Optional,
        id: Opt::TmpDir,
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
/// エラーはすべて `Try 'mktemp --help' ...` を伴う (GNU の `usage (EXIT_FAILURE)`)。
pub fn parse<I>(args: I, posixly_correct: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options::default();
    let mut operands = Vec::new();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let (opt, value) = match arg? {
            Arg::Operand(s) => {
                operands.push(s);
                continue;
            }
            Arg::Opt(opt, value) => (opt, value),
        };
        match opt {
            Opt::Directory => opts.directory = true,
            Opt::Quiet => opts.quiet = true,
            Opt::DryRun => opts.dry_run = true,
            Opt::Suffix => opts.suffix = value,
            Opt::TmpDir => {
                opts.tmpdir = value;
                opts.use_dest_dir = true;
            }
            Opt::T => {
                opts.use_dest_dir = true;
                opts.deprecated_t = true;
            }
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }
    if operands.len() >= 2 {
        return Err(UsageError("too many templates".to_owned()));
    }
    opts.template = operands.pop();
    Ok(Command::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), false)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn tmpdir() {
        let o = opts(&["-p", "a", "x"]);
        assert_eq!(o.tmpdir, Some("a".into()));
        assert!(o.use_dest_dir && !o.deprecated_t);
        // 引数の無い --tmpdir は前の -p を取り消す。次の要素は TEMPLATE
        let o = opts(&["-p", "a", "--tmpdir", "x"]);
        assert_eq!((o.tmpdir, o.template), (None, Some("x".into())));
        let o = opts(&["--tmp=", "-t"]);
        assert_eq!(o.tmpdir, Some("".into()));
        assert!(o.use_dest_dir && o.deprecated_t);
        assert_eq!(o.template, None);
    }

    #[test]
    fn flags() {
        let o = opts(&["-dqu", "--suffix", ".x", "aXXX"]);
        assert!(o.directory && o.quiet && o.dry_run);
        assert_eq!(o.suffix, Some(".x".into()));
        assert_eq!(o.template, Some("aXXX".into()));
        assert_eq!(run(&["-V"]), Ok(Command::Version));
        assert_eq!(run(&["--he"]), Ok(Command::Help));
    }

    #[test]
    fn errors() {
        assert_eq!(
            run(&["a", "b"]),
            Err(UsageError("too many templates".to_owned()))
        );
        assert_eq!(
            run(&["-x"]),
            Err(UsageError("invalid option -- 'x'".to_owned()))
        );
        assert!(run(&["--d"]).is_err());
        assert!(run(&["-p"]).is_err());
        // POSIXLY_CORRECT では TEMPLATE の後ろはオペランド
        assert_eq!(
            parse(["aXXX", "--suffix=b"].map(OsString::from), true),
            Err(UsageError("too many templates".to_owned()))
        );
    }
}
