//! コマンドライン引数の解析 (GNU coreutils 9.4 の numfmt.c の `main` と
//! `parse_format_string` と同じ解釈)。

use std::ffi::OsString;

use fsh_common::argmatch::xargmatch;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;
use fsh_common::xstrtol::{self, Status};

use crate::fields::{self, Range};

/// 単位の種類 (GNU の `enum scale_type`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    None,
    Auto,
    Si,
    Iec,
    IecI,
}

/// 丸めの方法 (GNU の `enum round_type`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Round {
    Ceiling,
    Floor,
    FromZero,
    ToZero,
    Nearest,
}

/// 不正な数値の扱い (GNU の `enum inval_type`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalid {
    Abort,
    Fail,
    Warn,
    Ignore,
}

const SCALE_FROM: &[(&str, Scale)] = &[
    ("none", Scale::None),
    ("auto", Scale::Auto),
    ("si", Scale::Si),
    ("iec", Scale::Iec),
    ("iec-i", Scale::IecI),
];

const SCALE_TO: &[(&str, Scale)] = &[
    ("none", Scale::None),
    ("si", Scale::Si),
    ("iec", Scale::Iec),
    ("iec-i", Scale::IecI),
];

const ROUND: &[(&str, Round)] = &[
    ("up", Round::Ceiling),
    ("down", Round::Floor),
    ("from-zero", Round::FromZero),
    ("towards-zero", Round::ToZero),
    ("nearest", Round::Nearest),
];

const INVALID: &[(&str, Invalid)] = &[
    ("abort", Invalid::Abort),
    ("fail", Invalid::Fail),
    ("warn", Invalid::Warn),
    ("ignore", Invalid::Ignore),
];

/// 解析済みのオプション。
#[derive(Debug)]
pub struct Options {
    pub scale_from: Scale,
    pub scale_to: Scale,
    pub round: Round,
    pub invalid: Invalid,
    pub suffix: Option<Vec<u8>>,
    pub from_unit: u64,
    pub to_unit: u64,
    pub grouping: bool,
    /// 埋める幅 (0 なら埋めない)。
    pub padding_width: u64,
    /// 左寄せにするか (`--padding` が負、または `--format=%-Nf`)。
    pub pad_left: bool,
    /// `--format=%0Nf` の幅 (0 なら無し)。
    pub zero_padding_width: u64,
    /// `--format=%.Nf` の精度。
    pub user_precision: Option<u64>,
    /// `--format` の前置き・後置き。
    pub format_prefix: Vec<u8>,
    pub format_suffix: Vec<u8>,
    /// `--field` の範囲 (`None` なら 1 番目のフィールドだけ)。
    pub fields: Option<Vec<Range>>,
    /// フィールドの区切り (`None` なら空白)。
    pub delimiter: Option<u8>,
    pub line_delim: u8,
    pub debug: bool,
    pub header: u64,
    /// 変換する数値 (コマンドライン引数)。
    pub operands: Vec<OsString>,
    /// 解析中に出力する `--debug` の警告。
    pub warnings: Vec<String>,
}

/// 引数解析の結果。
#[derive(Debug)]
pub enum Command {
    Run(Box<Options>),
    Help,
    Version,
}

/// 引数のエラー。
#[derive(Debug, PartialEq, Eq)]
pub enum ArgError {
    /// 使い方の誤り (`Try 'numfmt --help' ...` を続けて表示する)。
    Usage(UsageError),
    /// メッセージだけを表示して終了コード 1 で終了する。`warnings` は先に表示する。
    Fatal { warnings: Vec<String>, msg: String },
}

