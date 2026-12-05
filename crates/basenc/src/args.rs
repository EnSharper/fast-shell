//! コマンドライン引数の解析 (GNU coreutils 9.4 の basenc.c と同じ解釈)。
//!
//! base64・base32・basenc は GNU では同じソースから作られ、短いオプション `"diw:"` と
//! 長いオプション `--decode`・`--wrap`・`--ignore-garbage` を共有する。basenc だけは
//! エンコーディングを選ぶ長いオプション (`--base64` 等。後に指定したものが優先) を持ち、
//! 指定が無ければ `missing encoding type` のエラーになる。

use std::ffi::OsString;

use fsh_common::ctype::is_space;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;

use crate::Program;

/// 既定の折り返し桁数。
pub const DEFAULT_WRAP: usize = 76;

/// エンコーディングの種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// RFC 4648 section 4 (`base64`・`--base64`)。
    Base64,
    /// RFC 4648 section 5 (`--base64url`)。
    Base64Url,
    /// RFC 4648 section 6 (`base32`・`--base32`)。
    Base32,
    /// RFC 4648 section 7 (`--base32hex`)。
    Base32Hex,
    /// RFC 4648 section 8 (`--base16`)。
    Base16,
    /// 最上位ビットから並べたビット列 (`--base2msbf`)。
    Base2Msbf,
    /// 最下位ビットから並べたビット列 (`--base2lsbf`)。
    Base2Lsbf,
    /// ZeroMQ の Z85 (`--z85`)。
    Z85,
}

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub encoding: Encoding,
    /// 復号する (`-d`)。
    pub decode: bool,
    /// 復号時にアルファベット以外のバイトを無視する (`-i`)。
    pub ignore_garbage: bool,
    /// 符号化の出力を折り返す桁数 (0 なら折り返さない)。
    pub wrap: usize,
    /// 入力ファイル (指定が無ければ `-`)。
    pub file: OsString,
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
    /// 使い方の誤り (`Try 'base64 --help' ...` を続けて表示する)。
    Usage(UsageError),
    /// 折り返し桁数の誤り (メッセージだけを表示する)。
    Fatal(String),
}

