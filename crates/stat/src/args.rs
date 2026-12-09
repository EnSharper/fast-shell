//! コマンドライン引数の解析 (GNU coreutils 9.4 の stat.c と同じ解釈)。
//!
//! 短いオプションは `-c FORMAT`・`-f`・`-L`・`-t`、長いオプションは `--dereference`・
//! `--file-system`・`--format=FORMAT`・`--printf=FORMAT`・`--terse`・`--cached=MODE`・`--help`・
//! `--version`。GNU と同じくオプションは先頭から順に処理し、`--cached` の不正な値や `--help` は
//! 見つけた時点で処理する (後ろのオプションのエラーより先になる)。

use std::ffi::OsStr;

use fsh_common::argmatch::xargmatch;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;

/// `--cached=MODE` の値 (statx の `AT_STATX_*` の選び方)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cached {
    /// ファイルシステムに任せる (`AT_STATX_SYNC_AS_STAT`)。
    #[default]
    Default,
    /// 常に同期する (`AT_STATX_FORCE_SYNC`)。
    Never,
    /// キャッシュがあれば使う (`AT_STATX_DONT_SYNC`)。
    Always,
}

const CACHED_ARGS: &[(&str, Cached)] = &[
    ("default", Cached::Default),
    ("never", Cached::Never),
    ("always", Cached::Always),
];

/// 書式の指定 (`-c` か `--printf`)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserFormat {
    pub format: Vec<u8>,
    /// `--printf` なら真 (バックスラッシュのエスケープを解釈し、末尾に改行を付けない)。
    pub printf: bool,
}

/// 実行の設定。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub dereference: bool,
    pub file_system: bool,
    pub terse: bool,
    pub cached: Cached,
    /// 最後に指定された `-c`・`--printf`。
    pub format: Option<UserFormat>,
    pub files: Vec<&'static OsStr>,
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
    Dereference,
    FileSystem,
    Format,
    Printf,
    Terse,
    Cached,
    Help,
    Version,
}

const SHORT_OPTS: [ShortOpt<Opt>; 4] = [
    ShortOpt {
        ch: b'c',
        has_arg: HasArg::Required,
        id: Opt::Format,
    },
    ShortOpt {
        ch: b'f',
        has_arg: HasArg::No,
        id: Opt::FileSystem,
    },
    ShortOpt {
        ch: b'L',
        has_arg: HasArg::No,
        id: Opt::Dereference,
    },
    ShortOpt {
        ch: b't',
        has_arg: HasArg::No,
        id: Opt::Terse,
    },
];

const LONG_OPTS: [LongOpt<Opt>; 8] = [
    LongOpt {
        name: "dereference",
        has_arg: HasArg::No,
        id: Opt::Dereference,
    },
    LongOpt {
        name: "file-system",
        has_arg: HasArg::No,
        id: Opt::FileSystem,
    },
    LongOpt {
        name: "format",
        has_arg: HasArg::Required,
        id: Opt::Format,
    },
    LongOpt {
        name: "printf",
        has_arg: HasArg::Required,
        id: Opt::Printf,
    },
    LongOpt {
        name: "terse",
        has_arg: HasArg::No,
        id: Opt::Terse,
    },
    LongOpt {
        name: "cached",
        has_arg: HasArg::Required,
        id: Opt::Cached,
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
/// `utf8` は `--cached` のエラーメッセージの引用符の選択に使う。
/// オペランドが無い場合のエラー (`missing operand`) もここで返す。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = &'static OsStr>,
{
    let args = args.into_iter();
    // オペランドの数は高々引数の数 (伸長のたびの再確保と触るページを減らす)
    let mut opts = Options {
        files: Vec::with_capacity(args.size_hint().0),
        ..Options::default()
    };
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(s) => opts.files.push(s),
            Arg::Opt(Opt::Dereference, _) => opts.dereference = true,
            Arg::Opt(Opt::FileSystem, _) => opts.file_system = true,
            Arg::Opt(Opt::Terse, _) => opts.terse = true,
            Arg::Opt(id @ (Opt::Format | Opt::Printf), value) => {
                opts.format = Some(UserFormat {
                    format: osstr::to_bytes(value.unwrap_or_default()).into_owned(),
                    printf: id == Opt::Printf,
                });
            }
            Arg::Opt(Opt::Cached, value) => {
                let value = value.unwrap_or_default();
                opts.cached = xargmatch("--cached", &osstr::to_bytes(value), CACHED_ARGS, utf8)?;
            }
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    if opts.files.is_empty() {
        return Err(UsageError("missing operand".to_owned()));
    }
    Ok(Command::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&'static str]) -> Result<Command, UsageError> {
        parse(args.iter().copied().map(OsStr::new), false, false)
    }

    fn opts(args: &[&'static str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn options() {
        let o = opts(&["-L", "a", "-ft", "b"]);
        assert!(o.dereference && o.file_system && o.terse);
        assert_eq!(o.files, ["a", "b"]);
        let o = opts(&["-c", "%n", "--printf=%s", "a"]);
        assert_eq!(
            o.format,
            Some(UserFormat {
                format: b"%s".to_vec(),
                printf: true
            })
        );
        let o = opts(&["--printf", "%s", "-c%n", "a"]);
        assert_eq!(
            o.format,
            Some(UserFormat {
                format: b"%n".to_vec(),
                printf: false
            })
        );
        assert_eq!(opts(&["--cached=al", "a"]).cached, Cached::Always);
        assert_eq!(opts(&["--cach", "never", "a"]).cached, Cached::Never);
        assert_eq!(opts(&["--", "-a"]).files, ["-a"]);
        assert_eq!(opts(&["-"]).files, ["-"]);
    }

    #[test]
    fn errors() {
        assert_eq!(run(&[]), Err(UsageError("missing operand".into())));
        assert_eq!(run(&["-L"]), Err(UsageError("missing operand".into())));
        assert_eq!(
            run(&["a", "-x"]),
            Err(UsageError("invalid option -- 'x'".into()))
        );
        assert_eq!(
            run(&["-c"]),
            Err(UsageError("option requires an argument -- 'c'".into()))
        );
        assert_eq!(
            run(&["--cached=x", "--help"]),
            Err(UsageError(
                "invalid argument 'x' for '--cached'\nValid arguments are:\n  - 'default'\n  - 'never'\n  - 'always'"
                    .into()
            ))
        );
        assert_eq!(run(&["--help", "-x"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
    }
}
