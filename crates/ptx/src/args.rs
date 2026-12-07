//! コマンドライン引数の解析 (GNU ptx の `main` の解析ループと同じ規則)。
//!
//! GNU ptx は `getopt` の誤り (不明なオプション等) と `--format` の誤りでは、メッセージと
//! `Try 'ptx --help' ...` を出してすぐに終了する。`-g` `-w` の数値の誤りはメッセージだけを
//! 出して終了する。

use std::ffi::OsString;

use fsh_common::argmatch::xargmatch;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;
use fsh_common::xstrtol::{xstrtoimax_base, Status};

/// 出力の形式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// 端末向け (GNU 拡張モードの既定)。
    Dumb,
    /// roff の命令 (`-O`。伝統モードの既定)。
    Roff,
    /// TeX の命令 (`-T`)。
    Tex,
}

/// 解析済みのオプション。
#[derive(Debug)]
pub struct Options {
    /// GNU 拡張モード (`-G` で偽)。
    pub gnu_extensions: bool,
    /// `-A`
    pub auto_reference: bool,
    /// `-r`
    pub input_reference: bool,
    /// `-R`
    pub right_reference: bool,
    /// `-w` (既定 72)。
    pub line_width: i64,
    /// `-g` (既定 3)。
    pub gap_size: i64,
    /// `-F` (エスケープを解釈した後。NUL より後ろは捨てる)。
    pub truncation: Vec<u8>,
    /// `-M` (既定 `xx`)。
    pub macro_name: Vec<u8>,
    /// `-O` `-T` `--format` (指定が無ければ `None`)。
    pub format: Option<Format>,
    /// `-f`
    pub ignore_case: bool,
    /// `-b`
    pub break_file: Option<OsString>,
    /// `-i`
    pub ignore_file: Option<OsString>,
    /// `-o`
    pub only_file: Option<OsString>,
    /// `-S` (エスケープを解釈した後。指定が無ければ `None`)。
    pub sentence_regex: Option<Vec<u8>>,
    /// `-W` (エスケープを解釈した後。空なら `None`)。
    pub word_regex: Option<Vec<u8>>,
    /// オペランド。
    pub operands: Vec<OsString>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            gnu_extensions: true,
            auto_reference: false,
            input_reference: false,
            right_reference: false,
            line_width: 72,
            gap_size: 3,
            truncation: b"/".to_vec(),
            macro_name: b"xx".to_vec(),
            format: None,
            ignore_case: false,
            break_file: None,
            ignore_file: None,
            only_file: None,
            sentence_regex: None,
            word_regex: None,
            operands: Vec::new(),
        }
    }
}

