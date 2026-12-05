//! コマンドライン引数の解析 (GNU getopt_long 互換)。
//!
//! - 短いオプションの連結 (`-lw`)、`--` による終端、`-` (標準入力) に対応する。
//! - 長いオプションは一意に定まる範囲で省略できる (`--li` → `--lines`)。
//! - 環境変数 `POSIXLY_CORRECT` が無ければ、ファイル名の後ろのオプションも解釈する。

use std::ffi::OsString;

use fsh_common::osstr;
use fsh_common::quote::{locale_quote, locale_quote_bytes, shell_quote_os, Style};

/// 合計行を出力するタイミング (`--total=WHEN`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TotalMode {
    /// 入力が 2 つ以上のときだけ出力する (既定)。
    Auto,
    Always,
    /// 合計行だけを出力する。
    Only,
    Never,
}

const TOTAL_MODES: [(&str, TotalMode); 4] = [
    ("auto", TotalMode::Auto),
    ("always", TotalMode::Always),
    ("only", TotalMode::Only),
    ("never", TotalMode::Never),
];

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub lines: bool,
    pub words: bool,
    pub chars: bool,
    pub bytes: bool,
    pub max_line_length: bool,
    pub total: TotalMode,
    pub files0_from: Option<OsString>,
    pub files: Vec<OsString>,
}

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run(Options),
    Help,
    Version,
}

/// 引数のエラー。表示内容 (`wc: ` の後ろ、複数行可) を持つ。
/// 呼び出し側で `Try 'wc --help' ...` を続けて出力し、終了コード 1 で終了する。
#[derive(Debug, PartialEq, Eq)]
pub struct UsageError(pub String);

#[derive(Clone, Copy, PartialEq, Eq)]
enum LongOpt {
    Bytes,
    Chars,
    Lines,
    Files0From,
    MaxLineLength,
    Words,
    Total,
    /// GNU の隠しオプション。受け付けて無視する。
    Debug,
    Help,
    Version,
}

impl LongOpt {
    fn takes_arg(self) -> bool {
        matches!(self, LongOpt::Files0From | LongOpt::Total)
    }
}

