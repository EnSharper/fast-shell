//! コマンドライン引数の解析 (GNU coreutils 9.4 の od.c と同じ解釈)。
//!
//! GNU はオプションを 1 つ読むごとに処理し、`-t` の誤りはメッセージを出して続行し、
//! `-A` や数値の誤りはその場で終了する。同じ順序でメッセージが出るように、
//! 解析しながら標準エラーに出力する。

use std::ffi::OsString;

use fsh_common::argmatch::xargmatch;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;
use fsh_common::xstrtol::{self, Status};

use crate::spec::{decode_format_string, Spec};

/// アドレスの形式 (`-A`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Radix {
    /// 基数と桁数。
    Std { base: u32, pad: usize },
    /// アドレスを表示しない (`-A n`)。
    None,
}

/// 解析済みのオプション。
#[derive(Debug)]
pub struct Options {
    pub specs: Vec<Spec>,
    pub radix: Radix,
    pub skip: u64,
    /// `-N` の値。
    pub limit: Option<u64>,
    /// `-S` の最小の長さ。
    pub strings: Option<u64>,
    /// 重複した行を `*` で省略する (`-v` で無効)。
    pub abbreviate: bool,
    pub traditional: bool,
    /// 入力をビッグエンディアンとして読む (`--endian`。既定は実行環境のもの)。
    pub big_endian: bool,
    /// `-w` の値 (正の数)。
    pub width: Option<i64>,
    /// 新形式のオプション (`-A` `-j` `-N` `-S` `-t` `-v` `-w`) を指定したか。
    pub modern: bool,
    pub files: Vec<OsString>,
    /// `-t` 等の書式に誤りがあったか (メッセージは出力済み)。
    pub format_error: bool,
}

/// 引数解析の結果。
#[derive(Debug)]
pub enum Command {
    Run(Options),
    Help,
    Version,
}

