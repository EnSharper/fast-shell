//! コマンドライン引数の解析 (`fsh_common::getopt` を使う GNU getopt_long 互換)。

use std::ffi::OsString;

pub use fsh_common::getopt::UsageError;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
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

const fn short(ch: u8, id: Opt) -> ShortOpt<Opt> {
    ShortOpt {
        ch,
        has_arg: HasArg::No,
        id,
    }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

const SHORT_OPTS: [ShortOpt<Opt>; 5] = [
    short(b'c', Opt::Bytes),
    short(b'm', Opt::Chars),
    short(b'l', Opt::Lines),
    short(b'L', Opt::MaxLineLength),
    short(b'w', Opt::Words),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 10] = [
    long("bytes", HasArg::No, Opt::Bytes),
    long("chars", HasArg::No, Opt::Chars),
    long("lines", HasArg::No, Opt::Lines),
    long("words", HasArg::No, Opt::Words),
    long("debug", HasArg::No, Opt::Debug),
    long("files0-from", HasArg::Required, Opt::Files0From),
    long("max-line-length", HasArg::No, Opt::MaxLineLength),
    long("total", HasArg::Required, Opt::Total),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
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

    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(file) => opts.files.push(file),
            Arg::Opt(opt, value) => match opt {
                Opt::Bytes => opts.bytes = true,
                Opt::Chars => opts.chars = true,
                Opt::Lines => opts.lines = true,
                Opt::Words => opts.words = true,
                Opt::MaxLineLength => opts.max_line_length = true,
                Opt::Files0From => opts.files0_from = value,
                Opt::Total => {
                    let value = value.unwrap_or_default();
                    opts.total = parse_total(&osstr::to_bytes(&value), utf8)?;
                }
                Opt::Debug => {}
                Opt::Help => return Ok(Command::Help),
                Opt::Version => return Ok(Command::Version),
            },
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
        // glibc と同じく `=VALUE` を含めて表示する
        assert_eq!(err(&["--bogus=1"]), "unrecognized option '--bogus=1'");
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