const LONG_OPTS: [(&str, LongOpt); 10] = [
    ("bytes", LongOpt::Bytes),
    ("chars", LongOpt::Chars),
    ("lines", LongOpt::Lines),
    ("files0-from", LongOpt::Files0From),
    ("max-line-length", LongOpt::MaxLineLength),
    ("words", LongOpt::Words),
    ("total", LongOpt::Total),
    ("debug", LongOpt::Debug),
    ("help", LongOpt::Help),
    ("version", LongOpt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のファイル名以降をすべてファイル名として扱う。
/// `utf8` はエラーメッセージの引用符の選択に使う。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options {
        lines: false,
        words: false,
        chars: false,
        bytes: false,
        max_line_length: false,
        total: TotalMode::Auto,
        files0_from: None,
        files: Vec::new(),
    };
    let mut args = args.into_iter();
    let mut only_operands = false;

    while let Some(arg) = args.next() {
        if only_operands {
            opts.files.push(arg);
            continue;
        }
        let bytes = arg.as_encoded_bytes();
        if bytes == b"--" {
            only_operands = true;
        } else if let Some(long) = bytes.strip_prefix(b"--") {
            let (name, value) = match long.iter().position(|&b| b == b'=') {
                Some(eq) => (&long[..eq], Some(&long[eq + 1..])),
                None => (long, None),
            };
            let name_str = String::from_utf8_lossy(name);
            let opt = lookup_long(&name_str)?;
            let (opt_name, opt) = opt;
            let value: Option<OsString> = match (opt.takes_arg(), value) {
                (false, Some(_)) => {
                    return Err(UsageError(format!(
                        "option '--{opt_name}' doesn't allow an argument"
                    )));
                }
                (false, None) => None,
                (true, Some(v)) => Some(osstr::from_bytes(v)),
                (true, None) => match args.next() {
                    Some(v) => Some(v),
                    None => {
                        return Err(UsageError(format!(
                            "option '--{opt_name}' requires an argument"
                        )));
                    }
                },
            };
            match opt {
                LongOpt::Bytes => opts.bytes = true,
                LongOpt::Chars => opts.chars = true,
                LongOpt::Lines => opts.lines = true,
                LongOpt::Words => opts.words = true,
                LongOpt::MaxLineLength => opts.max_line_length = true,
                LongOpt::Files0From => opts.files0_from = value,
                LongOpt::Total => {
                    let value = value.unwrap_or_default();
                    opts.total = parse_total(&osstr::to_bytes(&value), utf8)?;
                }
                LongOpt::Debug => {}
                LongOpt::Help => return Ok(Command::Help),
                LongOpt::Version => return Ok(Command::Version),
            }
        } else if bytes.len() > 1 && bytes[0] == b'-' {
            for &c in &bytes[1..] {
                match c {
                    b'c' => opts.bytes = true,
                    b'm' => opts.chars = true,
                    b'l' => opts.lines = true,
                    b'w' => opts.words = true,
                    b'L' => opts.max_line_length = true,
                    _ => {
                        let shown = if c.is_ascii() {
                            char::from(c).to_string()
                        } else {
                            format!("\\{c:03o}")
                        };
                        return Err(UsageError(format!("invalid option -- '{shown}'")));
                    }
                }
            }
        } else {
            opts.files.push(arg);
            if posixly_correct {
                only_operands = true;
            }
        }
    }

    if !(opts.lines || opts.words || opts.chars || opts.bytes || opts.max_line_length) {
        opts.lines = true;
        opts.words = true;
        opts.bytes = true;
    }

    if opts.files0_from.is_some() {
        if let Some(extra) = opts.files.first() {
            return Err(UsageError(format!(
                "extra operand {}\nfile operands cannot be combined with --files0-from",
                shell_quote_os(extra, Style::Always, utf8)
            )));
        }
    }

    Ok(Command::Run(opts))
}

/// 長いオプション名を (省略形も含めて) 解決する。
fn lookup_long(name: &str) -> Result<(&'static str, LongOpt), UsageError> {
    if let Some(&(full, opt)) = LONG_OPTS.iter().find(|(full, _)| *full == name) {
        return Ok((full, opt));
    }
    let candidates: Vec<_> = if name.is_empty() {
        Vec::new()
    } else {
        LONG_OPTS
            .iter()
            .filter(|(full, _)| full.starts_with(name))
            .collect()
    };
    match candidates.as_slice() {
        [] => Err(UsageError(format!("unrecognized option '--{name}'"))),
        [&(full, opt)] => Ok((full, opt)),
        many => {
            let list: Vec<String> = many.iter().map(|(full, _)| format!("'--{full}'")).collect();
            Err(UsageError(format!(
                "option '--{name}' is ambiguous; possibilities: {}",
                list.join(" ")
            )))
        }
    }
}