/// 引数のエラー。
#[derive(Debug)]
pub enum ArgError {
    /// 使い方の誤り (`Try 'od --help'` を付ける)。
    Usage(UsageError),
    /// その場で終了するエラー (`od: MSG`)。
    Fatal(Vec<u8>),
    /// GNU が `abort` する (`-w 0` 等)。
    Abort,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Id {
    Radix,
    Skip,
    ReadBytes,
    Strings,
    Format,
    Duplicates,
    Traditional,
    Width,
    Endian,
    Help,
    Version,
    /// 旧形式の書式指定 (`-a` `-b` ...)。値は対応する `-t` の書式。
    Old(&'static str),
}

/// オプションの種類と、長いオプションとして指定されたか (エラーメッセージの表示に使う)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Opt(Id, bool);

const fn short(ch: u8, has_arg: HasArg, id: Id) -> ShortOpt<Opt> {
    ShortOpt {
        ch,
        has_arg,
        id: Opt(id, false),
    }
}

const fn long(name: &'static str, has_arg: HasArg, id: Id) -> LongOpt<Opt> {
    LongOpt {
        name,
        has_arg,
        id: Opt(id, true),
    }
}

/// GNU の `"A:aBbcDdeFfHhIij:LlN:OoS:st:vw::Xx"`。
const SHORT_OPTS: [ShortOpt<Opt>; 27] = [
    short(b'A', HasArg::Required, Id::Radix),
    short(b'a', HasArg::No, Id::Old("a")),
    short(b'B', HasArg::No, Id::Old("o2")),
    short(b'b', HasArg::No, Id::Old("o1")),
    short(b'c', HasArg::No, Id::Old("c")),
    short(b'D', HasArg::No, Id::Old("u4")),
    short(b'd', HasArg::No, Id::Old("u2")),
    short(b'e', HasArg::No, Id::Old("fD")),
    short(b'F', HasArg::No, Id::Old("fD")),
    short(b'f', HasArg::No, Id::Old("fF")),
    short(b'H', HasArg::No, Id::Old("x4")),
    short(b'h', HasArg::No, Id::Old("x2")),
    short(b'I', HasArg::No, Id::Old("dL")),
    short(b'i', HasArg::No, Id::Old("dI")),
    short(b'j', HasArg::Required, Id::Skip),
    short(b'L', HasArg::No, Id::Old("dL")),
    short(b'l', HasArg::No, Id::Old("dL")),
    short(b'N', HasArg::Required, Id::ReadBytes),
    short(b'O', HasArg::No, Id::Old("o4")),
    short(b'o', HasArg::No, Id::Old("o2")),
    short(b'S', HasArg::Required, Id::Strings),
    short(b's', HasArg::No, Id::Old("d2")),
    short(b't', HasArg::Required, Id::Format),
    short(b'v', HasArg::No, Id::Duplicates),
    short(b'w', HasArg::Optional, Id::Width),
    short(b'X', HasArg::No, Id::Old("x4")),
    short(b'x', HasArg::No, Id::Old("x2")),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 11] = [
    long("skip-bytes", HasArg::Required, Id::Skip),
    long("address-radix", HasArg::Required, Id::Radix),
    long("read-bytes", HasArg::Required, Id::ReadBytes),
    long("format", HasArg::Required, Id::Format),
    long("output-duplicates", HasArg::No, Id::Duplicates),
    long("strings", HasArg::Optional, Id::Strings),
    long("traditional", HasArg::No, Id::Traditional),
    long("width", HasArg::Optional, Id::Width),
    long("endian", HasArg::Required, Id::Endian),
    long("help", HasArg::No, Id::Help),
    long("version", HasArg::No, Id::Version),
];

/// `-j` 等の数値の接尾辞 (GNU の `multipliers`)。
const MULTIPLIERS: &str = "bEGKkMmPQRTYZ0";

/// gnulib の `xstrtol_fatal` のメッセージ。`long` が `Some` なら長いオプション名を使う。
fn xstrtol_message(status: Status, ch: u8, long: Option<&str>, arg: &[u8]) -> Vec<u8> {
    let option = match long {
        Some(name) => format!("--{name}"),
        None => format!("-{}", char::from(ch)),
    };
    let mut msg = Vec::new();
    match status {
        Status::Invalid => msg.extend_from_slice(format!("invalid {option} argument '").as_bytes()),
        Status::InvalidSuffixChar | Status::InvalidSuffixCharWithOverflow => {
            msg.extend_from_slice(format!("invalid suffix in {option} argument '").as_bytes());
        }
        Status::Overflow => msg.extend_from_slice(format!("{option} argument '").as_bytes()),
        Status::Ok => unreachable!("xstrtol_message called with Status::Ok"),
    }
    msg.extend_from_slice(arg);
    msg.push(b'\'');
    if status == Status::Overflow {
        msg.extend_from_slice(b" too large");
    }
    msg
}

/// オプションの短い名前と長い名前。
fn names(id: Id) -> (u8, &'static str) {
    match id {
        Id::Skip => (b'j', "skip-bytes"),
        Id::ReadBytes => (b'N', "read-bytes"),
        Id::Strings => (b'S', "strings"),
        Id::Width => (b'w', "width"),
        _ => (0, ""),
    }
}

/// `xstrtoumax (arg, nullptr, 0, &v, multipliers)` で読み、誤りなら終了する。
fn parse_size(opt: Opt, arg: &[u8]) -> Result<u64, ArgError> {
    let r = xstrtol::xstrtoumax_base(arg, 0, Some(MULTIPLIERS));
    if r.status == Status::Ok {
        return Ok(r.value);
    }
    let (ch, name) = names(opt.0);
    Err(ArgError::Fatal(xstrtol_message(
        r.status,
        ch,
        opt.1.then_some(name),
        arg,
    )))
}

/// gnulib の `xstrtoimax (arg, nullptr, 10, &v, "")`。
fn xstrtoimax(arg: &[u8]) -> (i64, Status) {
    let s = match arg.iter().position(|&c| c == 0) {
        Some(n) => &arg[..n],
        None => arg,
    };
    let r = xstrtol::strtoumax(s, 10);
    if r.end == 0 {
        return (0, Status::Invalid);
    }
    // 符号の有無 (空白の後の最初の文字)
    let negative = s
        .iter()
        .find(|&&c| !matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'))
        == Some(&b'-');
    let (value, overflow) = if negative {
        let magnitude = r.value.wrapping_neg();
        if r.overflow || magnitude > 1 << 63 {
            (i64::MIN, true)
        } else {
            ((magnitude as i64).wrapping_neg(), false)
        }
    } else if r.overflow || r.value > i64::MAX as u64 {
        (i64::MAX, true)
    } else {
        (r.value as i64, false)
    };
    let status = match (overflow, r.end < s.len()) {
        (false, false) => Status::Ok,
        (true, false) => Status::Overflow,
        (false, true) => Status::InvalidSuffixChar,
        (true, true) => Status::InvalidSuffixCharWithOverflow,
    };
    (value, status)
}

/// 引数 (プログラム名を除く) を解析する。`-t` の誤りはここで標準エラーに出力する。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options {
        specs: Vec::new(),
        radix: Radix::Std { base: 8, pad: 7 },
        skip: 0,
        limit: None,
        strings: None,
        abbreviate: true,
        traditional: false,
        big_endian: cfg!(target_endian = "big"),
        width: None,
        modern: false,
        files: Vec::new(),
        format_error: false,
    };
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let (opt, value) = match arg.map_err(ArgError::Usage)? {
            Arg::Operand(file) => {
                opts.files.push(file);
                continue;
            }
            Arg::Opt(opt, value) => (opt, value),
        };
        let value = value.map(|v| osstr::to_bytes(&v).into_owned());
        let value_ref = value.as_deref().unwrap_or_default();
        match opt.0 {
            Id::Radix => {
                opts.modern = true;
                let c = value_ref.first().copied().unwrap_or(0);
                opts.radix = match c {
                    b'd' => Radix::Std { base: 10, pad: 7 },
                    b'o' => Radix::Std { base: 8, pad: 7 },
                    b'x' => Radix::Std { base: 16, pad: 6 },
                    b'n' => Radix::None,
                    _ => {
                        let mut msg = b"invalid output address radix '".to_vec();
                        msg.push(c);
                        msg.extend_from_slice(b"'; it must be one character from [doxn]");
                        return Err(ArgError::Fatal(msg));
                    }
                };
            }
            Id::Skip => {
                opts.modern = true;
                opts.skip = parse_size(opt, value_ref)?;
            }
            Id::ReadBytes => {
                opts.modern = true;
                opts.limit = Some(parse_size(opt, value_ref)?);
            }
            Id::Strings => {
                opts.modern = true;
                opts.strings = Some(match &value {
                    None => 3,
                    Some(v) => parse_size(opt, v)?,
                });
            }
            Id::Format => {
                opts.modern = true;
                if let Err(msg) = decode_format_string(value_ref, &mut opts.specs, utf8) {
                    fsh_common::report_error_bytes(crate::PROG, &msg);
                    opts.format_error = true;
                }
            }
            Id::Duplicates => {
                opts.modern = true;
                opts.abbreviate = false;
            }
            Id::Traditional => opts.traditional = true,
            Id::Endian => {
                const ENDIANS: [(&str, bool); 2] = [("little", false), ("big", true)];
                opts.big_endian =
                    xargmatch("--endian", value_ref, &ENDIANS, utf8).map_err(ArgError::Usage)?;
            }
            Id::Old(fmt) => {
                // 旧形式の書式は常に正しい
                let _ = decode_format_string(fmt.as_bytes(), &mut opts.specs, utf8);
            }
            Id::Width => {
                opts.modern = true;
                opts.width = Some(match &value {
                    None => 32,
                    Some(v) => {
                        let (w, status) = xstrtoimax(v);
                        if status != Status::Ok {
                            let (ch, name) = names(opt.0);
                            return Err(ArgError::Fatal(xstrtol_message(
                                status,
                                ch,
                                opt.1.then_some(name),
                                v,
                            )));
                        }
                        if w <= 0 {
                            // GNU は xstrtol_fatal に LONGINT_OK を渡して abort する
                            return Err(ArgError::Abort);
                        }
                        w
                    }
                });
            }
            Id::Help => return Ok(Command::Help),
            Id::Version => return Ok(Command::Version),
        }
    }
    Ok(Command::Run(opts))
}

