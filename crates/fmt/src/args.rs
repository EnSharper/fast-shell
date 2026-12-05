//! コマンドライン引数の解析 (GNU coreutils 9.4 の fmt.c と同じ解釈)。
//!
//! 旧形式の幅 (`fmt -72`) は、GNU と同じく**最初の引数**が `-` と数字で始まるときだけ
//! 認め、`-` より後ろ全体を `--width` の値として扱う (`-72x` は不正な幅 `72x`)。
//! 2 番目以降の引数の数字は GNU と同じく専用のメッセージで使い方の誤りにする。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::xstrtol;

/// 既定の最大幅 (GNU の `WIDTH`)。
const WIDTH: i64 = 75;
/// 目標の幅を最大幅より何 % 短くするか (GNU の `LEEWAY`)。
const LEEWAY: i64 = 7;
/// 幅の上限 (GNU の `MAXCHARS / 2`)。
const MAX_WIDTH_LIMIT: u64 = 2500;

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// 最初の 2 行のインデントを保つ (`-c`)。
    pub crown: bool,
    /// 最初の行のインデントを 2 行目と変える (`-t`)。
    pub tagged: bool,
    /// 長い行を分けるだけで詰めない (`-s`)。
    pub split: bool,
    /// 語の間の空白を 1 つ (文末は 2 つ) にする (`-u`)。
    pub uniform: bool,
    /// 前後の空白を除いた接頭辞 (`-p`)。
    pub prefix: Vec<u8>,
    /// 接頭辞の前から除いた空白の数 (GNU の `prefix_lead_space`)。
    pub prefix_lead_space: i64,
    /// 前の空白を除いた接頭辞の長さ (GNU の `prefix_full_length`)。
    pub prefix_full_length: i64,
    /// 最大幅 (GNU の `max_width`)。
    pub max_width: i64,
    /// 目標の幅 (GNU の `goal_width`)。
    pub goal_width: i64,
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
    /// 使い方の誤り (`Try 'fmt --help' ...` を続けて表示する)。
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
    Crown,
    Prefix,
    Split,
    Tagged,
    Uniform,
    Width,
    Goal,
    Help,
    Version,
    /// 2 番目以降の引数に現れた旧形式の幅の数字。
    Digit(u8),
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"0123456789cstuw:p:g:"`。
const SHORT_OPTS: [ShortOpt<Opt>; 17] = [
    short(b'0', HasArg::No, Opt::Digit(b'0')),
    short(b'1', HasArg::No, Opt::Digit(b'1')),
    short(b'2', HasArg::No, Opt::Digit(b'2')),
    short(b'3', HasArg::No, Opt::Digit(b'3')),
    short(b'4', HasArg::No, Opt::Digit(b'4')),
    short(b'5', HasArg::No, Opt::Digit(b'5')),
    short(b'6', HasArg::No, Opt::Digit(b'6')),
    short(b'7', HasArg::No, Opt::Digit(b'7')),
    short(b'8', HasArg::No, Opt::Digit(b'8')),
    short(b'9', HasArg::No, Opt::Digit(b'9')),
    short(b'c', HasArg::No, Opt::Crown),
    short(b's', HasArg::No, Opt::Split),
    short(b't', HasArg::No, Opt::Tagged),
    short(b'u', HasArg::No, Opt::Uniform),
    short(b'w', HasArg::Required, Opt::Width),
    short(b'p', HasArg::Required, Opt::Prefix),
    short(b'g', HasArg::Required, Opt::Goal),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 9] = [
    long("crown-margin", HasArg::No, Opt::Crown),
    long("prefix", HasArg::Required, Opt::Prefix),
    long("split-only", HasArg::No, Opt::Split),
    long("tagged-paragraph", HasArg::No, Opt::Tagged),
    long("uniform-spacing", HasArg::No, Opt::Uniform),
    long("width", HasArg::Required, Opt::Width),
    long("goal", HasArg::Required, Opt::Goal),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のファイル名以降をすべてファイル名として扱う。
/// `utf8` は幅のエラーメッセージの引用符 ('…' / ‘…’) を決める。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut args = args.into_iter().peekable();
    let mut max_width_option: Option<Vec<u8>> = None;
    let mut goal_width_option: Option<Vec<u8>> = None;
    if let Some(first) = args.peek() {
        let bytes = osstr::to_bytes(first);
        if bytes.len() >= 2 && bytes[0] == b'-' && bytes[1].is_ascii_digit() {
            max_width_option = Some(bytes[1..].to_vec());
            args.next();
        }
    }

    let mut opts = Options {
        crown: false,
        tagged: false,
        split: false,
        uniform: false,
        prefix: Vec::new(),
        prefix_lead_space: 0,
        prefix_full_length: 0,
        max_width: WIDTH,
        goal_width: 0,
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
        let value = value.map(|v| osstr::to_bytes(&v).into_owned());
        match opt {
            Opt::Crown => opts.crown = true,
            Opt::Split => opts.split = true,
            Opt::Tagged => opts.tagged = true,
            Opt::Uniform => opts.uniform = true,
            Opt::Width => max_width_option = value,
            Opt::Goal => goal_width_option = value,
            Opt::Prefix => set_prefix(&mut opts, &value.unwrap_or_default()),
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
            Opt::Digit(d) => {
                return Err(ArgError::Usage(UsageError(format!(
                    "invalid option -- {}; -WIDTH is recognized only when it is the first\n\
                     option; use -w N instead",
                    d as char
                ))))
            }
        }
    }

    if let Some(s) = &max_width_option {
        opts.max_width = parse_width(s, MAX_WIDTH_LIMIT, utf8)?;
    }
    if let Some(s) = &goal_width_option {
        opts.goal_width = parse_width(s, opts.max_width as u64, utf8)?;
        if max_width_option.is_none() {
            opts.max_width = opts.goal_width + 10;
        }
    } else {
        opts.goal_width = opts.max_width * (2 * (100 - LEEWAY) + 1) / 200;
    }
    if opts.files.is_empty() {
        opts.files.push(OsString::from("-"));
    }
    Ok(Command::Run(opts))
}

/// GNU の `set_prefix`: 前後の空白 (タブは含まない) を除き、その長さを記録する。
fn set_prefix(opts: &mut Options, p: &[u8]) {
    let lead = p.iter().take_while(|&&c| c == b' ').count();
    let p = &p[lead..];
    let trail = p.iter().rev().take_while(|&&c| c == b' ').count();
    opts.prefix_lead_space = lead as i64;
    opts.prefix_full_length = p.len() as i64;
    opts.prefix = p[..p.len() - trail].to_vec();
}

/// GNU の `xdectoumax (s, 0, max, "", _("invalid width"), 0)`。
fn parse_width(s: &[u8], max: u64, utf8: bool) -> Result<i64, ArgError> {
    xstrtol::xdectoumax(s, 0, max, "")
        .map(|w| w as i64)
        .map_err(|e| ArgError::Fatal(xstrtol::error_message("invalid width", s, e, utf8)))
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

    fn usage(args: &[&str]) -> String {
        match run(args) {
            Err(ArgError::Usage(UsageError(msg))) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn widths() {
        let o = opts(&[]);
        assert_eq!((o.max_width, o.goal_width), (75, 70));
        assert_eq!(o.files, ["-"]);
        let o = opts(&["-w", "40"]);
        assert_eq!((o.max_width, o.goal_width), (40, 37));
        let o = opts(&["-g", "50"]);
        assert_eq!((o.max_width, o.goal_width), (60, 50));
        let o = opts(&["-g", "50", "-w", "50"]);
        assert_eq!((o.max_width, o.goal_width), (50, 50));
        let o = opts(&["-30", "-c"]);
        assert_eq!((o.max_width, o.goal_width), (30, 28));
        assert!(o.crown);
        let o = opts(&["-w", "0"]);
        assert_eq!((o.max_width, o.goal_width), (0, 0));
        assert_eq!(opts(&["-w", "2500"]).max_width, 2500);
    }

    #[test]
    fn width_errors() {
        assert_eq!(fatal(&["-72x"]), "invalid width: '72x'");
        assert_eq!(
            fatal(&["-w", "2501"]),
            "invalid width: '2501': Numerical result out of range"
        );
        assert_eq!(
            fatal(&["-w", "2147483647"]),
            "invalid width: '2147483647': Value too large for defined data type"
        );
        assert_eq!(
            fatal(&["-g", "76"]),
            "invalid width: '76': Numerical result out of range"
        );
        assert_eq!(fatal(&["-w", "-1"]), "invalid width: '-1'");
        // 幅の誤りはオプションをすべて読んだ後で報告する
        assert_eq!(run(&["-w", "x", "--help"]), Ok(Command::Help));
    }

    #[test]
    fn obsolete_digits() {
        assert_eq!(
            usage(&["-c", "-72"]),
            "invalid option -- 7; -WIDTH is recognized only when it is the first\n\
             option; use -w N instead"
        );
        assert_eq!(
            usage(&["-c5"]),
            "invalid option -- 5; -WIDTH is recognized only when it is the first\n\
             option; use -w N instead"
        );
    }

    #[test]
    fn prefix() {
        let o = opts(&["-p", "  # x  "]);
        assert_eq!(o.prefix, b"# x");
        assert_eq!((o.prefix_lead_space, o.prefix_full_length), (2, 5));
        let o = opts(&["-p", "\t> "]);
        assert_eq!(o.prefix, b"\t>");
        assert_eq!((o.prefix_lead_space, o.prefix_full_length), (0, 3));
        let o = opts(&["--prefix=   "]);
        assert_eq!(o.prefix, b"");
        assert_eq!((o.prefix_lead_space, o.prefix_full_length), (3, 0));
    }
}