/// `--total` の引数を解釈する (一意に定まる省略形を許す)。
fn parse_total(value: &[u8], utf8: bool) -> Result<TotalMode, UsageError> {
    if let Some(&(_, mode)) = TOTAL_MODES
        .iter()
        .find(|(name, _)| name.as_bytes() == value)
    {
        return Ok(mode);
    }
    let matches: Vec<_> = TOTAL_MODES
        .iter()
        .filter(|(name, _)| name.as_bytes().starts_with(value))
        .collect();
    let kind = match matches.as_slice() {
        [&(_, mode)] => return Ok(mode),
        [] => "invalid",
        _ => "ambiguous",
    };
    let mut msg = format!(
        "{kind} argument {} for {}\nValid arguments are:",
        locale_quote_bytes(value, utf8),
        locale_quote("--total", utf8)
    );
    for (name, _) in TOTAL_MODES {
        msg.push_str("\n  - ");
        msg.push_str(&locale_quote(name, utf8));
    }
    Err(UsageError(msg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    fn run(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), false, false)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn err(args: &[&str]) -> String {
        match run(args) {
            Err(UsageError(msg)) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn default_counts() {
        let o = opts(&[]);
        assert!(o.lines && o.words && o.bytes && !o.chars && !o.max_line_length);
        assert!(o.files.is_empty());
        assert_eq!(o.total, TotalMode::Auto);
    }

    #[test]
    fn short_options_combined_and_permuted() {
        let o = opts(&["a", "-lw", "b", "-L"]);
        assert!(o.lines && o.words && o.max_line_length && !o.bytes && !o.chars);
        assert_eq!(o.files, ["a", "b"]);
    }

    #[test]
    fn posixly_correct_stops_at_first_operand() {
        let args = ["a", "-l"].map(OsString::from);
        match parse(args, true, false) {
            Ok(Command::Run(o)) => {
                assert_eq!(o.files, ["a", "-l"]);
                assert!(o.lines && o.words && o.bytes);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn double_dash_and_stdin() {
        let o = opts(&["-c", "--", "-l", "-"]);
        assert!(o.bytes && !o.lines);
        assert_eq!(o.files, ["-l", "-"]);
        assert_eq!(opts(&["-"]).files, ["-"]);
    }

    #[test]
    fn long_options_and_abbreviations() {
        let o = opts(&["--lines", "--wor", "--m", "--c", "--b"]);
        assert!(o.lines && o.words && o.max_line_length && o.chars && o.bytes);
        assert_eq!(run(&["--he"]), Ok(Command::Help));
        assert_eq!(run(&["--version"]), Ok(Command::Version));
        // GNU の隠しオプション --debug は受け付けて無視する
        assert!(matches!(run(&["--debug", "--de"]), Ok(Command::Run(_))));
    }

    #[test]
    fn total_modes() {
        assert_eq!(opts(&["--total=always"]).total, TotalMode::Always);
        assert_eq!(opts(&["--total", "only"]).total, TotalMode::Only);
        assert_eq!(opts(&["--tot=ne"]).total, TotalMode::Never);
        assert_eq!(opts(&["--total=al"]).total, TotalMode::Always);
        assert_eq!(
            err(&["--total=bogus"]),
            "invalid argument 'bogus' for '--total'\nValid arguments are:\n  - 'auto'\n  - 'always'\n  - 'only'\n  - 'never'"
        );
        assert!(err(&["--total=a"]).starts_with("ambiguous argument 'a' for '--total'"));
        assert_eq!(err(&["--total"]), "option '--total' requires an argument");
        assert!(err(&["--total=a\nb"]).starts_with("invalid argument 'a\\nb' for '--total'"));
    }

    #[test]
    fn files0_from() {
        let o = opts(&["--files0-from=list", "-l"]);
        assert_eq!(o.files0_from.as_deref(), Some(OsStr::new("list")));
        let o = opts(&["--files0-from", "list"]);
        assert_eq!(o.files0_from.as_deref(), Some(OsStr::new("list")));
        assert_eq!(
            err(&["--files0-from=list", "a.txt"]),
            "extra operand 'a.txt'\nfile operands cannot be combined with --files0-from"
        );
    }

    #[test]
    fn errors() {
        assert_eq!(err(&["-x"]), "invalid option -- 'x'");
        assert_eq!(err(&["-lx"]), "invalid option -- 'x'");
        assert_eq!(err(&["--bogus"]), "unrecognized option '--bogus'");
        assert_eq!(
            err(&["--lines=3"]),
            "option '--lines' doesn't allow an argument"
        );
        assert_eq!(
            err(&["--li=3"]),
            "option '--lines' doesn't allow an argument"
        );
    }

    #[test]
    fn utf8_locale_uses_curly_quotes_for_argmatch() {
        let args = ["--total=x"].map(OsString::from);
        match parse(args, false, true) {
            Err(UsageError(msg)) => {
                assert!(msg
                    .starts_with("invalid argument \u{2018}x\u{2019} for \u{2018}--total\u{2019}"))
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}
