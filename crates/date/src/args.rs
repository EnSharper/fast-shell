//! コマンドライン引数の解析 (GNU coreutils 9.4 の date.c と同じ解釈)。
//!
//! GNU と同じくオプションは先頭から順に処理し、`--iso-8601`・`--rfc-3339` の不正な値、
//! 出力の書式の重複 (`multiple output formats specified`)、`--help`・`--version` は見つけた時点で
//! 処理する。オプションの組み合わせの検査は `main.rs` で行う。

use std::ffi::OsString;

use fsh_common::argmatch::xargmatch;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;

/// RFC 5322 の書式 (`-R`)。
pub const RFC_EMAIL_FORMAT: &[u8] = b"%a, %d %b %Y %H:%M:%S %z";

/// `--iso-8601`・`--rfc-3339` の精度 (`enum Time_spec`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimeSpec {
    Date,
    Seconds,
    Ns,
    Hours,
    Minutes,
}

/// `time_spec_string` (`hours`・`minutes` は `--rfc-3339` では使えない)。
const TIME_SPEC_ARGS: &[(&str, TimeSpec)] = &[
    ("hours", TimeSpec::Hours),
    ("minutes", TimeSpec::Minutes),
    ("date", TimeSpec::Date),
    ("seconds", TimeSpec::Seconds),
    ("ns", TimeSpec::Ns),
];

/// 実行の設定。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// 最後の `-d`。
    pub datestr: Option<OsString>,
    /// `-d` が複数あったか。
    pub discarded_datestr: bool,
    /// 最後の `-s`。
    pub set_datestr: Option<OsString>,
    pub discarded_set_datestr: bool,
    pub debug: bool,
    /// `-f`。
    pub batch_file: Option<OsString>,
    /// `-r`。
    pub reference: Option<OsString>,
    pub get_resolution: bool,
    /// `-I`・`-R`・`--rfc-3339` の書式。
    pub format: Option<Vec<u8>>,
    pub utc: bool,
    pub operands: Vec<OsString>,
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
    /// `Try 'date --help'` を続けて表示するエラー。
    Usage(UsageError),
    /// メッセージだけを表示するエラー (`multiple output formats specified`)。
    Fatal(String),
}

