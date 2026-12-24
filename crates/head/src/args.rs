//! コマンドライン引数の解析 (GNU coreutils 9.4 の head.c と同じ解釈)。
//!
//! - 最初の引数が `-` + 数字で始まる場合は旧形式 (`head -5`、`head -5c`、`head -3kqv` 等) として
//!   解釈し、残りを `fsh_common::getopt` で解析する。
//! - `getopt` の短いオプションには GNU と同じく数字も含め、旧形式以外の位置に現れた
//!   数字のオプション (`head -n 3 -5`) は `invalid trailing option -- 5` のエラーにする。

use std::ffi::OsStr;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::xstrtol::{self, SIZE_SUFFIXES};

/// 既定の行数。
pub const DEFAULT_NUMBER: u64 = 10;

/// ファイル名のヘッダを表示する条件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderMode {
    /// ファイルが 2 つ以上なら表示する (既定)。
    MultipleFiles,
    /// 常に表示する (`-v`)。
    Always,
    /// 表示しない (`-q`)。
    Never,
}

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// 単位の数 (`-n` なら行数、`-c` ならバイト数)。
    pub n_units: u64,
    /// 行単位で数えるか (`-n`)。偽ならバイト単位 (`-c`)。
    pub count_lines: bool,
    /// 末尾から数えた分を除いて出力するか (`-n -N` / `-c -N`)。
    pub elide_from_end: bool,
    pub header_mode: HeaderMode,
    /// 行の区切り (`-z` なら NUL)。
    pub line_end: u8,
    /// 通常ファイルでもパイプと同じ方式で処理する (`---presume-input-pipe`。GNU のテスト用)。
    pub presume_input_pipe: bool,
    pub files: Vec<&'static OsStr>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            n_units: DEFAULT_NUMBER,
            count_lines: true,
            elide_from_end: false,
            header_mode: HeaderMode::MultipleFiles,
            line_end: b'\n',
            presume_input_pipe: false,
            files: Vec::new(),
        }
    }
}

