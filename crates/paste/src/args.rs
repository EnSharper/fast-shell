//! コマンドライン引数の解析 (GNU coreutils 9.4 の paste.c と同じ解釈)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;

/// 区切りを出力しない位置を表す値 (GNU の `EMPTY_DELIM`)。`-d` の `\0` がこれになる。
pub const EMPTY_DELIM: u8 = 0;

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// 区切りの並び (順に繰り返して使う)。[`EMPTY_DELIM`] は区切りを出力しない。空ではない。
    pub delims: Vec<u8>,
    /// ファイルごとに行をつなげる (`-s`)。
    pub serial: bool,
    /// 行の区切り (`-z` なら NUL)。
    pub line_delim: u8,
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
    /// 使い方の誤り (`Try 'paste --help' ...` を続けて表示する)。
    Usage(UsageError),
    /// 区切りの並びの誤り (メッセージだけを表示する)。
    Fatal(String),
}

impl From<UsageError> for ArgError {
    fn from(e: UsageError) -> Self {
        ArgError::Usage(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Delimiters,
    Serial,
    ZeroTerminated,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"d:sz"`。
const SHORT_OPTS: [ShortOpt<Opt>; 3] = [
    short(b'd', HasArg::Required, Opt::Delimiters),
    short(b's', HasArg::No, Opt::Serial),
    short(b'z', HasArg::No, Opt::ZeroTerminated),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 5] = [
    long("serial", HasArg::No, Opt::Serial),
    long("delimiters", HasArg::Required, Opt::Delimiters),
    long("zero-terminated", HasArg::No, Opt::ZeroTerminated),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のファイル名以降をすべてファイル名として扱う。
/// `utf8` は区切りの並びのエラーメッセージで非 ASCII 文字をそのまま表示するかを決める。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut delim_arg: Vec<u8> = b"\t".to_vec();
    let mut serial = false;
    let mut line_delim = b'\n';
    let mut files = Vec::new();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(file) => files.push(file),
            Arg::Opt(Opt::Delimiters, value) => {
                let value = value.unwrap_or_default();
                let value = osstr::to_bytes(&value);
                // 空の並びは `\0` (区切りなし) と同じ
                delim_arg = if value.is_empty() {
                    b"\\0".to_vec()
                } else {
                    value.into_owned()
                };
            }
            Arg::Opt(Opt::Serial, _) => serial = true,
            Arg::Opt(Opt::ZeroTerminated, _) => line_delim = 0,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    if files.is_empty() {
        files.push(OsString::from("-"));
    }
    let delims = collapse_escapes(&delim_arg).ok_or_else(|| {
        ArgError::Fatal(format!(
            "delimiter list ends with an unescaped backslash: {}",
            c_maybe_quote(&delim_arg, utf8)
        ))
    })?;
    Ok(Command::Run(Options {
        delims,
        serial,
        line_delim,
        files,
    }))
}

/// 区切りの並びのエスケープを展開する (GNU の `collapse_escapes`)。
///
/// `\0` は [`EMPTY_DELIM`] (区切りなし)、`\b` `\f` `\n` `\r` `\t` `\v` `\\` は対応する文字、
/// それ以外の `\X` は `X` になる。末尾が対になっていない `\` なら `None`。
/// 引数は C の文字列なので、途中の NUL (Windows で渡されうる) より後ろは無視する。
pub fn collapse_escapes(arg: &[u8]) -> Option<Vec<u8>> {
    let arg = arg.split(|&c| c == 0).next().unwrap_or_default();
    let mut out = Vec::with_capacity(arg.len());
    let mut iter = arg.iter();
    while let Some(&c) = iter.next() {
        if c != b'\\' {
            out.push(c);
            continue;
        }
        let escaped = match iter.next()? {
            b'0' => EMPTY_DELIM,
            b'b' => 0x08,
            b'f' => 0x0c,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'v' => 0x0b,
            &other => other,
        };
        out.push(escaped);
    }
    Some(out)
}

/// gnulib の `quotearg_n_style_colon (0, c_maybe_quoting_style, s)`。
///
/// 制御文字・`"`・`:` (UTF-8 でなければ非 ASCII のバイトも) を含む場合だけ `"…"` で囲み、
/// その中では `\` `"` と制御文字を C 言語の形式 (`\\` `\"` `\n` `\001`) でエスケープする。
/// 囲まない場合は `\` もそのまま表示する。
pub fn c_maybe_quote(s: &[u8], utf8: bool) -> String {
    // (テキスト, エスケープが必要なバイト列か)
    let mut units: Vec<(&[u8], bool)> = Vec::new();
    let mut rest = s;
    while let Some(&c) = rest.first() {
        if c.is_ascii() {
            units.push((&rest[..1], c < 0x20 || c == 0x7f));
            rest = &rest[1..];
            continue;
        }
        if utf8 {
            let len = utf8_char_len(rest);
            if len > 0 {
                let ch = std::str::from_utf8(&rest[..len])
                    .ok()
                    .and_then(|t| t.chars().next());
                let printable = ch.is_some_and(|ch| !ch.is_control());
                units.push((&rest[..len], !printable));
                rest = &rest[len..];
                continue;
            }
        }
        units.push((&rest[..1], true));
        rest = &rest[1..];
    }
    let needs_quote = units.iter().any(|&(t, esc)| esc || t == b"\"" || t == b":");
    let mut out = String::with_capacity(s.len() + 2);
    if !needs_quote {
        for (t, _) in units {
            out.push_str(std::str::from_utf8(t).unwrap_or_default());
        }
        return out;
    }
    out.push('"');
    for (t, esc) in units {
        if esc {
            for &b in t {
                match b {
                    0x07 => out.push_str("\\a"),
                    0x08 => out.push_str("\\b"),
                    b'\t' => out.push_str("\\t"),
                    b'\n' => out.push_str("\\n"),
                    0x0b => out.push_str("\\v"),
                    0x0c => out.push_str("\\f"),
                    b'\r' => out.push_str("\\r"),
                    _ => out.push_str(&format!("\\{b:03o}")),
                }
            }
        } else if t == b"\\" || t == b"\"" {
            out.push('\\');
            out.push(char::from(t[0]));
        } else {
            out.push_str(std::str::from_utf8(t).unwrap_or_default());
        }
    }
    out.push('"');
    out
}

/// `s` の先頭が正しい UTF-8 の文字ならその長さ、そうでなければ 0。
fn utf8_char_len(s: &[u8]) -> usize {
    let len = match s[0] {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return 0,
    };
    match s.get(..len) {
        Some(head) if std::str::from_utf8(head).is_ok() => len,
        _ => 0,
    }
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
        let o = opts(&[]);
        assert_eq!(o.delims, b"\t");
        assert!(!o.serial);
        assert_eq!(o.line_delim, b'\n');
        assert_eq!(o.files, ["-"]);
        let o = opts(&["-sz", "a", "--delim=:", "b"]);
        assert!(o.serial);
        assert_eq!(o.line_delim, 0);
        assert_eq!(o.delims, b":");
        assert_eq!(o.files, ["a", "b"]);
        assert_eq!(opts(&["-d", ""]).delims, [EMPTY_DELIM]);
    }

    #[test]
    fn escapes() {
        assert_eq!(
            collapse_escapes(br"a\0\b\f\n\r\t\v\\\q").unwrap(),
            b"a\0\x08\x0c\n\r\t\x0b\\q"
        );
        assert_eq!(collapse_escapes(b"\\"), None);
        assert_eq!(collapse_escapes(br"ab\"), None);
        assert_eq!(collapse_escapes(br"ab\\").unwrap(), b"ab\\");
        assert_eq!(collapse_escapes(b"a\0\\"), Some(b"a".to_vec()));
    }

    #[test]
    fn unescaped_backslash_message() {
        let msg = |arg: &[u8], utf8: bool| c_maybe_quote(arg, utf8);
        assert_eq!(msg(br"a\", false), r"a\");
        assert_eq!(msg(br"it's\", false), r"it's\");
        assert_eq!(msg(br"a:b\", false), r#""a:b\\""#);
        assert_eq!(msg(b"q\"\\", false), r#""q\"\\""#);
        assert_eq!(
            msg(b"\x07\x08\x0c\r\x0b\t\n\\", false),
            r#""\a\b\f\r\v\t\n\\""#
        );
        assert_eq!(msg(b"\x01\x7f\xff\\", true), r#""\001\177\377\\""#);
        assert_eq!(msg("é\\".as_bytes(), true), "é\\");
        assert_eq!(msg("é\\".as_bytes(), false), r#""\303\251\\""#);
        match run(&["-d", r"x\"]) {
            Err(ArgError::Fatal(m)) => {
                assert_eq!(m, r"delimiter list ends with an unescaped backslash: x\");
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn option_errors_and_help() {
        assert_eq!(
            run(&["-x"]),
            Err(ArgError::Usage(UsageError("invalid option -- 'x'".into())))
        );
        assert_eq!(
            run(&["-d"]),
            Err(ArgError::Usage(UsageError(
                "option requires an argument -- 'd'".into()
            )))
        );
        // 区切りの並びの誤りより先にヘルプを処理する
        assert_eq!(run(&["-d", "\\", "--help"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
    }
}
