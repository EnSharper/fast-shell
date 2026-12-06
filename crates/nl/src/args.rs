//! コマンドライン引数の解析 (GNU nl の `main` の解析ループと同じ規則)。
//!
//! GNU nl はオプションを先頭から順に処理し、次のように扱う。
//!
//! - 番号付けの方式 (`-b` `-h` `-f`) と番号の形式 (`-n`) の誤り、`getopt` の誤り (不明な
//!   オプション等) はメッセージを出して解析を続け、最後に `Try 'nl --help' ...` を出して
//!   終了する (途中の `--help` / `--version` はそのまま有効)。
//! - 数値の誤り (`-v` `-i` `-l` `-w`) と正規表現の誤りは、その場でメッセージを出して終了する
//!   (`Try ...` は出さない)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;
use fsh_common::xstrtol::{error_message_with_errno, EOVERFLOW_MESSAGE, ERANGE_MESSAGE};

use fsh_common::regex::{Regex, Syntax};

/// 行の番号付けの方式 (`-b` `-h` `-f` の STYLE)。
#[derive(Debug)]
pub enum Style {
    /// `a`: すべての行。
    All,
    /// `t`: 空でない行。
    NonEmpty,
    /// `n`: 番号を付けない。
    None,
    /// `pBRE`: 正規表現に一致する行。
    Regex(Box<Regex>),
}

/// 番号の形式 (`-n`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// `ln`: 左寄せ。
    Left,
    /// `rn`: 右寄せ (空白で埋める)。
    Right,
    /// `rz`: 右寄せ (0 で埋める)。
    RightZero,
}

/// 解析済みのオプション。
#[derive(Debug)]
pub struct Options {
    pub header: Style,
    pub body: Style,
    pub footer: Style,
    /// 各セクションの最初の番号 (`-v`)。
    pub start: i64,
    /// 番号の増分 (`-i`)。
    pub increment: i64,
    /// セクションごとに番号を戻すか (`-p` で偽)。
    pub renumber: bool,
    /// 何行の空行を 1 行と数えるか (`-l`)。
    pub blank_join: i64,
    /// 番号の後ろの区切り (`-s`)。
    pub separator: Vec<u8>,
    /// 番号の幅 (`-w`)。1 以上 `i32::MAX` 以下。
    pub width: usize,
    pub format: Format,
    /// セクションの区切りの文字 (`-d`)。
    pub section_delim: Vec<u8>,
    /// 入力ファイル (空なら標準入力)。
    pub files: Vec<OsString>,
}

/// 引数解析の結果。
#[derive(Debug)]
pub enum Outcome {
    Run(Options),
    Help,
    Version,
    /// 使い方の誤りがあった (`Try 'nl --help' ...` を出して終了コード 1)。
    Usage,
    /// 数値や正規表現の誤り (`nl: MSG` を出して終了コード 1)。
    Fatal(Vec<u8>),
}