impl Options {
    /// ファイル名のヘッダを表示するか。
    pub fn print_headers(&self) -> bool {
        match self.header_mode {
            HeaderMode::Always => true,
            HeaderMode::Never => false,
            HeaderMode::MultipleFiles => self.files.len() > 1,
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
    /// 使い方の誤り (`Try 'head --help' ...` を続けて表示する)。
    Usage(UsageError),
    /// 数値の誤り等 (メッセージだけを表示する)。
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
    Lines,
    PresumeInputPipe,
    Quiet,
    Verbose,
    ZeroTerminated,
    Help,
    Version,
    /// 旧形式以外の位置の数字 (`-5`)。
    Digit(u8),
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"c:n:qvz0123456789"`。
const SHORT_OPTS: [ShortOpt<Opt>; 15] = [
    short(b'c', HasArg::Required, Opt::Bytes),
    short(b'n', HasArg::Required, Opt::Lines),
    short(b'q', HasArg::No, Opt::Quiet),
    short(b'v', HasArg::No, Opt::Verbose),
    short(b'z', HasArg::No, Opt::ZeroTerminated),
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
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 9] = [
    long("bytes", HasArg::Required, Opt::Bytes),
    long("lines", HasArg::Required, Opt::Lines),
    // `---presume-input-pipe` (GNU のテスト用。ヘルプには載せない)
    long("-presume-input-pipe", HasArg::No, Opt::PresumeInputPipe),
    long("quiet", HasArg::No, Opt::Quiet),
    long("silent", HasArg::No, Opt::Quiet),
    long("verbose", HasArg::No, Opt::Verbose),
    long("zero-terminated", HasArg::No, Opt::ZeroTerminated),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のファイル名以降をすべてファイル名として扱う。
/// `utf8` は数値のエラーメッセージの引用符 ('…' / ‘…’) を決める。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = &'static OsStr>,
{
    let mut args = args.into_iter().peekable();
    let mut opts = Options::default();

    if let Some(first) = args.peek() {
        let bytes = osstr::to_bytes(first);
        if bytes.len() >= 2 && bytes[0] == b'-' && bytes[1].is_ascii_digit() {
            parse_obsolete(&bytes[1..], &mut opts, utf8)?;
            args.next();
        }
    }

    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let (opt, value) = match arg? {
            Arg::Operand(file) => {
                opts.files.push(file);
                continue;
            }
            Arg::Opt(opt, value) => (opt, value),
        };
        match opt {
            Opt::Bytes | Opt::Lines => {
                let count_lines = opt == Opt::Lines;
                let value = value.unwrap_or_default();
                let value = osstr::to_bytes(value);
                opts.count_lines = count_lines;
                // 先頭の 1 文字だけが '-' かどうかを見る (GNU と同じ)
                let (elide, number) = match value.split_first() {
                    Some((b'-', rest)) => (true, rest),
                    _ => (false, &value[..]),
                };
                opts.elide_from_end = elide;
                opts.n_units = string_to_integer(count_lines, number, utf8)?;
            }
            Opt::PresumeInputPipe => opts.presume_input_pipe = true,
            Opt::Quiet => opts.header_mode = HeaderMode::Never,
            Opt::Verbose => opts.header_mode = HeaderMode::Always,
            Opt::ZeroTerminated => opts.line_end = 0,
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
            Opt::Digit(c) => {
                return Err(ArgError::Usage(UsageError(format!(
                    "invalid trailing option -- {}",
                    char::from(c)
                ))));
            }
        }
    }

    // 末尾を除くバイト数はファイル位置 (off_t) の範囲でなければならない
    if !opts.count_lines && opts.elide_from_end && opts.n_units > i64::MAX as u64 {
        return Err(ArgError::Fatal(xstrtol::error_message_with_errno(
            "invalid number of bytes",
            opts.n_units.to_string().as_bytes(),
            Some(xstrtol::EOVERFLOW_MESSAGE),
            utf8,
        )));
    }
    Ok(Command::Run(opts))
}

/// 旧形式 (`-` を除いた `5`、`5c`、`10kqv` 等) を解析する。
///
/// 数字に続く文字は `c` (バイト)、`b` `k` `m` (バイト・倍率)、`l` (行)、`q`、`v`、`z`。
/// 倍率の文字は数字の後ろに付けて GNU と同じ `string_to_integer` で解析する。
fn parse_obsolete(s: &[u8], opts: &mut Options, utf8: bool) -> Result<(), ArgError> {
    let digits_end = s
        .iter()
        .position(|c| !c.is_ascii_digit())
        .unwrap_or(s.len());
    let mut multiplier = None;
    for &c in &s[digits_end..] {
        match c {
            b'c' => {
                opts.count_lines = false;
                multiplier = None;
            }
            b'b' | b'k' | b'm' => {
                opts.count_lines = false;
                multiplier = Some(c);
            }
            b'l' => opts.count_lines = true,
            b'q' => opts.header_mode = HeaderMode::Never,
            b'v' => opts.header_mode = HeaderMode::Always,
            b'z' => opts.line_end = 0,
            _ => {
                return Err(ArgError::Usage(UsageError(format!(
                    "invalid trailing option -- {}",
                    show_byte(c)
                ))));
            }
        }
    }
    let mut number = s[..digits_end].to_vec();
    number.extend(multiplier);
    opts.n_units = string_to_integer(opts.count_lines, &number, utf8)?;
    Ok(())
}

/// GNU の `string_to_integer` (`xdectoumax (s, 0, UINTMAX_MAX, "bkKmMGTPEZYRQ0", ...)`)。
fn string_to_integer(count_lines: bool, s: &[u8], utf8: bool) -> Result<u64, ArgError> {
    xstrtol::xdectoumax(s, 0, u64::MAX, SIZE_SUFFIXES).map_err(|e| {
        let desc = if count_lines {
            "invalid number of lines"
        } else {
            "invalid number of bytes"
        };
        ArgError::Fatal(xstrtol::error_message(desc, s, e, utf8))
    })
}

/// エラーメッセージ用に 1 バイトを表示する。非 ASCII のバイトは `\377` の形にする
/// (`fsh_common::getopt` と同じ。GNU は生のバイトを出力する)。
fn show_byte(c: u8) -> String {
    if c.is_ascii() {
        char::from(c).to_string()
    } else {
        format!("\\{c:03o}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&'static str]) -> Result<Command, ArgError> {
        parse(args.iter().copied().map(OsStr::new), false, false)
    }

    fn opts(args: &[&'static str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn usage(args: &[&'static str]) -> String {
        match run(args) {
            Err(ArgError::Usage(UsageError(msg))) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn fatal(args: &[&'static str]) -> String {
        match run(args) {
            Err(ArgError::Fatal(msg)) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn defaults() {
        let o = opts(&[]);
        assert_eq!(o, Options::default());
        assert_eq!(o.n_units, 10);
        assert!(o.count_lines && !o.elide_from_end && !o.print_headers());
        assert!(opts(&["a", "b"]).print_headers());
        assert!(!opts(&["-q", "a", "b"]).print_headers());
        assert!(opts(&["-v", "a"]).print_headers());
        // 後に指定したものが優先される
        assert!(!opts(&["-vq", "a"]).print_headers());
        assert!(opts(&["--sil", "--verb", "a"]).print_headers());
    }

    #[test]
    fn lines_and_bytes() {
        let o = opts(&["-n", "5"]);
        assert!(o.count_lines && !o.elide_from_end && o.n_units == 5);
        let o = opts(&["-c-2k"]);
        assert!(!o.count_lines && o.elide_from_end && o.n_units == 2048);
        let o = opts(&["--bytes=-3", "--lines", "1kB"]);
        assert!(o.count_lines && !o.elide_from_end && o.n_units == 1000);
        let o = opts(&["-z", "f", "-n", "-0"]);
        assert!(o.elide_from_end && o.n_units == 0 && o.line_end == 0);
        assert_eq!(o.files, ["f"]);
    }

    #[test]
    fn obsolete_syntax() {
        let o = opts(&["-5"]);
        assert!(o.count_lines && o.n_units == 5);
        let o = opts(&["-5c", "x"]);
        assert!(!o.count_lines && o.n_units == 5);
        assert_eq!(o.files, ["x"]);
        assert_eq!(opts(&["-2k"]).n_units, 2048);
        assert_eq!(opts(&["-2b"]).n_units, 1024);
        assert_eq!(opts(&["-1m"]).n_units, 1 << 20);
        // 'l' は行に戻すが倍率は残す (GNU と同じ)
        let o = opts(&["-2kl"]);
        assert!(o.count_lines && o.n_units == 2048);
        // 'c' は倍率を消す
        assert_eq!(opts(&["-2kc"]).n_units, 2);
        let o = opts(&["-3qz"]);
        assert!(o.header_mode == HeaderMode::Never && o.line_end == 0);
        assert_eq!(opts(&["-3v"]).header_mode, HeaderMode::Always);
        // 後続のオプションで上書きできる
        assert_eq!(opts(&["-3", "-n", "7"]).n_units, 7);
        // 先頭以外の位置では旧形式にならない
        assert_eq!(usage(&["a", "-5"]), "invalid trailing option -- 5");
        assert_eq!(usage(&["-5", "-3"]), "invalid trailing option -- 3");
        assert_eq!(usage(&["-q5"]), "invalid trailing option -- 5");
        // -- の後ろはファイル名
        assert_eq!(opts(&["--", "-5"]).files, ["-5"]);
    }

    #[test]
    fn obsolete_errors() {
        assert_eq!(usage(&["-5x"]), "invalid trailing option -- x");
        assert_eq!(
            fatal(&["-99999999999999999999"]),
            "invalid number of lines: '99999999999999999999': Value too large for defined data type"
        );
        assert_eq!(
            fatal(&["-99999999999999999k"]),
            "invalid number of bytes: '99999999999999999k': Value too large for defined data type"
        );
    }

    #[test]
    fn number_errors() {
        assert_eq!(fatal(&["-n", "x"]), "invalid number of lines: 'x'");
        assert_eq!(fatal(&["-c", "1x"]), "invalid number of bytes: '1x'");
        // '-' は 1 つだけ取り除く
        assert_eq!(fatal(&["-n", "--5"]), "invalid number of lines: '-5'");
        assert_eq!(fatal(&["-n", " -5"]), "invalid number of lines: ' -5'");
        assert_eq!(
            fatal(&["-c", "1Q"]),
            "invalid number of bytes: '1Q': Value too large for defined data type"
        );
        // 末尾を除くバイト数は off_t の範囲まで
        assert_eq!(
            fatal(&["-c", "-9223372036854775808"]),
            "invalid number of bytes: '9223372036854775808': Value too large for defined data type"
        );
        assert_eq!(
            opts(&["-c", "-9223372036854775807"]).n_units,
            i64::MAX as u64
        );
        assert_eq!(opts(&["-n", "-9223372036854775808"]).n_units, 1 << 63);
        // 最初のエラーで止まる
        assert_eq!(
            fatal(&["-n", "x", "-c", "y"]),
            "invalid number of lines: 'x'"
        );
        match parse(["-n", "x"].map(OsStr::new), false, true) {
            Err(ArgError::Fatal(msg)) => assert_eq!(msg, "invalid number of lines: ‘x’"),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn option_errors_and_help() {
        assert_eq!(usage(&["-x"]), "invalid option -- 'x'");
        assert_eq!(usage(&["-n"]), "option requires an argument -- 'n'");
        assert_eq!(
            usage(&["--v"]),
            "option '--v' is ambiguous; possibilities: '--verbose' '--version'"
        );
        assert_eq!(run(&["--he", "-n", "x"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
        assert!(opts(&["---presume-input-pipe"]).presume_input_pipe);
    }

    #[test]
    fn posixly_correct_stops_at_first_operand() {
        match parse(["a", "-n", "3"].map(OsStr::new), true, false) {
            Ok(Command::Run(o)) => {
                assert_eq!(o.n_units, 10);
                assert_eq!(o.files, ["a", "-n", "3"]);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}