impl From<UsageError> for ArgError {
    fn from(e: UsageError) -> Self {
        ArgError::Usage(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    From,
    FromUnit,
    To,
    ToUnit,
    Round,
    Padding,
    Suffix,
    Grouping,
    Delimiter,
    Field,
    Debug,
    DevDebug,
    Header,
    Format,
    Invalid,
    Zero,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"d:z"`。
const SHORT_OPTS: [ShortOpt<Opt>; 2] = [
    short(b'd', HasArg::Required, Opt::Delimiter),
    short(b'z', HasArg::No, Opt::Zero),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 18] = [
    long("from", HasArg::Required, Opt::From),
    long("from-unit", HasArg::Required, Opt::FromUnit),
    long("to", HasArg::Required, Opt::To),
    long("to-unit", HasArg::Required, Opt::ToUnit),
    long("round", HasArg::Required, Opt::Round),
    long("padding", HasArg::Required, Opt::Padding),
    long("suffix", HasArg::Required, Opt::Suffix),
    long("grouping", HasArg::No, Opt::Grouping),
    long("delimiter", HasArg::Required, Opt::Delimiter),
    long("field", HasArg::Required, Opt::Field),
    long("debug", HasArg::No, Opt::Debug),
    long("-debug", HasArg::No, Opt::DevDebug),
    long("header", HasArg::Optional, Opt::Header),
    long("format", HasArg::Required, Opt::Format),
    long("invalid", HasArg::Required, Opt::Invalid),
    long("zero-terminated", HasArg::No, Opt::Zero),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut o = Options {
        scale_from: Scale::None,
        scale_to: Scale::None,
        round: Round::FromZero,
        invalid: Invalid::Abort,
        suffix: None,
        from_unit: 1,
        to_unit: 1,
        grouping: false,
        padding_width: 0,
        pad_left: false,
        zero_padding_width: 0,
        user_precision: None,
        format_prefix: Vec::new(),
        format_suffix: Vec::new(),
        fields: None,
        delimiter: None,
        line_delim: b'\n',
        debug: false,
        header: 0,
        operands: Vec::new(),
        warnings: Vec::new(),
    };
    let mut format: Option<Vec<u8>> = None;
    let fatal = |msg: String| ArgError::Fatal {
        warnings: Vec::new(),
        msg,
    };
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let (opt, value) = match arg? {
            Arg::Operand(s) => {
                o.operands.push(s);
                continue;
            }
            Arg::Opt(opt, value) => (opt, value),
        };
        let value = value.map(|v| osstr::to_bytes(&v).into_owned());
        let v = value.as_deref().unwrap_or_default();
        match opt {
            Opt::From => o.scale_from = xargmatch("--from", v, SCALE_FROM, utf8)?,
            Opt::FromUnit => o.from_unit = unit_to_umax(v, utf8).map_err(fatal)?,
            Opt::To => o.scale_to = xargmatch("--to", v, SCALE_TO, utf8)?,
            Opt::ToUnit => o.to_unit = unit_to_umax(v, utf8).map_err(fatal)?,
            Opt::Round => o.round = xargmatch("--round", v, ROUND, utf8)?,
            Opt::Grouping => o.grouping = true,
            Opt::Padding => {
                let r = xstrtol::xstrtoimax(v, Some(""));
                if r.status != Status::Ok || r.value == 0 || r.value == i64::MIN {
                    return Err(fatal(format!(
                        "invalid padding value {}",
                        locale_quote_bytes(v, utf8)
                    )));
                }
                // GNU は負の値のときだけ左寄せにし、後から正の値を指定しても右寄せに戻さない
                if r.value < 0 {
                    o.pad_left = true;
                }
                o.padding_width = r.value.unsigned_abs();
            }
            Opt::Field => {
                if o.fields.is_some() {
                    return Err(fatal("multiple field specifications".to_owned()));
                }
                o.fields = Some(fields::parse(v, utf8).map_err(UsageError)?);
            }
            Opt::Delimiter => {
                if v.len() > 1 && v[0] != 0 {
                    return Err(fatal("the delimiter must be a single character".to_owned()));
                }
                o.delimiter = Some(v.first().copied().unwrap_or(0));
            }
            Opt::Zero => o.line_delim = 0,
            Opt::Suffix => o.suffix = Some(until_nul(v).to_vec()),
            Opt::Debug | Opt::DevDebug => o.debug = true,
            Opt::Header => {
                o.header = match &value {
                    None => 1,
                    Some(s) => {
                        let r = xstrtol::xstrtoumax(s, Some(""));
                        if r.status != Status::Ok || r.value == 0 {
                            return Err(fatal(format!(
                                "invalid header value {}",
                                locale_quote_bytes(s, utf8)
                            )));
                        }
                        r.value
                    }
                }
            }
            Opt::Format => format = Some(until_nul(v).to_vec()),
            Opt::Invalid => o.invalid = xargmatch("--invalid", v, INVALID, utf8)?,
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }

    if format.is_some() && o.grouping {
        return Err(fatal(
            "--grouping cannot be combined with --format".to_owned(),
        ));
    }
    if o.debug
        && o.scale_from == Scale::None
        && o.scale_to == Scale::None
        && !o.grouping
        && o.padding_width == 0
        && format.is_none()
    {
        o.warnings.push("no conversion option specified".to_owned());
    }
    if let Some(fmt) = &format {
        if let Err(msg) = parse_format(fmt, &mut o, utf8) {
            return Err(ArgError::Fatal {
                warnings: std::mem::take(&mut o.warnings),
                msg,
            });
        }
    }
    if o.grouping {
        if o.scale_to != Scale::None {
            return Err(ArgError::Fatal {
                warnings: std::mem::take(&mut o.warnings),
                msg: "grouping cannot be combined with --to".to_owned(),
            });
        }
        // 対応するロケール (C / POSIX / C.UTF-8) には桁区切りが無い
        if o.debug {
            o.warnings
                .push("grouping has no effect in this locale".to_owned());
        }
    }
    if o.debug && o.header != 0 && !o.operands.is_empty() {
        o.warnings
            .push("--header ignored with command-line input".to_owned());
    }
    Ok(Command::Run(Box::new(o)))
}

/// C の文字列として見た部分 (NUL より前)。
fn until_nul(s: &[u8]) -> &[u8] {
    s.iter().position(|&b| b == 0).map_or(s, |n| &s[..n])
}

/// GNU の `unit_to_umax`。`K` は 1000、`Ki` は 1024、`KiB` は不正。
fn unit_to_umax(s: &[u8], utf8: bool) -> Result<u64, String> {
    let s0 = until_nul(s);
    let mut t = s0.to_vec();
    let mut suffixes = "KMGTPEZYRQ";
    if let Some(&last) = t.last() {
        if !last.is_ascii_digit() {
            let n = t.len();
            if last == b'i' && n >= 2 && !t[n - 2].is_ascii_digit() {
                t.pop();
            } else {
                t.push(b'B');
                suffixes = "0KMGTPEZYRQ";
            }
        }
    }
    let r = xstrtol::xstrtoumax(&t, Some(suffixes));
    if r.status != Status::Ok || r.end != t.len() || r.value == 0 {
        return Err(format!(
            "invalid unit size: {}",
            locale_quote_bytes(s0, utf8)
        ));
    }
    Ok(r.value)
}

/// GNU の `parse_format_string`。
fn parse_format(fmt: &[u8], o: &mut Options, utf8: bool) -> Result<(), String> {
    let at = |i: usize| fmt.get(i).copied().unwrap_or(0);
    let q = || locale_quote_bytes(fmt, utf8);
    let mut i = 0;
    let mut prefix_len = 0;
    while !(at(i) == b'%' && at(i + 1) != b'%') {
        if at(i) == 0 {
            return Err(format!("format {} has no % directive", q()));
        }
        prefix_len += 1;
        i += usize::from(at(i) == b'%') + 1;
    }
    i += 1;
    let mut zero_padding = false;
    loop {
        let skip = fmt[i.min(fmt.len())..]
            .iter()
            .take_while(|&&b| b == b' ')
            .count();
        i += skip;
        if at(i) == b'\'' {
            o.grouping = true;
            i += 1;
        } else if at(i) == b'0' {
            zero_padding = true;
            i += 1;
        } else if skip == 0 {
            break;
        }
    }
    let rest = &fmt[i.min(fmt.len())..];
    let r = xstrtol::strtoimax(rest, 10);
    if r.overflow || r.value == i64::MIN {
        return Err(format!("invalid format {} (width overflow)", q()));
    }
    let pad = r.value;
    if r.end != 0 && pad != 0 {
        if o.debug && o.padding_width != 0 && !(zero_padding && pad > 0) {
            o.warnings
                .push("--format padding overriding --padding".to_owned());
        }
        if pad < 0 {
            o.pad_left = true;
            o.padding_width = pad.unsigned_abs();
        } else if zero_padding {
            o.zero_padding_width = pad.unsigned_abs();
        } else {
            o.padding_width = pad.unsigned_abs();
        }
    }
    i += r.end;
    if at(i) == 0 {
        return Err(format!("format {} ends in %", q()));
    }
    if at(i) == b'.' {
        i += 1;
        let rest = &fmt[i.min(fmt.len())..];
        let r = xstrtol::strtoimax(rest, 10);
        if r.overflow || r.value < 0 || at(i) == b' ' || at(i) == b'\t' || at(i) == b'+' {
            return Err(format!("invalid precision in format {}", q()));
        }
        o.user_precision = Some(r.value.unsigned_abs());
        i += r.end;
    }
    if at(i) != b'f' {
        return Err(format!(
            "invalid format {}, directive must be %[0]['][-][N][.][N]f",
            q()
        ));
    }
    i += 1;
    let suffix_pos = i;
    while at(i) != 0 {
        if at(i) == b'%' && at(i + 1) != b'%' {
            return Err(format!("format {} has too many % directives", q()));
        }
        i += usize::from(at(i) == b'%') + 1;
    }
    o.format_prefix = fmt[..prefix_len].to_vec();
    o.format_suffix = fmt[suffix_pos.min(fmt.len())..].to_vec();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, ArgError> {
        parse(args.iter().map(OsString::from), false, false)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => *o,
            other => panic!("{other:?}"),
        }
    }

    fn fatal(args: &[&str]) -> String {
        match run(args) {
            Err(ArgError::Fatal { msg, .. }) => msg,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn units() {
        assert_eq!(unit_to_umax(b"1K", false), Ok(1000));
        assert_eq!(unit_to_umax(b"1Ki", false), Ok(1024));
        assert_eq!(unit_to_umax(b"K", false), Ok(1000));
        assert!(unit_to_umax(b"1KiB", false).is_err());
        assert!(unit_to_umax(b"0", false).is_err());
        assert_eq!(unit_to_umax(b"12", false), Ok(12));
    }

    #[test]
    fn format() {
        let o = opts(&["--format=a%'010.3fb"]);
        assert!(o.grouping);
        assert_eq!(o.zero_padding_width, 10);
        assert_eq!(o.user_precision, Some(3));
        assert_eq!(o.format_prefix, b"a");
        assert_eq!(o.format_suffix, b"b");
        let o = opts(&["--format=%-5f"]);
        assert!(o.pad_left);
        assert_eq!(o.padding_width, 5);
        assert_eq!(fatal(&["--format=abc"]), "format 'abc' has no % directive");
        assert_eq!(fatal(&["--format=%"]), "format '%' ends in %");
        assert_eq!(
            fatal(&["--format=%d"]),
            "invalid format '%d', directive must be %[0]['][-][N][.][N]f"
        );
        assert_eq!(
            fatal(&["--format=%f%f"]),
            "format '%f%f' has too many % directives"
        );
        assert_eq!(
            fatal(&["--format=%.-1f"]),
            "invalid precision in format '%.-1f'"
        );
    }

    #[test]
    fn errors() {
        assert_eq!(fatal(&["--padding=0"]), "invalid padding value '0'");
        assert_eq!(fatal(&["--header=0"]), "invalid header value '0'");
        assert_eq!(
            fatal(&["-d", "ab"]),
            "the delimiter must be a single character"
        );
        assert_eq!(
            fatal(&["--field=1", "--field=2"]),
            "multiple field specifications"
        );
        assert_eq!(
            fatal(&["--grouping", "--to=si"]),
            "grouping cannot be combined with --to"
        );
    }
}
