//! コマンドライン引数の解析 (GNU coreutils 9.4 の shred.c と同じ解釈)。
//!
//! GNU は `-n`・`-s` の値と `--random-source` の重複をオプションを読んだ時点で検査し、
//! 不正なら `Try ...` を出さずに直ちに終了する (後ろのオプションのエラーより先に報告される)。
//! `--remove` の値の誤りは `XARGMATCH` なので `Try ...` を付ける。

use std::ffi::OsString;

use fsh_common::argmatch::xargmatch;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::xstrtol::{error_message, xdectoumax, xstrtoumax_base, NumError, Status};

/// 既定の上書きの回数 (GNU の `DEFAULT_PASSES`)。
pub const DEFAULT_PASSES: u64 = 3;

/// `-s` に付けられる接尾辞 (GNU の `"cbBkKMGTPEZYRQ0"`)。
const SIZE_SUFFIXES: &str = "cbBkKMGTPEZYRQ0";

/// 名前の消し方 (GNU の `enum remove_method`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Remove {
    /// 消さない (既定)。
    #[default]
    None,
    /// 名前を変えずに `unlink` する。
    Unlink,
    /// 名前を短くしながら変えてから消す。
    Wipe,
    /// `Wipe` に加え、名前を変えるたびにディレクトリを同期する (`-u` の既定)。
    WipeSync,
}

/// `--remove` の値 (GNU の `remove_args`・`remove_methods`)。
const REMOVE_ARGS: [(&str, Remove); 3] = [
    ("unlink", Remove::Unlink),
    ("wipe", Remove::Wipe),
    ("wipesync", Remove::WipeSync),
];

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// 書き込めなければ権限を変える (`-f`)。
    pub force: bool,
    /// 上書きの回数 (`-n`)。
    pub iterations: u64,
    /// 上書きする大きさ (`-s`)。`None` ならファイルの大きさ。
    pub size: Option<u64>,
    pub remove: Remove,
    pub verbose: bool,
    /// ブロックの大きさに切り上げない (`-x`)。
    pub exact: bool,
    /// 最後に 0 で上書きする (`-z`)。
    pub zero: bool,
    pub random_source: Option<OsString>,
    pub files: Vec<OsString>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            force: false,
            iterations: DEFAULT_PASSES,
            size: None,
            remove: Remove::None,
            verbose: false,
            exact: false,
            zero: false,
            random_source: None,
            files: Vec::new(),
        }
    }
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
    /// メッセージの後に `Try 'shred --help' ...` を表示する (GNU の `usage (EXIT_FAILURE)`)。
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
    Exact,
    Force,
    Iterations,
    Size,
    RandomSource,
    Remove,
    Verbose,
    Zero,
    Help,
    Version,
}