impl From<UsageError> for ArgError {
    fn from(e: UsageError) -> Self {
        ArgError::Usage(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Decode,
    Wrap,
    IgnoreGarbage,
    Encoding(Encoding),
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"diw:"`。
const SHORT_OPTS: [ShortOpt<Opt>; 3] = [
    short(b'd', HasArg::No, Opt::Decode),
    short(b'i', HasArg::No, Opt::IgnoreGarbage),
    short(b'w', HasArg::Required, Opt::Wrap),
];

/// base64・base32 の長いオプション (GNU と同じ並び。省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 5] = [
    long("decode", HasArg::No, Opt::Decode),
    long("wrap", HasArg::Required, Opt::Wrap),
    long("ignore-garbage", HasArg::No, Opt::IgnoreGarbage),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// basenc の長いオプション。
const BASENC_LONG_OPTS: [LongOpt<Opt>; 13] = [
    long("decode", HasArg::No, Opt::Decode),
    long("wrap", HasArg::Required, Opt::Wrap),
    long("ignore-garbage", HasArg::No, Opt::IgnoreGarbage),
    long("base64", HasArg::No, Opt::Encoding(Encoding::Base64)),
    long("base64url", HasArg::No, Opt::Encoding(Encoding::Base64Url)),
    long("base32", HasArg::No, Opt::Encoding(Encoding::Base32)),
    long("base32hex", HasArg::No, Opt::Encoding(Encoding::Base32Hex)),
    long("base16", HasArg::No, Opt::Encoding(Encoding::Base16)),
    long("base2msbf", HasArg::No, Opt::Encoding(Encoding::Base2Msbf)),
    long("base2lsbf", HasArg::No, Opt::Encoding(Encoding::Base2Lsbf)),
    long("z85", HasArg::No, Opt::Encoding(Encoding::Z85)),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のファイル名以降をすべてファイル名として扱う。
/// `utf8` はエラーメッセージの引用符 ('…' / ‘…’) を決める。
pub fn parse<I>(
    program: Program,
    args: I,
    posixly_correct: bool,
    utf8: bool,
) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let longs: &[LongOpt<Opt>] = match program {
        Program::Basenc => &BASENC_LONG_OPTS,
        Program::Base64 | Program::Base32 => &LONG_OPTS,
    };
    let mut encoding = match program {
        Program::Base64 => Some(Encoding::Base64),
        Program::Base32 => Some(Encoding::Base32),
        Program::Basenc => None,
    };
    let mut decode = false;
    let mut ignore_garbage = false;
    let mut wrap = DEFAULT_WRAP;
    let mut files = Vec::new();
    for arg in Parser::new(args, &SHORT_OPTS, longs, posixly_correct) {
        match arg? {
            Arg::Operand(file) => files.push(file),
            Arg::Opt(Opt::Decode, _) => decode = true,
            Arg::Opt(Opt::IgnoreGarbage, _) => ignore_garbage = true,
            Arg::Opt(Opt::Wrap, value) => {
                let value = osstr::to_bytes(&value.unwrap_or_default()).into_owned();
                wrap = parse_wrap(&value).ok_or_else(|| {
                    ArgError::Fatal(format!(
                        "invalid wrap size: {}",
                        locale_quote_bytes(&value, utf8)
                    ))
                })?;
            }
            Arg::Opt(Opt::Encoding(e), _) => encoding = Some(e),
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    let Some(encoding) = encoding else {
        return Err(ArgError::Usage(UsageError(
            "missing encoding type".to_owned(),
        )));
    };
    if let Some(extra) = files.get(1) {
        return Err(ArgError::Usage(UsageError(format!(
            "extra operand {}",
            locale_quote_bytes(&osstr::to_bytes(extra), utf8)
        ))));
    }
    let file = files.pop().unwrap_or_else(|| OsString::from("-"));
    Ok(Command::Run(Options {
        encoding,
        decode,
        ignore_garbage,
        wrap,
        file,
    }))
}

/// GNU の `xstrtoimax (s, nullptr, 10, &w, "")` と、その結果の判定。
///
/// 不正な値 (数字が無い・数字の後ろに文字がある・負の値) なら `None`。
/// 値が `intmax_t` の範囲を超える場合と `IDX_MAX` (`isize::MAX`) を超える場合は
/// 0 (折り返さない) になる。
fn parse_wrap(s: &[u8]) -> Option<usize> {
    // C 文字列と同じく NUL で終わる
    let s = s.split(|&b| b == 0).next().unwrap_or_default();
    let mut i = s.iter().position(|&b| !is_space(b)).unwrap_or(s.len());
    let negative = match s.get(i) {
        Some(b'-') => {
            i += 1;
            true
        }
        Some(b'+') => {
            i += 1;
            false
        }
        _ => false,
    };
    let digits = s[i..].iter().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 || i + digits != s.len() {
        // 数字が無い (LONGINT_INVALID) か、後ろに文字がある (LONGINT_INVALID_SUFFIX_CHAR)
        return None;
    }
    // 大きさを飽和させて求める (i64 の範囲を超えるかだけが分かればよい)
    let magnitude = s[i..]
        .iter()
        .try_fold(0u64, |acc, &d| {
            acc.checked_mul(10)?.checked_add(u64::from(d - b'0'))
        })
        .unwrap_or(u64::MAX);
    if negative {
        // 0 以外の負の値はエラー (あふれた場合も INTMAX_MIN で負になる)
        return (magnitude == 0).then_some(0);
    }
    if magnitude > i64::MAX as u64 {
        // LONGINT_OVERFLOW: 折り返さない
        return Some(0);
    }
    Some(
        usize::try_from(magnitude)
            .ok()
            .filter(|&w| w <= isize::MAX as usize)
            .unwrap_or(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(program: Program, args: &[&str]) -> Result<Command, ArgError> {
        parse(program, args.iter().map(OsString::from), false, false)
    }

    fn opts(program: Program, args: &[&str]) -> Options {
        match run(program, args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn usage(program: Program, args: &[&str]) -> String {
        match run(program, args) {
            Err(ArgError::Usage(UsageError(msg))) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn defaults() {
        let o = opts(Program::Base64, &[]);
        assert_eq!(
            o,
            Options {
                encoding: Encoding::Base64,
                decode: false,
                ignore_garbage: false,
                wrap: 76,
                file: "-".into(),
            }
        );
        assert_eq!(opts(Program::Base32, &["f"]).encoding, Encoding::Base32);
        assert_eq!(opts(Program::Base32, &["f"]).file, "f");
        let o = opts(Program::Base64, &["-diw", "10"]);
        assert!(o.decode && o.ignore_garbage);
        assert_eq!(o.wrap, 10);
    }

    #[test]
    fn basenc_encodings() {
        assert_eq!(usage(Program::Basenc, &[]), "missing encoding type");
        assert_eq!(
            opts(Program::Basenc, &["--base32", "--z85"]).encoding,
            Encoding::Z85
        );
        assert_eq!(
            opts(Program::Basenc, &["--base32"]).encoding,
            Encoding::Base32
        );
        assert_eq!(
            opts(Program::Basenc, &["--base32h"]).encoding,
            Encoding::Base32Hex
        );
        assert_eq!(
            opts(Program::Basenc, &["--base2l"]).encoding,
            Encoding::Base2Lsbf
        );
        assert!(usage(Program::Basenc, &["--base6"]).starts_with("option '--base6' is ambiguous"));
        assert_eq!(
            usage(Program::Base64, &["--base64"]),
            "unrecognized option '--base64'"
        );
        // エンコーディングの確認はオペランドの数の確認より先
        assert_eq!(usage(Program::Basenc, &["a", "b"]), "missing encoding type");
        assert_eq!(
            usage(Program::Basenc, &["--z85", "a", "b"]),
            "extra operand 'b'"
        );
    }

    #[test]
    fn wrap_values() {
        let w = |s: &str| parse_wrap(s.as_bytes());
        assert_eq!(w("0"), Some(0));
        assert_eq!(w(" +12"), Some(12));
        assert_eq!(w("-0"), Some(0));
        assert_eq!(w("-1"), None);
        assert_eq!(w(""), None);
        assert_eq!(w("1k"), None);
        assert_eq!(w("1 "), None);
        assert_eq!(w("99999999999999999999"), Some(0));
        assert_eq!(w("-99999999999999999999"), None);
        assert_eq!(w("99999999999999999999x"), None);
        assert_eq!(
            w("9223372036854775807"),
            Some(if usize::BITS == 64 {
                usize::MAX >> 1
            } else {
                0
            })
        );
        match run(Program::Base64, &["-w", "x"]) {
            Err(ArgError::Fatal(msg)) => assert_eq!(msg, "invalid wrap size: 'x'"),
            other => panic!("unexpected: {other:?}"),
        }
        assert_eq!(
            run(Program::Base64, &["--help", "-w", "x"]),
            Ok(Command::Help)
        );
    }
}
