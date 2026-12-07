//! コマンドライン引数の解析 (GNU coreutils 9.4 の truncate.c と同じ解釈)。
//!
//! GNU は `-s` の値をオプションを読んだ時点で解析し、不正なら直ちに終了する
//! (`Invalid number: ...`・`division by zero` は `Try ...` を表示しない)。そのため、
//! 後ろのオプションのエラーより先に報告される。修飾子 (`rel_mode`) は `-s` を
//! 繰り返しても初期化されない (`-s +1 -s 5` は 5 だけ伸ばす、`-s +1 -s +2` は
//! `multiple relative modifiers specified`)。これも GNU と同じにしている。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote;
use fsh_common::xstrtol::{error_message, xdectoimax};

/// `-s` に付けられる接尾辞 (dd の接尾辞と、BSD との互換のための小文字の g・t・m)。
const SIZE_SUFFIXES: &str = "EgGkKmMPQRtTYZ0";

/// 大きさの指定のしかた (GNU の `rel_mode_t`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RelMode {
    /// その大きさにする。
    #[default]
    Abs,
    /// `+`・`-`: 伸ばす・縮める。
    Rel,
    /// `>`: 少なくともその大きさにする。
    Min,
    /// `<`: 多くてもその大きさにする。
    Max,
    /// `/`: その倍数に切り下げる。
    RoundDown,
    /// `%`: その倍数に切り上げる。
    RoundUp,
}

/// 解析済みのオプション。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// ファイルを作らない (`-c`)。
    pub no_create: bool,
    /// 大きさを IO ブロック単位とする (`-o`)。
    pub block_mode: bool,
    /// 大きさの基準にするファイル (`-r`)。
    pub reference: Option<OsString>,
    /// `-s` の値 (修飾子を除いた数値)。
    pub size: Option<i64>,
    pub rel_mode: RelMode,
    pub files: Vec<OsString>,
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
    /// メッセージの後に `Try 'truncate --help' ...` を表示する (GNU の `usage (EXIT_FAILURE)`)。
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
    NoCreate,
    IoBlocks,
    Reference,
    Size,
    Help,
    Version,
}