/// GNU の短いオプションは `fn:s:uvxz`。
const SHORT_OPTS: [ShortOpt<Opt>; 7] = [
    ShortOpt {
        ch: b'f',
        has_arg: HasArg::No,
        id: Opt::Force,
    },
    ShortOpt {
        ch: b'n',
        has_arg: HasArg::Required,
        id: Opt::Iterations,
    },
    ShortOpt {
        ch: b's',
        has_arg: HasArg::Required,
        id: Opt::Size,
    },
    ShortOpt {
        ch: b'u',
        has_arg: HasArg::No,
        id: Opt::Remove,
    },
    ShortOpt {
        ch: b'v',
        has_arg: HasArg::No,
        id: Opt::Verbose,
    },
    ShortOpt {
        ch: b'x',
        has_arg: HasArg::No,
        id: Opt::Exact,
    },
    ShortOpt {
        ch: b'z',
        has_arg: HasArg::No,
        id: Opt::Zero,
    },
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 10] = [
    LongOpt {
        name: "exact",
        has_arg: HasArg::No,
        id: Opt::Exact,
    },
    LongOpt {
        name: "force",
        has_arg: HasArg::No,
        id: Opt::Force,
    },
    LongOpt {
        name: "iterations",
        has_arg: HasArg::Required,
        id: Opt::Iterations,
    },
    LongOpt {
        name: "size",
        has_arg: HasArg::Required,
        id: Opt::Size,
    },
    LongOpt {
        name: "random-source",
        has_arg: HasArg::Required,
        id: Opt::RandomSource,
    },
    LongOpt {
        name: "remove",
        has_arg: HasArg::Optional,
        id: Opt::Remove,
    },
    LongOpt {
        name: "verbose",
        has_arg: HasArg::No,
        id: Opt::Verbose,
    },
    LongOpt {
        name: "zero",
        has_arg: HasArg::No,
        id: Opt::Zero,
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

/// `-n` の上限 (GNU の `MIN (ULONG_MAX, SIZE_MAX / sizeof (int))`)。
fn max_iterations() -> u64 {
    // unsigned long は 32 ビットのターゲットと Windows では 32 ビット
    let ulong_max = if cfg!(any(windows, target_pointer_width = "32")) {
        u64::from(u32::MAX)
    } else {
        u64::MAX
    };
    let size_max = usize::MAX as u64 / 4;
    ulong_max.min(size_max)
}

/// gnulib の `xnumtoumax (s, 0, min, max, suffixes, ...)`: 基数を接頭辞 (`0x`・`0`) で決める。
fn xnumtoumax(s: &[u8], min: u64, max: u64, suffixes: &str) -> Result<u64, NumError> {
    let r = xstrtoumax_base(s, 0, Some(suffixes));
    match r.status {
        Status::Ok => {
            if r.value < min || max < r.value {
                if r.value > (i32::MAX / 2) as u64 {
                    Err(NumError::Overflow)
                } else {
                    Err(NumError::OutOfRange)
                }
            } else {
                Ok(r.value)
            }
        }
        Status::Overflow => Err(NumError::Overflow),
        Status::InvalidSuffixChar | Status::InvalidSuffixCharWithOverflow | Status::Invalid => {
            Err(NumError::Invalid)
        }
    }
}

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱う。
/// `utf8` はエラーメッセージの引用符 ('…' / ‘…’) を決める。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options::default();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let (opt, value) = match arg? {
            Arg::Operand(file) => {
                opts.files.push(file);
                continue;
            }
            Arg::Opt(opt, value) => (opt, value),
        };
        let bytes = value.as_deref().map(osstr::to_bytes);
        let bytes = bytes.as_deref().unwrap_or_default();
        match opt {
            Opt::Force => opts.force = true,
            Opt::Iterations => {
                opts.iterations = xdectoumax(bytes, 0, max_iterations(), "").map_err(|e| {
                    ArgError::Fatal(error_message("invalid number of passes", bytes, e, utf8))
                })?;
            }
            Opt::RandomSource => {
                let value = value.unwrap_or_default();
                if opts.random_source.as_ref().is_some_and(|s| *s != value) {
                    return Err(ArgError::Fatal(
                        "multiple random sources specified".to_owned(),
                    ));
                }
                opts.random_source = Some(value);
            }
            Opt::Remove => {
                opts.remove = match value {
                    None => Remove::WipeSync,
                    Some(_) => xargmatch("--remove", bytes, &REMOVE_ARGS, utf8)?,
                };
            }
            Opt::Size => {
                opts.size = Some(
                    xnumtoumax(bytes, 0, i64::MAX as u64, SIZE_SUFFIXES).map_err(|e| {
                        ArgError::Fatal(error_message("invalid file size", bytes, e, utf8))
                    })?,
                );
            }
            Opt::Verbose => opts.verbose = true,
            Opt::Exact => opts.exact = true,
            Opt::Zero => opts.zero = true,
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }
    if opts.files.is_empty() {
        return Err(ArgError::Usage("missing file operand".to_owned()));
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
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn defaults() {
        let o = opts(&["f"]);
        assert_eq!(o.iterations, 3);
        assert_eq!(o.size, None);
        assert_eq!(o.remove, Remove::None);
    }

    #[test]
    fn sizes() {
        let size = |s: &str| opts(&["-s", s, "f"]).size;
        assert_eq!(size("10"), Some(10));
        assert_eq!(size("0x10"), Some(16));
        assert_eq!(size("010"), Some(8));
        assert_eq!(size("1K"), Some(1024));
        assert_eq!(size("1KB"), Some(1000));
        assert_eq!(size("2b"), Some(1024));
        assert_eq!(size("1B"), Some(1024));
        assert_eq!(size("5c"), Some(5));
        assert_eq!(
            run(&["-s", "8E", "f"]),
            Err(ArgError::Fatal(
                "invalid file size: '8E': Value too large for defined data type".to_owned()
            ))
        );
        assert_eq!(
            run(&["-s", "-1", "f"]),
            Err(ArgError::Fatal("invalid file size: '-1'".to_owned()))
        );
    }

    #[test]
    fn remove() {
        assert_eq!(opts(&["-u", "f"]).remove, Remove::WipeSync);
        assert_eq!(opts(&["--remove", "f"]).remove, Remove::WipeSync);
        assert_eq!(opts(&["--remove=wipe", "f"]).remove, Remove::Wipe);
        assert!(matches!(run(&["--remove=w", "f"]), Err(ArgError::Usage(_))));
        assert_eq!(opts(&["--remove=wipes", "f"]).remove, Remove::WipeSync);
        assert_eq!(opts(&["--remove=u", "f"]).remove, Remove::Unlink);
        assert!(matches!(run(&["--remove=x", "f"]), Err(ArgError::Usage(_))));
    }

    #[test]
    fn errors() {
        assert_eq!(
            run(&["-n", "1K", "f"]),
            Err(ArgError::Fatal("invalid number of passes: '1K'".to_owned()))
        );
        assert_eq!(
            run(&["--random-source=a", "--random-source=b", "f"]),
            Err(ArgError::Fatal(
                "multiple random sources specified".to_owned()
            ))
        );
        assert_eq!(
            opts(&["--random-source=a", "--random-source=a", "f"]).random_source,
            Some("a".into())
        );
        assert_eq!(
            run(&[]),
            Err(ArgError::Usage("missing file operand".to_owned()))
        );
        assert!(matches!(
            run(&["-n", "x", "--help"]),
            Err(ArgError::Fatal(_))
        ));
        assert_eq!(run(&["--he"]), Ok(Command::Help));
    }
}
