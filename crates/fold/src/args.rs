//! コマンドライン引数の解析 (GNU coreutils 9.4 の fold.c と同じ解釈)。
//!
//! 旧形式の幅 (`fold -12`) は、GNU と同じく数字を省略可能な引数を取る短いオプション
//! (`"0::1::...9::"`) として解析し、数字とその引数をつなげて幅にする。`-1s` は幅 `1s`
//! (不正な値) になり、`-s12` は `-s` と幅 12 になる。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::xstrtol;

/// 既定の幅。
pub const DEFAULT_WIDTH: usize = 80;
/// タブの間隔。
pub const TAB_WIDTH: usize = 8;

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// 行の幅 (1 以上)。
    pub width: usize,
    /// 桁ではなくバイト数で数える (`-b`)。
    pub count_bytes: bool,
    /// 空白の後ろで折り返す (`-s`)。
    pub break_spaces: bool,
    /// 入力ファイル (指定が無ければ `-`)。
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
    /// 使い方の誤り (`Try 'fold --help' ...` を続けて表示する)。
    Usage(UsageError),
    /// 幅の誤り (メッセージだけを表示する)。
    Fatal(String),
}

impl From<UsageError> for ArgError {
    fn from(e: UsageError) -> Self {
        ArgError::Usage(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Bytes,
    Spaces,
    Width,
    Help,
    Version,
    /// 旧形式の幅の先頭の数字 (`-12` の `1`)。
    Digit(u8),
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"bsw:0::1::2::3::4::5::6::7::8::9::"`。
const SHORT_OPTS: [ShortOpt<Opt>; 13] = [
    short(b'b', HasArg::No, Opt::Bytes),
    short(b's', HasArg::No, Opt::Spaces),
    short(b'w', HasArg::Required, Opt::Width),
    short(b'0', HasArg::Optional, Opt::Digit(b'0')),
    short(b'1', HasArg::Optional, Opt::Digit(b'1')),
    short(b'2', HasArg::Optional, Opt::Digit(b'2')),
    short(b'3', HasArg::Optional, Opt::Digit(b'3')),
    short(b'4', HasArg::Optional, Opt::Digit(b'4')),
    short(b'5', HasArg::Optional, Opt::Digit(b'5')),
    short(b'6', HasArg::Optional, Opt::Digit(b'6')),
    short(b'7', HasArg::Optional, Opt::Digit(b'7')),
    short(b'8', HasArg::Optional, Opt::Digit(b'8')),
    short(b'9', HasArg::Optional, Opt::Digit(b'9')),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 5] = [
    long("bytes", HasArg::No, Opt::Bytes),
    long("spaces", HasArg::No, Opt::Spaces),
    long("width", HasArg::Required, Opt::Width),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 幅の最大値 (GNU の `SIZE_MAX - TAB_WIDTH - 1`)。桁の計算があふれないようにする。
const MAX_WIDTH: usize = usize::MAX - TAB_WIDTH - 1;

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のファイル名以降をすべてファイル名として扱う。
/// `utf8` は幅のエラーメッセージの引用符 ('…' / ‘…’) を決める。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options {
        width: DEFAULT_WIDTH,
        count_bytes: false,
        break_spaces: false,
        files: Vec::new(),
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
            Opt::Bytes => opts.count_bytes = true,
            Opt::Spaces => opts.break_spaces = true,
            Opt::Width => {
                let value = value.unwrap_or_default();
                opts.width = parse_width(&osstr::to_bytes(&value), utf8)?;
            }
            Opt::Digit(d) => {
                let mut s = vec![d];
                if let Some(rest) = value {
                    s.extend_from_slice(&osstr::to_bytes(&rest));
                }
                opts.width = parse_width(&s, utf8)?;
            }
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }
    if opts.files.is_empty() {
        opts.files.push(OsString::from("-"));
    }
    Ok(Command::Run(opts))
}

/// GNU の `xdectoumax (s, 1, SIZE_MAX - TAB_WIDTH - 1, "", ...)`。
fn parse_width(s: &[u8], utf8: bool) -> Result<usize, ArgError> {
    xstrtol::xdectoumax(s, 1, MAX_WIDTH as u64, "")
        .map(|w| w as usize)
        .map_err(|e| {
            ArgError::Fatal(xstrtol::error_message(
                "invalid number of columns",
                s,
                e,
                utf8,
            ))
        })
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

    fn fatal(args: &[&str]) -> String {
        match run(args) {
            Err(ArgError::Fatal(msg)) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn defaults_and_flags() {
        let o = opts(&[]);
        assert_eq!(o.width, 80);
        assert!(!o.count_bytes && !o.break_spaces);
        assert_eq!(o.files, ["-"]);
        let o = opts(&["-bs", "f", "--width=7"]);
        assert!(o.count_bytes && o.break_spaces);
        assert_eq!(o.width, 7);
        assert_eq!(o.files, ["f"]);
    }

    #[test]
    fn obsolete_width() {
        assert_eq!(opts(&["-12"]).width, 12);
        assert_eq!(opts(&["-1"]).width, 1);
        let o = opts(&["-s12"]);
        assert!(o.break_spaces);
        assert_eq!(o.width, 12);
        // 引数は同じ要素の中にあるときだけ取る
        let o = opts(&["-1", "2"]);
        assert_eq!(o.width, 1);
        assert_eq!(o.files, ["2"]);
        // 後に指定したものが優先される
        assert_eq!(opts(&["-w", "3", "-45"]).width, 45);
        assert_eq!(fatal(&["-1s"]), "invalid number of columns: '1s'");
        assert_eq!(
            fatal(&["-0"]),
            "invalid number of columns: '0': Numerical result out of range"
        );
    }

    #[test]
    fn width_errors() {
        assert_eq!(
            fatal(&["-w", "0"]),
            "invalid number of columns: '0': Numerical result out of range"
        );
        assert_eq!(fatal(&["-w", "-1"]), "invalid number of columns: '-1'");
        assert_eq!(fatal(&["-w", ""]), "invalid number of columns: ''");
        assert_eq!(fatal(&["-w", "1k"]), "invalid number of columns: '1k'");
        assert_eq!(
            fatal(&["-w", "99999999999999999999"]),
            "invalid number of columns: '99999999999999999999': Value too large for defined data type"
        );
        assert_eq!(opts(&["-w", &MAX_WIDTH.to_string()]).width, MAX_WIDTH);
        assert_eq!(
            fatal(&["-w", &(MAX_WIDTH as u64 + 1).to_string()]),
            format!(
                "invalid number of columns: '{}': Value too large for defined data type",
                MAX_WIDTH as u64 + 1
            )
        );
    }

    #[test]
    fn option_errors_and_help() {
        assert_eq!(
            run(&["-w"]),
            Err(ArgError::Usage(UsageError(
                "option requires an argument -- 'w'".into()
            )))
        );
        assert_eq!(
            run(&["-x"]),
            Err(ArgError::Usage(UsageError("invalid option -- 'x'".into())))
        );
        assert_eq!(run(&["--he", "-w", "0"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
        // 幅の誤りはその場でエラーになる
        assert_eq!(
            fatal(&["-w", "0", "--help"]),
            "invalid number of columns: '0': Numerical result out of range"
        );
    }
}