/// 解析の結果と、それまでに出すべきエラーメッセージ (`nl: ` の後ろの部分)。
#[derive(Debug)]
pub struct Parsed {
    pub messages: Vec<Vec<u8>>,
    pub outcome: Outcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Header,
    Body,
    Footer,
    Start,
    Increment,
    NoRenumber,
    JoinBlank,
    Separator,
    Width,
    Format,
    Delimiter,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"h:b:f:v:i:pl:s:w:n:d:"`。
const SHORT_OPTS: [ShortOpt<Opt>; 11] = [
    short(b'h', HasArg::Required, Opt::Header),
    short(b'b', HasArg::Required, Opt::Body),
    short(b'f', HasArg::Required, Opt::Footer),
    short(b'v', HasArg::Required, Opt::Start),
    short(b'i', HasArg::Required, Opt::Increment),
    short(b'p', HasArg::No, Opt::NoRenumber),
    short(b'l', HasArg::Required, Opt::JoinBlank),
    short(b's', HasArg::Required, Opt::Separator),
    short(b'w', HasArg::Required, Opt::Width),
    short(b'n', HasArg::Required, Opt::Format),
    short(b'd', HasArg::Required, Opt::Delimiter),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 13] = [
    long("header-numbering", HasArg::Required, Opt::Header),
    long("body-numbering", HasArg::Required, Opt::Body),
    long("footer-numbering", HasArg::Required, Opt::Footer),
    long("starting-line-number", HasArg::Required, Opt::Start),
    long("line-increment", HasArg::Required, Opt::Increment),
    long("no-renumber", HasArg::No, Opt::NoRenumber),
    long("join-blank-lines", HasArg::Required, Opt::JoinBlank),
    long("number-separator", HasArg::Required, Opt::Separator),
    long("number-width", HasArg::Required, Opt::Width),
    long("number-format", HasArg::Required, Opt::Format),
    long("section-delimiter", HasArg::Required, Opt::Delimiter),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 環境に依存する解析の設定。
#[derive(Clone, Copy, Debug)]
pub struct Env {
    /// 環境変数 `POSIXLY_CORRECT` が設定されている。
    pub posixly_correct: bool,
    /// LC_CTYPE が UTF-8 (引用符の選択と正規表現の解釈に使う)。
    pub utf8: bool,
}

/// 数値の誤りの種類 (gnulib の `xnumtoint` が表示する `errno`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NumError {
    Invalid,
    Overflow,
    OutOfRange,
}

/// glibc の `strtoimax(s, &end, 10)`。(値, 数字を読んだか, 終端の位置, あふれたか)。
fn strtoimax(s: &[u8]) -> (i64, bool, usize, bool) {
    let mut i = 0;
    while matches!(s.get(i), Some(b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')) {
        i += 1;
    }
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
    let digits_start = i;
    // 絶対値を u64 で数え、最後に符号を付けて範囲を確かめる
    let mut mag: u64 = 0;
    let mut overflow = false;
    while let Some(&c) = s.get(i) {
        if !c.is_ascii_digit() {
            break;
        }
        match mag
            .checked_mul(10)
            .and_then(|v| v.checked_add(u64::from(c - b'0')))
        {
            Some(v) => mag = v,
            None => overflow = true,
        }
        i += 1;
    }
    if i == digits_start {
        return (0, false, 0, false);
    }
    let limit = if negative {
        i64::MIN.unsigned_abs()
    } else {
        i64::MAX as u64
    };
    if overflow || mag > limit {
        let v = if negative { i64::MIN } else { i64::MAX };
        return (v, true, i, true);
    }
    let v = if negative {
        0i64.wrapping_sub_unsigned(mag)
    } else {
        mag as i64
    };
    (v, true, i, false)
}

/// gnulib の `xdectoimax(s, min, max, "", ...)` の判定。
fn xdectoimax(s: &[u8], min: i64, max: i64) -> Result<i64, NumError> {
    // C 文字列と同じく NUL 以降は無視する
    let s = &s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())];
    let (v, ok, end, overflow) = strtoimax(s);
    if !ok || end != s.len() {
        // 数字が無い、または後ろに余分な文字がある (接尾辞は許さない)
        return Err(NumError::Invalid);
    }
    if overflow {
        return Err(NumError::Overflow);
    }
    if v < min || max < v {
        // gnulib は int の範囲を目安に、型のあふれと範囲外を区別する
        if v > i64::from(i32::MAX / 2) || v < i64::from(i32::MIN / 2) {
            return Err(NumError::Overflow);
        }
        return Err(NumError::OutOfRange);
    }
    Ok(v)
}

fn number(value: &OsString, min: i64, max: i64, desc: &str, utf8: bool) -> Result<i64, Vec<u8>> {
    let bytes = osstr::to_bytes(value);
    xdectoimax(&bytes, min, max).map_err(|e| {
        let errno = match e {
            NumError::Invalid => None,
            NumError::Overflow => Some(EOVERFLOW_MESSAGE),
            NumError::OutOfRange => Some(ERANGE_MESSAGE),
        };
        error_message_with_errno(desc, &bytes, errno, utf8).into_bytes()
    })
}

/// GNU の `build_type_arg`。`Ok(None)` は不正な方式 (呼び出し側がメッセージを出す)。
fn build_style(value: &[u8], utf8: bool) -> Result<Option<Style>, Vec<u8>> {
    Ok(Some(match value.first() {
        Some(b'a') => Style::All,
        Some(b't') => Style::NonEmpty,
        Some(b'n') => Style::None,
        Some(b'p') => match Regex::new(&value[1..], Syntax::POSIX_BASIC_LENIENT, utf8) {
            Ok(re) => Style::Regex(Box::new(re)),
            Err(e) => return Err(e.to_string().into_bytes()),
        },
        _ => return Ok(None),
    }))
}

/// 引数 (プログラム名を除く) を解析する。
pub fn parse<I>(args: I, env: Env) -> Parsed
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options {
        header: Style::None,
        body: Style::NonEmpty,
        footer: Style::None,
        start: 1,
        increment: 1,
        renumber: true,
        blank_join: 1,
        separator: b"\t".to_vec(),
        width: 6,
        format: Format::Right,
        section_delim: b"\\:".to_vec(),
        files: Vec::new(),
    };
    let mut messages = Vec::new();
    let mut ok = true;
    let done = |messages, outcome| Parsed { messages, outcome };

    let mut parser = Parser::new(args, &SHORT_OPTS, &LONG_OPTS, env.posixly_correct);
    for arg in parser.by_ref() {
        let (opt, value) = match arg {
            Ok(Arg::Operand(file)) => {
                opts.files.push(file);
                continue;
            }
            Ok(Arg::Opt(opt, value)) => (opt, value.unwrap_or_default()),
            Err(UsageError(msg)) => {
                // getopt はメッセージを出して '?' を返し、nl は解析を続ける
                messages.push(msg.into_bytes());
                ok = false;
                continue;
            }
        };
        let bytes = osstr::to_bytes(&value);
        match opt {
            Opt::Header | Opt::Body | Opt::Footer => {
                let style = match build_style(&bytes, env.utf8) {
                    Ok(s) => s,
                    Err(msg) => return done(messages, Outcome::Fatal(msg)),
                };
                let (slot, what) = match opt {
                    Opt::Header => (&mut opts.header, "header"),
                    Opt::Body => (&mut opts.body, "body"),
                    _ => (&mut opts.footer, "footer"),
                };
                match style {
                    Some(s) => *slot = s,
                    None => {
                        messages.push(
                            format!(
                                "invalid {what} numbering style: {}",
                                locale_quote_bytes(&bytes, env.utf8)
                            )
                            .into_bytes(),
                        );
                        ok = false;
                    }
                }
            }
            Opt::Start => match number(
                &value,
                i64::MIN,
                i64::MAX,
                "invalid starting line number",
                env.utf8,
            ) {
                Ok(n) => opts.start = n,
                Err(msg) => return done(messages, Outcome::Fatal(msg)),
            },
            Opt::Increment => match number(
                &value,
                i64::MIN,
                i64::MAX,
                "invalid line number increment",
                env.utf8,
            ) {
                Ok(n) => opts.increment = n,
                Err(msg) => return done(messages, Outcome::Fatal(msg)),
            },
            Opt::NoRenumber => opts.renumber = false,
            Opt::JoinBlank => match number(
                &value,
                1,
                i64::MAX,
                "invalid line number of blank lines",
                env.utf8,
            ) {
                Ok(n) => opts.blank_join = n,
                Err(msg) => return done(messages, Outcome::Fatal(msg)),
            },
            Opt::Separator => opts.separator = bytes.into_owned(),
            Opt::Width => match number(
                &value,
                1,
                i64::from(i32::MAX),
                "invalid line number field width",
                env.utf8,
            ) {
                // 1..=i32::MAX なので usize に収まる
                Ok(n) => opts.width = usize::try_from(n).unwrap_or(usize::MAX),
                Err(msg) => return done(messages, Outcome::Fatal(msg)),
            },
            Opt::Format => match bytes.as_ref() {
                b"ln" => opts.format = Format::Left,
                b"rn" => opts.format = Format::Right,
                b"rz" => opts.format = Format::RightZero,
                _ => {
                    messages.push(
                        format!(
                            "invalid line numbering format: {}",
                            locale_quote_bytes(&bytes, env.utf8)
                        )
                        .into_bytes(),
                    );
                    ok = false;
                }
            },
            Opt::Delimiter => {
                if bytes.len() == 1 || bytes.len() == 2 {
                    // POSIX: 既定の 2 文字の領域を上書きする (1 文字なら 2 文字目は元のまま)。
                    // GNU は前の -d で長い区切り (GNU 拡張) を指定していればその先頭を上書きする
                    let d = &mut opts.section_delim;
                    if d.len() < bytes.len() {
                        d.resize(bytes.len(), 0);
                    }
                    d[..bytes.len()].copy_from_slice(&bytes);
                } else {
                    opts.section_delim = bytes.into_owned();
                }
            }
            Opt::Help => return done(messages, Outcome::Help),
            Opt::Version => return done(messages, Outcome::Version),
        }
    }

    if !ok {
        return done(messages, Outcome::Usage);
    }
    done(messages, Outcome::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENV: Env = Env {
        posixly_correct: false,
        utf8: false,
    };

    fn run_env(args: &[&str], env: Env) -> Parsed {
        parse(args.iter().map(OsString::from), env)
    }

    fn opts(args: &[&str]) -> Options {
        match run_env(args, ENV) {
            Parsed {
                messages,
                outcome: Outcome::Run(o),
            } if messages.is_empty() => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn fatal(args: &[&str]) -> String {
        match run_env(args, ENV).outcome {
            Outcome::Fatal(msg) => String::from_utf8(msg).unwrap(),
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn messages(p: &Parsed) -> Vec<String> {
        p.messages
            .iter()
            .map(|m| String::from_utf8(m.clone()).unwrap())
            .collect()
    }

    #[test]
    fn defaults() {
        let o = opts(&[]);
        assert!(matches!(o.header, Style::None));
        assert!(matches!(o.body, Style::NonEmpty));
        assert!(matches!(o.footer, Style::None));
        assert_eq!((o.start, o.increment, o.blank_join, o.width), (1, 1, 1, 6));
        assert!(o.renumber);
        assert_eq!(o.separator, b"\t");
        assert_eq!(o.format, Format::Right);
        assert_eq!(o.section_delim, b"\\:");
        assert!(o.files.is_empty());
    }

    #[test]
    fn styles_use_first_character() {
        let o = opts(&["-bab", "-h", "txx", "--footer-numbering=nope"]);
        assert!(matches!(o.body, Style::All));
        assert!(matches!(o.header, Style::NonEmpty));
        assert!(matches!(o.footer, Style::None));
        assert!(matches!(opts(&["-bpfoo"]).body, Style::Regex(_)));
    }

    #[test]
    fn invalid_style_and_format_continue() {
        let p = run_env(&["-bx", "-n", "zz", "-hq"], ENV);
        assert!(matches!(p.outcome, Outcome::Usage));
        assert_eq!(
            messages(&p),
            [
                "invalid body numbering style: 'x'",
                "invalid line numbering format: 'zz'",
                "invalid header numbering style: 'q'",
            ]
        );
        // 途中の --help は有効
        let p = run_env(&["-b", "", "--help"], ENV);
        assert!(matches!(p.outcome, Outcome::Help));
        assert_eq!(messages(&p), ["invalid body numbering style: ''"]);
        // getopt の誤りも続ける
        let p = run_env(&["--bogus", "-f", "x"], ENV);
        assert!(matches!(p.outcome, Outcome::Usage));
        assert_eq!(
            messages(&p),
            [
                "unrecognized option '--bogus'",
                "invalid footer numbering style: 'x'"
            ]
        );
    }

    #[test]
    fn numbers() {
        let o = opts(&["-v", "-5", "-i", "+3", "-l", " 2", "-w", "10"]);
        assert_eq!(
            (o.start, o.increment, o.blank_join, o.width),
            (-5, 3, 2, 10)
        );
        assert_eq!(opts(&["-v", "-9223372036854775808"]).start, i64::MIN);
        assert_eq!(opts(&["-w", "2147483647"]).width, 2147483647);
        assert_eq!(fatal(&["-v", "x"]), "invalid starting line number: 'x'");
        assert_eq!(fatal(&["-v", ""]), "invalid starting line number: ''");
        assert_eq!(fatal(&["-i", "1k"]), "invalid line number increment: '1k'");
        assert_eq!(
            fatal(&["-v", "9223372036854775808"]),
            "invalid starting line number: '9223372036854775808': Value too large for defined data type"
        );
        assert_eq!(
            fatal(&["-i", "-99999999999999999999"]),
            "invalid line number increment: '-99999999999999999999': Value too large for defined data type"
        );
        assert_eq!(
            fatal(&["-l", "0"]),
            "invalid line number of blank lines: '0': Numerical result out of range"
        );
        assert_eq!(
            fatal(&["-l", "-9999999999"]),
            "invalid line number of blank lines: '-9999999999': Value too large for defined data type"
        );
        assert_eq!(
            fatal(&["-w", "0"]),
            "invalid line number field width: '0': Numerical result out of range"
        );
        assert_eq!(
            fatal(&["-w", "2147483648"]),
            "invalid line number field width: '2147483648': Value too large for defined data type"
        );
        assert_eq!(
            fatal(&["-w", "99999999999999999999x"]),
            "invalid line number field width: '99999999999999999999x'"
        );
    }

    #[test]
    fn delimiters() {
        assert_eq!(opts(&["-d", "x"]).section_delim, b"x:");
        assert_eq!(opts(&["-d", "xy"]).section_delim, b"xy");
        assert_eq!(opts(&["-d", "abc"]).section_delim, b"abc");
        assert_eq!(opts(&["-d", ""]).section_delim, b"");
        assert_eq!(opts(&["-d", "abc", "-d", "x"]).section_delim, b"xbc");
        assert_eq!(opts(&["-d", "x", "-d", "y"]).section_delim, b"y:");
    }

    #[test]
    fn regex_errors_are_fatal() {
        assert_eq!(fatal(&["-bp\\("]), "Unmatched ( or \\(");
        let p = run_env(&["-bx", "-hp["], ENV);
        assert_eq!(messages(&p), ["invalid body numbering style: 'x'"]);
        assert!(matches!(p.outcome, Outcome::Fatal(_)));
    }

    #[test]
    fn operands_and_posixly_correct() {
        let o = opts(&["a", "-p", "b"]);
        assert!(!o.renumber);
        assert_eq!(o.files, ["a", "b"]);
        let env = Env {
            posixly_correct: true,
            ..ENV
        };
        match run_env(&["a", "-p"], env).outcome {
            Outcome::Run(o) => {
                assert!(o.renumber);
                assert_eq!(o.files, ["a", "-p"]);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}
