//! コマンドライン引数の解析 (GNU coreutils 9.4 の touch.c と同じ解釈)。
//!
//! GNU は `-t` の値をオプションを読んだ時点で解析し、不正なら直ちに終了する
//! (`invalid date format ...` は `Try ...` を表示しない)。そのため、後ろのオプションの
//! エラーより先に報告される。`-d` の値は全部のオプションを読んでから解析する。

use std::ffi::OsStr;

use fsh_common::argmatch::xargmatch;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;

use fsh_common::datetime::gettime;
use fsh_common::datetime::posixtm::{posixtime, PDS_CENTURY, PDS_LEADING_YEAR, PDS_SECONDS};

/// アクセス時刻を変える (`CH_ATIME`)。
pub const CH_ATIME: u8 = 1;
/// 更新時刻を変える (`CH_MTIME`)。
pub const CH_MTIME: u8 = 2;

/// 解析済みのオプション。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// 変える時刻 (`CH_ATIME`・`CH_MTIME` の組み合わせ。指定が無ければ 0)。
    pub change_times: u8,
    /// ファイルを作らない (`-c`)。
    pub no_create: bool,
    /// シンボリックリンク自体の時刻を変える (`-h`)。
    pub no_dereference: bool,
    /// `-d` の文字列 (最後のもの)。
    pub flex_date: Option<&'static OsStr>,
    /// `-r` のファイル (最後のもの)。
    pub reference: Option<&'static OsStr>,
    /// `-t` で指定した時刻 (秒。最後のもの)。
    pub stamp: Option<i64>,
    pub files: Vec<&'static OsStr>,
}

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run(Options),
    Help,
    Version,
}

/// 引数のエラー。
#[derive(Debug, PartialEq, Eq)]
pub enum ArgError {
    /// メッセージの後に `Try 'touch --help' ...` を表示する (GNU の `usage (EXIT_FAILURE)`)。
    Usage(String),
    /// メッセージだけを表示する (GNU の `error (EXIT_FAILURE, ...)`)。
    Fatal(String),
}