/// 旧形式のオフセット (`[+]OFFSET[.][b]`) を解釈する (`parse_old_offset`)。
pub fn parse_old_offset(s: &[u8]) -> Option<u64> {
    if s.is_empty() {
        return None;
    }
    let s = s.strip_prefix(b"+").unwrap_or(s);
    let radix = if s.contains(&b'.') {
        10
    } else if s.len() >= 2 && s[0] == b'0' && (s[1] == b'x' || s[1] == b'X') {
        16
    } else {
        8
    };
    let r = xstrtol::xstrtoumax_base(s, radix, Some("Bb"));
    (r.status == Status::Ok).then_some(r.value)
}

/// 旧形式のオペランド (オフセットとラベル) を解釈した結果。
#[derive(Debug, PartialEq, Eq)]
pub struct Operands {
    pub files: Vec<OsString>,
    pub skip: Option<u64>,
    /// 擬似開始アドレス (`--traditional` のラベル)。
    pub pseudo_start: Option<u64>,
}

/// オペランドから旧形式のオフセットとラベルを取り出す (GNU の main の該当部分)。
///
/// `--traditional` でファイルが 2 つ以上残ればエラーにする。
pub fn resolve_operands(
    files: Vec<OsString>,
    modern: bool,
    traditional: bool,
    utf8: bool,
) -> Result<Operands, ArgError> {
    let mut out = Operands {
        files,
        skip: None,
        pseudo_start: None,
    };
    if modern && !traditional {
        return Ok(out);
    }
    let bytes: Vec<Vec<u8>> = out
        .files
        .iter()
        .map(|f| osstr::to_bytes(f).into_owned())
        .collect();
    match bytes.len() {
        1 => {
            if traditional || bytes[0].first() == Some(&b'+') {
                if let Some(o1) = parse_old_offset(&bytes[0]) {
                    out.skip = Some(o1);
                    out.files.clear();
                }
            }
        }
        2 => {
            let first = bytes[1].first().copied().unwrap_or(0);
            if traditional || first == b'+' || first.is_ascii_digit() {
                if let Some(o2) = parse_old_offset(&bytes[1]) {
                    match parse_old_offset(&bytes[0]).filter(|_| traditional) {
                        Some(o1) => {
                            out.skip = Some(o1);
                            out.pseudo_start = Some(o2);
                            out.files.clear();
                        }
                        None => {
                            out.skip = Some(o2);
                            out.files.truncate(1);
                        }
                    }
                }
            }
        }
        3 if traditional => {
            if let (Some(o1), Some(o2)) = (parse_old_offset(&bytes[1]), parse_old_offset(&bytes[2]))
            {
                out.skip = Some(o1);
                out.pseudo_start = Some(o2);
                out.files.truncate(1);
            }
        }
        _ => {}
    }
    if traditional && out.files.len() > 1 {
        let extra = osstr::to_bytes(&out.files[1]);
        let mut msg = b"extra operand ".to_vec();
        msg.extend_from_slice(locale_quote_bytes(&extra, utf8).as_bytes());
        fsh_common::report_error_bytes(crate::PROG, &msg);
        return Err(ArgError::Usage(UsageError(
            "compatibility mode supports at most one file".into(),
        )));
    }
    Ok(out)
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
            Err(ArgError::Fatal(msg)) => String::from_utf8(msg).unwrap(),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn numbers() {
        let o = opts(&["-j", "0x10", "-N", "1k", "-w"]);
        assert_eq!((o.skip, o.limit, o.width), (16, Some(1024), Some(32)));
        assert!(o.modern);
        assert_eq!(opts(&["-w8"]).width, Some(8));
        assert_eq!(opts(&["--strings"]).strings, Some(3));
        assert_eq!(opts(&["-S", "010"]).strings, Some(8));
        assert_eq!(fatal(&["-j", "x"]), "invalid -j argument 'x'");
        assert_eq!(fatal(&["-j", "1x"]), "invalid suffix in -j argument '1x'");
        assert_eq!(
            fatal(&["--skip=1Q"]),
            "--skip-bytes argument '1Q' too large"
        );
        assert_eq!(
            fatal(&["--width=1k"]),
            "invalid suffix in --width argument '1k'"
        );
        assert_eq!(
            fatal(&["-w99999999999999999999"]),
            "-w argument '99999999999999999999' too large"
        );
        assert!(matches!(run(&["-w0"]), Err(ArgError::Abort)));
        assert!(matches!(run(&["-w-3"]), Err(ArgError::Abort)));
    }

    #[test]
    fn radix_and_old_formats() {
        assert_eq!(opts(&["-Ax"]).radix, Radix::Std { base: 16, pad: 6 });
        assert_eq!(opts(&["-An"]).radix, Radix::None);
        assert_eq!(
            fatal(&["-Aq"]),
            "invalid output address radix 'q'; it must be one character from [doxn]"
        );
        let o = opts(&["-bx", "f"]);
        assert!(!o.modern);
        assert_eq!(o.specs.len(), 2);
        assert_eq!(o.files, ["f"]);
    }

    #[test]
    fn old_offsets() {
        assert_eq!(parse_old_offset(b"+10"), Some(8));
        assert_eq!(parse_old_offset(b"0x10"), Some(16));
        assert_eq!(parse_old_offset(b"1b"), Some(512));
        // GNU 9.4 では `.` が接尾辞として拒否される
        assert_eq!(parse_old_offset(b"10."), None);
        assert_eq!(parse_old_offset(b""), None);
        assert_eq!(parse_old_offset(b"8"), None);

        let files = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        let r = resolve_operands(files(&["a", "10"]), false, false, false).unwrap();
        assert_eq!((r.files, r.skip), (files(&["a"]), Some(8)));
        let r = resolve_operands(files(&["a", "3", "100"]), false, true, false).unwrap();
        assert_eq!(
            (r.files, r.skip, r.pseudo_start),
            (files(&["a"]), Some(3), Some(64))
        );
        let r = resolve_operands(files(&["a", "10"]), true, false, false).unwrap();
        assert_eq!((r.files.len(), r.skip), (2, None));
    }
}