impl From<UsageError> for ArgError {
    fn from(e: UsageError) -> Self {
        ArgError::Usage(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Date,
    Debug,
    File,
    Iso,
    Reference,
    Resolution,
    RfcEmail,
    Rfc3339,
    Set,
    Utc,
    Help,
    Version,
}

const SHORT_OPTS: [ShortOpt<Opt>; 7] = [
    ShortOpt {
        ch: b'd',
        has_arg: HasArg::Required,
        id: Opt::Date,
    },
    ShortOpt {
        ch: b'f',
        has_arg: HasArg::Required,
        id: Opt::File,
    },
    ShortOpt {
        ch: b'I',
        has_arg: HasArg::Optional,
        id: Opt::Iso,
    },
    ShortOpt {
        ch: b'r',
        has_arg: HasArg::Required,
        id: Opt::Reference,
    },
    ShortOpt {
        ch: b'R',
        has_arg: HasArg::No,
        id: Opt::RfcEmail,
    },
    ShortOpt {
        ch: b's',
        has_arg: HasArg::Required,
        id: Opt::Set,
    },
    ShortOpt {
        ch: b'u',
        has_arg: HasArg::No,
        id: Opt::Utc,
    },
];

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

const LONG_OPTS: [LongOpt<Opt>; 16] = [
    long("date", HasArg::Required, Opt::Date),
    long("debug", HasArg::No, Opt::Debug),
    long("file", HasArg::Required, Opt::File),
    long("iso-8601", HasArg::Optional, Opt::Iso),
    long("reference", HasArg::Required, Opt::Reference),
    long("resolution", HasArg::No, Opt::Resolution),
    long("rfc-email", HasArg::No, Opt::RfcEmail),
    long("rfc-822", HasArg::No, Opt::RfcEmail),
    long("rfc-2822", HasArg::No, Opt::RfcEmail),
    long("rfc-3339", HasArg::Required, Opt::Rfc3339),
    long("set", HasArg::Required, Opt::Set),
    long("uct", HasArg::No, Opt::Utc),
    long("utc", HasArg::No, Opt::Utc),
    long("universal", HasArg::No, Opt::Utc),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱う。
/// `utf8` はエラーメッセージの引用符の選択に使う。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options::default();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let mut new_format: Option<Vec<u8>> = None;
        match arg? {
            Arg::Operand(s) => opts.operands.push(s),
            Arg::Opt(Opt::Date, v) => {
                if opts.datestr.is_some() {
                    opts.discarded_datestr = true;
                }
                opts.datestr = v;
            }
            Arg::Opt(Opt::Debug, _) => opts.debug = true,
            Arg::Opt(Opt::File, v) => opts.batch_file = v,
            Arg::Opt(Opt::Resolution, _) => opts.get_resolution = true,
            Arg::Opt(Opt::Rfc3339, v) => {
                let v = v.unwrap_or_default();
                let spec = xargmatch(
                    "--rfc-3339",
                    &osstr::to_bytes(&v),
                    &TIME_SPEC_ARGS[2..],
                    utf8,
                )?;
                new_format = Some(
                    match spec {
                        TimeSpec::Date => &b"%Y-%m-%d"[..],
                        TimeSpec::Seconds => b"%Y-%m-%d %H:%M:%S%:z",
                        _ => b"%Y-%m-%d %H:%M:%S.%N%:z",
                    }
                    .to_vec(),
                );
            }
            Arg::Opt(Opt::Iso, v) => {
                let spec = match v {
                    Some(v) => xargmatch("--iso-8601", &osstr::to_bytes(&v), TIME_SPEC_ARGS, utf8)?,
                    None => TimeSpec::Date,
                };
                new_format = Some(
                    match spec {
                        TimeSpec::Date => &b"%Y-%m-%d"[..],
                        TimeSpec::Seconds => b"%Y-%m-%dT%H:%M:%S%:z",
                        TimeSpec::Ns => b"%Y-%m-%dT%H:%M:%S,%N%:z",
                        TimeSpec::Hours => b"%Y-%m-%dT%H%:z",
                        TimeSpec::Minutes => b"%Y-%m-%dT%H:%M%:z",
                    }
                    .to_vec(),
                );
            }
            Arg::Opt(Opt::Reference, v) => opts.reference = v,
            Arg::Opt(Opt::RfcEmail, _) => new_format = Some(RFC_EMAIL_FORMAT.to_vec()),
            Arg::Opt(Opt::Set, v) => {
                if opts.set_datestr.is_some() {
                    opts.discarded_set_datestr = true;
                }
                opts.set_datestr = v;
            }
            Arg::Opt(Opt::Utc, _) => opts.utc = true,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
        if let Some(f) = new_format {
            if opts.format.is_some() {
                return Err(ArgError::Fatal(
                    "multiple output formats specified".to_owned(),
                ));
            }
            opts.format = Some(f);
        }
    }
    Ok(Command::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, ArgError> {
        parse(args.iter().map(OsString::from), false, false)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn options() {
        let o = opts(&["-d", "now", "-d", "x", "+%s"]);
        assert_eq!(o.datestr, Some("x".into()));
        assert!(o.discarded_datestr);
        assert_eq!(o.operands, ["+%s"]);
        assert_eq!(
            opts(&["-Iseconds"]).format,
            Some(b"%Y-%m-%dT%H:%M:%S%:z".to_vec())
        );
        assert_eq!(opts(&["-I"]).format, Some(b"%Y-%m-%d".to_vec()));
        assert_eq!(opts(&["--iso=h"]).format, Some(b"%Y-%m-%dT%H%:z".to_vec()));
        assert_eq!(
            opts(&["--rfc-3339", "ns"]).format,
            Some(b"%Y-%m-%d %H:%M:%S.%N%:z".to_vec())
        );
        assert!(opts(&["--u"]).utc);
        assert_eq!(opts(&["--rfc-2"]).format, Some(RFC_EMAIL_FORMAT.to_vec()));
    }

    #[test]
    fn errors() {
        assert_eq!(
            run(&["-R", "-I"]),
            Err(ArgError::Fatal("multiple output formats specified".into()))
        );
        assert!(matches!(
            run(&["--rfc-3339=hours"]),
            Err(ArgError::Usage(_))
        ));
        assert!(matches!(run(&["--rfc"]), Err(ArgError::Usage(_))));
        assert_eq!(run(&["--help", "-x"]), Ok(Command::Help));
    }
}