/// 引数解析の結果。
#[derive(Debug)]
pub enum Outcome {
    Run(Box<Options>),
    Help,
    Version,
    /// 使い方の誤り (`ptx: MSG` と `Try 'ptx --help' ...` を出して終了コード 1)。
    Usage(UsageError),
    /// 数値の誤り (`ptx: MSG` を出して終了コード 1)。
    Fatal(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Auto,
    Truncation,
    Traditional,
    Macro,
    Roff,
    RightRefs,
    Sentence,
    Tex,
    Word,
    Break,
    IgnoreFile,
    IgnoreCase,
    Gap,
    OnlyFile,
    Typeset,
    References,
    Width,
    Format,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"AF:GM:ORS:TW:b:i:fg:o:trw:"`。
const SHORT_OPTS: [ShortOpt<Opt>; 17] = [
    short(b'A', HasArg::No, Opt::Auto),
    short(b'F', HasArg::Required, Opt::Truncation),
    short(b'G', HasArg::No, Opt::Traditional),
    short(b'M', HasArg::Required, Opt::Macro),
    short(b'O', HasArg::No, Opt::Roff),
    short(b'R', HasArg::No, Opt::RightRefs),
    short(b'S', HasArg::Required, Opt::Sentence),
    short(b'T', HasArg::No, Opt::Tex),
    short(b'W', HasArg::Required, Opt::Word),
    short(b'b', HasArg::Required, Opt::Break),
    short(b'i', HasArg::Required, Opt::IgnoreFile),
    short(b'f', HasArg::No, Opt::IgnoreCase),
    short(b'g', HasArg::Required, Opt::Gap),
    short(b'o', HasArg::Required, Opt::OnlyFile),
    short(b't', HasArg::No, Opt::Typeset),
    short(b'r', HasArg::No, Opt::References),
    short(b'w', HasArg::Required, Opt::Width),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 18] = [
    long("auto-reference", HasArg::No, Opt::Auto),
    long("break-file", HasArg::Required, Opt::Break),
    long("flag-truncation", HasArg::Required, Opt::Truncation),
    long("ignore-case", HasArg::No, Opt::IgnoreCase),
    long("gap-size", HasArg::Required, Opt::Gap),
    long("ignore-file", HasArg::Required, Opt::IgnoreFile),
    long("macro-name", HasArg::Required, Opt::Macro),
    long("only-file", HasArg::Required, Opt::OnlyFile),
    long("references", HasArg::No, Opt::References),
    long("right-side-refs", HasArg::No, Opt::RightRefs),
    long("format", HasArg::Required, Opt::Format),
    long("sentence-regexp", HasArg::Required, Opt::Sentence),
    long("traditional", HasArg::No, Opt::Traditional),
    long("typeset-mode", HasArg::No, Opt::Typeset),
    long("width", HasArg::Required, Opt::Width),
    long("word-regexp", HasArg::Required, Opt::Word),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

const FORMATS: [(&str, Format); 2] = [("roff", Format::Roff), ("tex", Format::Tex)];

/// 16 進数の 1 桁の値 (GNU の `HEXTOBIN`)。
fn hex_value(c: u8) -> u32 {
    match c {
        b'a'..=b'f' => u32::from(c - b'a') + 10,
        b'A'..=b'F' => u32::from(c - b'A') + 10,
        _ => u32::from(c - b'0'),
    }
}

/// GNU の `unescape_string`。結果は C 文字列として扱われるので、最初の NUL より後ろは捨てる。
pub fn unescape(s: &[u8]) -> Vec<u8> {
    // C の引数は NUL を含まないが、念のため NUL で切る
    let s = &s[..memchr::memchr(0, s).unwrap_or(s.len())];
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c != b'\\' {
            out.push(c);
            i += 1;
            continue;
        }
        i += 1;
        let Some(&e) = s.get(i) else {
            // 末尾の `\` は捨てる
            break;
        };
        match e {
            b'x' => {
                i += 1;
                let mut value = 0u32;
                let mut len = 0;
                while len < 3 && s.get(i).is_some_and(u8::is_ascii_hexdigit) {
                    value = value * 16 + hex_value(s[i]);
                    len += 1;
                    i += 1;
                }
                if len == 0 {
                    out.extend_from_slice(b"\\x");
                } else {
                    // `char` への代入なので下位 8 ビット
                    out.push(value as u8);
                }
            }
            b'0' => {
                i += 1;
                let mut value = 0u32;
                let mut len = 0;
                while len < 3 && s.get(i).is_some_and(|c| (b'0'..=b'7').contains(c)) {
                    value = value * 8 + u32::from(s[i] - b'0');
                    len += 1;
                    i += 1;
                }
                out.push(value as u8);
            }
            b'a' | b'b' | b'f' | b'n' | b'r' | b't' | b'v' => {
                out.push(match e {
                    b'a' => 7,
                    b'b' => 8,
                    b'f' => 12,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    _ => 11,
                });
                i += 1;
            }
            b'c' => break,
            _ => {
                out.push(b'\\');
                out.push(e);
                i += 1;
            }
        }
    }
    // 生成した NUL で C 文字列は終わる
    if let Some(n) = memchr::memchr(0, &out) {
        out.truncate(n);
    }
    out
}

/// `-g` `-w` の値 (GNU の `xstrtoimax (optarg, nullptr, 0, &tmp, "")` と `0 < tmp <= PTRDIFF_MAX`)。
fn width_value(s: &[u8]) -> Option<i64> {
    let r = xstrtoimax_base(s, 0, Some(""));
    // 32 ビットのターゲットでは PTRDIFF_MAX が小さい
    let max = i64::try_from(isize::MAX).unwrap_or(i64::MAX);
    (r.status == Status::Ok && 0 < r.value && r.value <= max).then_some(r.value)
}

/// 引数 (プログラム名を除く) を解析する。`utf8` は引用符の選択に使う。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Outcome
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options::default();
    let mut parser = Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct);
    for arg in parser.by_ref() {
        let (opt, value) = match arg {
            Ok(Arg::Operand(file)) => {
                opts.operands.push(file);
                continue;
            }
            Ok(Arg::Opt(opt, value)) => (opt, value.unwrap_or_default()),
            Err(e) => return Outcome::Usage(e),
        };
        let bytes = osstr::to_bytes(&value);
        match opt {
            Opt::Traditional => opts.gnu_extensions = false,
            Opt::Break => opts.break_file = Some(value),
            Opt::IgnoreCase => opts.ignore_case = true,
            Opt::Gap => match width_value(&bytes) {
                Some(v) => opts.gap_size = v,
                None => {
                    return Outcome::Fatal(format!(
                        "invalid gap width: {}",
                        locale_quote_bytes(&bytes, utf8)
                    ))
                }
            },
            Opt::IgnoreFile => opts.ignore_file = Some(value),
            Opt::OnlyFile => opts.only_file = Some(value),
            Opt::References => opts.input_reference = true,
            Opt::Typeset => {}
            Opt::Width => match width_value(&bytes) {
                Some(v) => opts.line_width = v,
                None => {
                    return Outcome::Fatal(format!(
                        "invalid line width: {}",
                        locale_quote_bytes(&bytes, utf8)
                    ))
                }
            },
            Opt::Auto => opts.auto_reference = true,
            Opt::Truncation => opts.truncation = unescape(&bytes),
            Opt::Macro => {
                let b = &bytes[..memchr::memchr(0, &bytes).unwrap_or(bytes.len())];
                opts.macro_name = b.to_vec();
            }
            Opt::Roff => opts.format = Some(Format::Roff),
            Opt::RightRefs => opts.right_reference = true,
            Opt::Sentence => opts.sentence_regex = Some(unescape(&bytes)),
            Opt::Tex => opts.format = Some(Format::Tex),
            Opt::Word => {
                let w = unescape(&bytes);
                opts.word_regex = (!w.is_empty()).then_some(w);
            }
            Opt::Format => match xargmatch("--format", &bytes, &FORMATS, utf8) {
                Ok(f) => opts.format = Some(f),
                Err(e) => return Outcome::Usage(e),
            },
            Opt::Help => return Outcome::Help,
            Opt::Version => return Outcome::Version,
        }
    }
    Outcome::Run(Box::new(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Outcome {
        parse(args.iter().map(OsString::from), false, false)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Outcome::Run(o) => *o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn unescape_sequences() {
        assert_eq!(unescape(b"a\\tb\\n"), b"a\tb\n");
        assert_eq!(unescape(b"\\x41\\x4a4\\xg"), b"A\xa4\\xg");
        assert_eq!(unescape(b"\\x141"), b"A");
        assert_eq!(unescape(b"\\0101\\07"), b"A\x07");
        assert_eq!(unescape(b"ab\\cde"), b"ab");
        assert_eq!(unescape(b"a\\"), b"a");
        assert_eq!(unescape(b"a\\qb\\\\"), b"a\\qb\\\\");
        assert_eq!(unescape(b"a\\0b"), b"a");
        assert_eq!(unescape(b"a\\x00b"), b"a\x0b");
        assert_eq!(unescape(b"a\\x0gb"), b"a");
        assert_eq!(unescape(b"\\a\\b\\f\\v\\r"), b"\x07\x08\x0c\x0b\r");
    }

    #[test]
    fn widths() {
        let o = opts(&["-w", "0x10", "-g", "010"]);
        assert_eq!((o.line_width, o.gap_size), (16, 8));
        assert_eq!(opts(&["-w", " +5"]).line_width, 5);
        for bad in ["0", "-1", "1k", "", "x", "99999999999999999999"] {
            match run(&["-w", bad]) {
                Outcome::Fatal(m) => assert_eq!(m, format!("invalid line width: '{bad}'")),
                other => panic!("unexpected: {other:?}"),
            }
        }
        match run(&["-g0"]) {
            Outcome::Fatal(m) => assert_eq!(m, "invalid gap width: '0'"),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn options() {
        let o = opts(&["-G", "-AfrRt", "-F", "", "-M", "yy", "-W", "\\c", "a"]);
        assert!(!o.gnu_extensions && o.auto_reference && o.ignore_case);
        assert!(o.input_reference && o.right_reference);
        assert!(o.truncation.is_empty());
        assert_eq!(o.macro_name, b"yy");
        assert_eq!(o.word_regex, None);
        assert_eq!(o.operands, ["a"]);
        assert_eq!(opts(&["--format=t"]).format, Some(Format::Tex));
        assert_eq!(opts(&["-T", "-O"]).format, Some(Format::Roff));
        assert_eq!(opts(&["-S", ""]).sentence_regex, Some(Vec::new()));
        match run(&["--format=x"]) {
            Outcome::Usage(e) => assert_eq!(
                e.0,
                "invalid argument 'x' for '--format'\nValid arguments are:\n  - 'roff'\n  - 'tex'"
            ),
            other => panic!("unexpected: {other:?}"),
        }
    }
}