/// GNU の短いオプションは `cor:s:`。
const SHORT_OPTS: [ShortOpt<Opt>; 4] = [
    ShortOpt {
        ch: b'c',
        has_arg: HasArg::No,
        id: Opt::NoCreate,
    },
    ShortOpt {
        ch: b'o',
        has_arg: HasArg::No,
        id: Opt::IoBlocks,
    },
    ShortOpt {
        ch: b'r',
        has_arg: HasArg::Required,
        id: Opt::Reference,
    },
    ShortOpt {
        ch: b's',
        has_arg: HasArg::Required,
        id: Opt::Size,
    },
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 6] = [
    LongOpt {
        name: "no-create",
        has_arg: HasArg::No,
        id: Opt::NoCreate,
    },
    LongOpt {
        name: "io-blocks",
        has_arg: HasArg::No,
        id: Opt::IoBlocks,
    },
    LongOpt {
        name: "reference",
        has_arg: HasArg::Required,
        id: Opt::Reference,
    },
    LongOpt {
        name: "size",
        has_arg: HasArg::Required,
        id: Opt::Size,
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

/// C の `isspace` (C ロケール。UTF-8 ロケールでも 1 バイトでは ASCII の空白だけが該当する)。
fn is_c_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r')
}

fn skip_spaces(s: &[u8]) -> &[u8] {
    let n = s.iter().take_while(|&&b| is_c_space(b)).count();
    &s[n..]
}

/// `-s` の値を解析し、`opts.size` と `opts.rel_mode` を更新する。
fn parse_size(opts: &mut Options, arg: &[u8], utf8: bool) -> Result<(), ArgError> {
    let mut s = skip_spaces(arg);
    let mode = match s.first() {
        Some(b'<') => Some(RelMode::Max),
        Some(b'>') => Some(RelMode::Min),
        Some(b'/') => Some(RelMode::RoundDown),
        Some(b'%') => Some(RelMode::RoundUp),
        _ => None,
    };
    if let Some(mode) = mode {
        opts.rel_mode = mode;
        s = &s[1..];
    }
    s = skip_spaces(s);
    if matches!(s.first(), Some(b'+' | b'-')) {
        if opts.rel_mode != RelMode::Abs {
            // 他の組み合わせ (`+<5` 等) は数値として不正になる
            return Err(ArgError::Usage(
                "multiple relative modifiers specified".to_owned(),
            ));
        }
        opts.rel_mode = RelMode::Rel;
    }
    let size = xdectoimax(s, i64::MIN, i64::MAX, SIZE_SUFFIXES)
        .map_err(|e| ArgError::Fatal(error_message("Invalid number", s, e, utf8)))?;
    // 0 の倍数への丸めは意味をなさない
    if matches!(opts.rel_mode, RelMode::RoundUp | RelMode::RoundDown) && size == 0 {
        return Err(ArgError::Fatal("division by zero".to_owned()));
    }
    opts.size = Some(size);
    Ok(())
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
        match opt {
            Opt::NoCreate => opts.no_create = true,
            Opt::IoBlocks => opts.block_mode = true,
            Opt::Reference => opts.reference = value,
            Opt::Size => {
                let value = value.unwrap_or_default();
                parse_size(&mut opts, &osstr::to_bytes(&value), utf8)?;
            }
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }

    let q = |s: &str| locale_quote(s, utf8);
    if opts.reference.is_none() && opts.size.is_none() {
        return Err(ArgError::Usage(format!(
            "you must specify either {} or {}",
            q("--size"),
            q("--reference")
        )));
    }
    if opts.reference.is_some() && opts.size.is_some() && opts.rel_mode == RelMode::Abs {
        return Err(ArgError::Usage(format!(
            "you must specify a relative {} with {}",
            q("--size"),
            q("--reference")
        )));
    }
    if opts.block_mode && opts.size.is_none() {
        return Err(ArgError::Usage(format!(
            "{} was specified but {} was not",
            q("--io-blocks"),
            q("--size")
        )));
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

    fn size(arg: &str) -> (Option<i64>, RelMode) {
        let o = opts(&["-s", arg, "f"]);
        (o.size, o.rel_mode)
    }

    #[test]
    fn sizes() {
        assert_eq!(size("10"), (Some(10), RelMode::Abs));
        assert_eq!(size(" +1K"), (Some(1024), RelMode::Rel));
        assert_eq!(size("-1KB"), (Some(-1000), RelMode::Rel));
        assert_eq!(size("< 1KiB"), (Some(1024), RelMode::Max));
        assert_eq!(size(">2g"), (Some(2 << 30), RelMode::Min));
        assert_eq!(size("/ 4"), (Some(4), RelMode::RoundDown));
        assert_eq!(size("%4"), (Some(4), RelMode::RoundUp));
        assert_eq!(size("7E"), (Some(7 << 60), RelMode::Abs));
        assert_eq!(size("-8E"), (Some(i64::MIN), RelMode::Rel));
    }

    #[test]
    fn rel_mode_persists() {
        let o = opts(&["-s", "+1", "-s", "5", "f"]);
        assert_eq!((o.size, o.rel_mode), (Some(5), RelMode::Rel));
        assert_eq!(
            run(&["-s", "+1", "-s", "+2", "f"]),
            Err(ArgError::Usage(
                "multiple relative modifiers specified".to_owned()
            ))
        );
        assert_eq!(
            run(&["-s", "/2", "-s", "0", "f"]),
            Err(ArgError::Fatal("division by zero".to_owned()))
        );
    }

    #[test]
    fn errors() {
        assert_eq!(
            run(&["-s", "<x", "f"]),
            Err(ArgError::Fatal("Invalid number: 'x'".to_owned()))
        );
        assert_eq!(
            run(&["-s", "99999999999999999999"]),
            Err(ArgError::Fatal(
                "Invalid number: '99999999999999999999': Value too large for defined data type"
                    .to_owned()
            ))
        );
        assert_eq!(
            run(&["f"]),
            Err(ArgError::Usage(
                "you must specify either '--size' or '--reference'".to_owned()
            ))
        );
        assert_eq!(
            run(&["-r", "a", "-s", "1", "f"]),
            Err(ArgError::Usage(
                "you must specify a relative '--size' with '--reference'".to_owned()
            ))
        );
        assert_eq!(
            run(&["-o", "-r", "a", "f"]),
            Err(ArgError::Usage(
                "'--io-blocks' was specified but '--size' was not".to_owned()
            ))
        );
        assert_eq!(
            run(&["-s", "1"]),
            Err(ArgError::Usage("missing file operand".to_owned()))
        );
        assert_eq!(
            run(&["-x"]),
            Err(ArgError::Usage("invalid option -- 'x'".to_owned()))
        );
    }

    #[test]
    fn help_and_version() {
        assert_eq!(run(&["--h"]), Ok(Command::Help));
        assert_eq!(run(&["--v"]), Ok(Command::Version));
        // -s の値のエラーは後ろの --help より先
        assert!(matches!(
            run(&["-s", "x", "--help"]),
            Err(ArgError::Fatal(_))
        ));
    }
}