impl From<UsageError> for ArgError {
    fn from(e: UsageError) -> Self {
        ArgError::Usage(e.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Atime,
    NoCreate,
    Date,
    Ignored,
    NoDereference,
    Mtime,
    Reference,
    Stamp,
    Time,
    Help,
    Version,
}

/// GNU の短いオプションは `acd:fhmr:t:`。
const SHORT_OPTS: [ShortOpt<Opt>; 8] = [
    ShortOpt {
        ch: b'a',
        has_arg: HasArg::No,
        id: Opt::Atime,
    },
    ShortOpt {
        ch: b'c',
        has_arg: HasArg::No,
        id: Opt::NoCreate,
    },
    ShortOpt {
        ch: b'd',
        has_arg: HasArg::Required,
        id: Opt::Date,
    },
    ShortOpt {
        ch: b'f',
        has_arg: HasArg::No,
        id: Opt::Ignored,
    },
    ShortOpt {
        ch: b'h',
        has_arg: HasArg::No,
        id: Opt::NoDereference,
    },
    ShortOpt {
        ch: b'm',
        has_arg: HasArg::No,
        id: Opt::Mtime,
    },
    ShortOpt {
        ch: b'r',
        has_arg: HasArg::Required,
        id: Opt::Reference,
    },
    ShortOpt {
        ch: b't',
        has_arg: HasArg::Required,
        id: Opt::Stamp,
    },
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 7] = [
    LongOpt {
        name: "time",
        has_arg: HasArg::Required,
        id: Opt::Time,
    },
    LongOpt {
        name: "no-create",
        has_arg: HasArg::No,
        id: Opt::NoCreate,
    },
    LongOpt {
        name: "date",
        has_arg: HasArg::Required,
        id: Opt::Date,
    },
    LongOpt {
        name: "reference",
        has_arg: HasArg::Required,
        id: Opt::Reference,
    },
    LongOpt {
        name: "no-dereference",
        has_arg: HasArg::No,
        id: Opt::NoDereference,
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

/// `--time` の値 (GNU の `time_args` と `time_masks`)。
const TIME_ARGS: [(&str, u8); 5] = [
    ("atime", CH_ATIME),
    ("access", CH_ATIME),
    ("use", CH_ATIME),
    ("mtime", CH_MTIME),
    ("modify", CH_MTIME),
];

/// `invalid date format 'X'` (GNU の `quote` で引用する)。
pub fn invalid_date(s: &[u8], utf8: bool) -> String {
    format!("invalid date format {}", locale_quote_bytes(s, utf8))
}

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱う。
/// `utf8` はエラーメッセージの引用符 ('…' / ‘…’) を決める。
///
/// `missing file operand` の検査は `-r`・`-d` の処理より後なので、呼び出し側で行う。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ArgError>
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
        let (opt, value) = match arg? {
            Arg::Operand(file) => {
                opts.files.push(file);
                continue;
            }
            Arg::Opt(opt, value) => (opt, value),
        };
        match opt {
            Opt::Atime => opts.change_times |= CH_ATIME,
            Opt::NoCreate => opts.no_create = true,
            Opt::Date => opts.flex_date = value,
            Opt::Ignored => {}
            Opt::NoDereference => opts.no_dereference = true,
            Opt::Mtime => opts.change_times |= CH_MTIME,
            Opt::Reference => opts.reference = value,
            Opt::Stamp => {
                let value = value.unwrap_or_default();
                let s = osstr::to_bytes(value);
                let t = posixtime(
                    &s,
                    PDS_LEADING_YEAR | PDS_CENTURY | PDS_SECONDS,
                    gettime().sec,
                )
                .ok_or_else(|| ArgError::Fatal(invalid_date(&s, utf8)))?;
                opts.stamp = Some(t);
            }
            Opt::Time => {
                let value = value.unwrap_or_default();
                opts.change_times |=
                    xargmatch("--time", &osstr::to_bytes(value), &TIME_ARGS, utf8)?;
            }
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }

    if opts.change_times == 0 {
        opts.change_times = CH_ATIME | CH_MTIME;
    }
    if opts.stamp.is_some() && (opts.reference.is_some() || opts.flex_date.is_some()) {
        return Err(ArgError::Usage(
            "cannot specify times from more than one source".to_owned(),
        ));
    }
    Ok(Command::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&'static str]) -> Result<Command, ArgError> {
        parse(args.iter().copied().map(OsStr::new), false, false)
    }

    fn opts(args: &[&'static str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn change_times() {
        assert_eq!(opts(&["f"]).change_times, CH_ATIME | CH_MTIME);
        assert_eq!(opts(&["-a", "f"]).change_times, CH_ATIME);
        assert_eq!(opts(&["-m", "f"]).change_times, CH_MTIME);
        assert_eq!(opts(&["-am", "f"]).change_times, CH_ATIME | CH_MTIME);
        assert_eq!(opts(&["--time=use", "f"]).change_times, CH_ATIME);
        assert_eq!(opts(&["--time", "mod", "f"]).change_times, CH_MTIME);
        assert_eq!(
            opts(&["--ti=a", "-m", "f"]).change_times,
            CH_ATIME | CH_MTIME
        );
        // 候補が複数でも値が同じなら曖昧ではない
        assert_eq!(opts(&["--time=a", "f"]).change_times, CH_ATIME);
    }

    #[test]
    fn flags() {
        let o = opts(&["-cfh", "-r", "x", "-d", "y", "--date=z", "f", "g"]);
        assert!(o.no_create && o.no_dereference);
        assert_eq!(o.reference, Some("x".as_ref()));
        assert_eq!(o.flex_date, Some("z".as_ref()));
        assert_eq!(o.files, ["f", "g"]);
        assert!(opts(&[]).files.is_empty());
    }

    #[test]
    fn errors() {
        assert_eq!(
            run(&["--time=x"]),
            Err(ArgError::Usage(
                "invalid argument 'x' for '--time'\n\
                 Valid arguments are:\n  - 'atime', 'access', 'use'\n  - 'mtime', 'modify'"
                    .to_owned()
            ))
        );
        assert_eq!(
            run(&["-t", "x", "-z"]),
            Err(ArgError::Fatal("invalid date format 'x'".to_owned()))
        );
        assert_eq!(
            run(&["-t", "200001010000", "-d", "x", "f"]),
            Err(ArgError::Usage(
                "cannot specify times from more than one source".to_owned()
            ))
        );
        assert_eq!(run(&["--help", "-z"]), Ok(Command::Help));
    }
}
