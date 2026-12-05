//! コマンドライン引数の解析 (GNU coreutils 9.4 の shuf.c と同じ解釈)。
//!
//! GNU はオプションを読みながら値を検査し、誤りがあればその場で終了する。
//! そのため、ここでも `getopt` の順に処理し、最初の誤りを返す
//! (`shuf -n x --help` はエラー、`shuf --help -n x` はヘルプ)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;
use fsh_common::xstrtol::{xstrtoumax, Status, EOVERFLOW_MESSAGE};

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// 引数を入力の行とする (`-e`)。
    pub echo: bool,
    /// 入力の範囲 `LO-HI` (`-i`)。
    pub range: Option<(usize, usize)>,
    /// 出力する行数の上限 (`-n`)。指定が無ければ `usize::MAX` (GNU の `SIZE_MAX`)。
    pub head: usize,
    /// 出力先 (`-o`)。
    pub output: Option<OsString>,
    /// 乱数源のファイル (`--random-source`)。
    pub random_source: Option<OsString>,
    /// 同じ行を繰り返し選んでよい (`-r`)。
    pub repeat: bool,
    /// 行の区切り (`-z` なら NUL)。
    pub eol: u8,
    /// オペランド (ファイル名か、`-e` では入力の行)。
    pub operands: Vec<OsString>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            echo: false,
            range: None,
            head: usize::MAX,
            output: None,
            random_source: None,
            repeat: false,
            eol: b'\n',
            operands: Vec::new(),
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
pub enum ParseError {
    /// `Try 'shuf --help'` を続けて表示するエラー (GNU の `usage (EXIT_FAILURE)`)。
    Usage(UsageError),
    /// メッセージだけを表示して終了するエラー (GNU の `error (EXIT_FAILURE, ...)`)。
    Fatal(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Echo,
    InputRange,
    HeadCount,
    Output,
    RandomSource,
    Repeat,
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

/// GNU の `"ei:n:o:rz"`。
const SHORT_OPTS: [ShortOpt<Opt>; 6] = [
    short(b'e', HasArg::No, Opt::Echo),
    short(b'i', HasArg::Required, Opt::InputRange),
    short(b'n', HasArg::Required, Opt::HeadCount),
    short(b'o', HasArg::Required, Opt::Output),
    short(b'r', HasArg::No, Opt::Repeat),
    short(b'z', HasArg::No, Opt::Zero),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 9] = [
    long("echo", HasArg::No, Opt::Echo),
    long("input-range", HasArg::Required, Opt::InputRange),
    long("head-count", HasArg::Required, Opt::HeadCount),
    long("output", HasArg::Required, Opt::Output),
    long("random-source", HasArg::Required, Opt::RandomSource),
    long("repeat", HasArg::No, Opt::Repeat),
    long("zero-terminated", HasArg::No, Opt::Zero),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱う。
/// `utf8` はエラーメッセージの引用符の選択に使う。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ParseError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options::default();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let (opt, value) = match arg.map_err(ParseError::Usage)? {
            Arg::Operand(s) => {
                opts.operands.push(s);
                continue;
            }
            Arg::Opt(opt, value) => (opt, value.unwrap_or_default()),
        };
        match opt {
            Opt::Echo => opts.echo = true,
            Opt::InputRange => {
                if opts.range.is_some() {
                    return Err(ParseError::Fatal("multiple -i options specified".into()));
                }
                let v = osstr::to_bytes(&value);
                opts.range = Some(parse_range(&v).map_err(|overflow| {
                    let mut msg = format!("invalid input range: {}", locale_quote_bytes(&v, utf8));
                    if overflow {
                        msg.push_str(": ");
                        msg.push_str(EOVERFLOW_MESSAGE);
                    }
                    ParseError::Fatal(msg)
                })?);
            }
            Opt::HeadCount => {
                let v = osstr::to_bytes(&value);
                let p = xstrtoumax(&v, Some(""));
                match p.status {
                    Status::Ok => {
                        let n = usize::try_from(p.value).unwrap_or(usize::MAX);
                        opts.head = opts.head.min(n);
                    }
                    // GNU はあふれた値を無視する (指定が無いのと同じ)
                    Status::Overflow => {}
                    _ => {
                        return Err(ParseError::Fatal(format!(
                            "invalid line count: {}",
                            locale_quote_bytes(&v, utf8)
                        )))
                    }
                }
            }
            Opt::Output => {
                if opts.output.as_ref().is_some_and(|o| *o != value) {
                    return Err(ParseError::Fatal("multiple output files specified".into()));
                }
                opts.output = Some(value);
            }
            Opt::RandomSource => {
                if opts.random_source.as_ref().is_some_and(|o| *o != value) {
                    return Err(ParseError::Fatal(
                        "multiple random sources specified".into(),
                    ));
                }
                opts.random_source = Some(value);
            }
            Opt::Repeat => opts.repeat = true,
            Opt::Zero => opts.eol = 0,
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }
    Ok(Command::Run(opts))
}

/// `-i LO-HI` の値を解析する。誤りなら `Err(あふれたか)` (あふれたなら GNU は
/// `EOVERFLOW` の文言を付ける)。
///
/// GNU と同じく、`HI` が `LO - 1` なら 0 行の範囲として受け付ける。
fn parse_range(v: &[u8]) -> Result<(usize, usize), bool> {
    let lo = xstrtoumax(v, None);
    let (lo, hi) = match lo.status {
        Status::Ok => {
            let lo_value = usize::try_from(lo.value).map_err(|_| true)?;
            if v.get(lo.end) != Some(&b'-') {
                return Err(false);
            }
            let hi = xstrtoumax(&v[lo.end + 1..], Some(""));
            match hi.status {
                Status::Ok => (lo_value, usize::try_from(hi.value).map_err(|_| true)?),
                s => return Err(s == Status::Overflow),
            }
        }
        s => return Err(s == Status::Overflow),
    };
    let n_lines = hi.wrapping_sub(lo).wrapping_add(1);
    if (lo <= hi) == (n_lines == 0) {
        return Err(false);
    }
    Ok((lo, hi))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, ParseError> {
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
            Err(ParseError::Fatal(m)) => m,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn defaults_and_flags() {
        assert_eq!(opts(&[]), Options::default());
        let o = opts(&["-erz", "a", "-n", "3", "b", "--rand=x", "-o", "out"]);
        assert!(o.echo && o.repeat);
        assert_eq!(o.eol, 0);
        assert_eq!(o.head, 3);
        assert_eq!(o.output.as_deref(), Some("out".as_ref()));
        assert_eq!(o.random_source.as_deref(), Some("x".as_ref()));
        assert_eq!(o.operands, ["a", "b"]);
    }

    #[test]
    fn head_count() {
        assert_eq!(opts(&["-n5", "-n", "3", "-n9"]).head, 3);
        assert_eq!(opts(&["-n", " +7"]).head, 7);
        // あふれた値は無視する
        assert_eq!(opts(&["-n", "99999999999999999999999"]).head, usize::MAX);
        assert_eq!(fatal(&["-n", "1k"]), "invalid line count: '1k'");
        assert_eq!(fatal(&["-n", "-1"]), "invalid line count: '-1'");
        assert_eq!(fatal(&["-n", ""]), "invalid line count: ''");
    }

    #[test]
    fn ranges() {
        assert_eq!(opts(&["-i", "1-10"]).range, Some((1, 10)));
        assert_eq!(opts(&["-i", " 3- 5"]).range, Some((3, 5)));
        assert_eq!(opts(&["-i", "5-4"]).range, Some((5, 4)));
        assert_eq!(fatal(&["-i", "5-3"]), "invalid input range: '5-3'");
        assert_eq!(fatal(&["-i", "1"]), "invalid input range: '1'");
        assert_eq!(fatal(&["-i", "1-2x"]), "invalid input range: '1-2x'");
        assert_eq!(fatal(&["-i", "a-2"]), "invalid input range: 'a-2'");
        assert_eq!(
            fatal(&["-i", "1-99999999999999999999"]),
            "invalid input range: '1-99999999999999999999': Value too large for defined data type"
        );
        assert_eq!(
            fatal(&["-i", "1-2", "-i", "1-2"]),
            "multiple -i options specified"
        );
    }

    #[test]
    fn duplicates() {
        assert_eq!(opts(&["-o", "a", "-o", "a"]).output.unwrap(), "a");
        assert_eq!(
            fatal(&["-o", "a", "-o", "b"]),
            "multiple output files specified"
        );
        assert_eq!(
            fatal(&["--random-source=a", "--random-source=b"]),
            "multiple random sources specified"
        );
    }

    #[test]
    fn help_and_order() {
        assert_eq!(run(&["--hel", "-n", "x"]), Ok(Command::Help));
        assert!(matches!(run(&["--he"]), Err(ParseError::Usage(_))));
        assert!(matches!(
            run(&["-n", "x", "--help"]),
            Err(ParseError::Fatal(_))
        ));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
        assert_eq!(
            run(&["-x"]),
            Err(ParseError::Usage(UsageError(
                "invalid option -- 'x'".into()
            )))
        );
    }
}
