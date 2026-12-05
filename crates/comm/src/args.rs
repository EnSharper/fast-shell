//! コマンドライン引数の解析 (GNU comm の `main` の解析ループと同じ規則)。
//!
//! GNU comm は `getopt_long` を `"123z"` で呼ぶ (オペランドとオプションの順序は自由。
//! `POSIXLY_CORRECT` のときは最初のオペランド以降をすべてオペランドとして扱う)。
//! オプションは出現順に処理するため、`--help` より前の誤りはエラーになる。

use std::ffi::OsString;

pub use fsh_common::getopt::UsageError;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;

/// 入力の並びを検査するかどうか (GNU の `check_input_order`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckOrder {
    /// 対にならない行があった後だけ検査し、崩れていたら警告する (既定)。
    Default,
    /// 常に検査し、崩れていたらエラーで終了する (`--check-order`)。
    Enabled,
    /// 検査しない (`--nocheck-order`)。
    Disabled,
}

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// FILE1 だけにある行を出力する (`-1` で偽)。
    pub only_file_1: bool,
    /// FILE2 だけにある行を出力する (`-2` で偽)。
    pub only_file_2: bool,
    /// 両方にある行を出力する (`-3` で偽)。
    pub both: bool,
    pub check_order: CheckOrder,
    /// 列の区切り。空文字列を指定した場合は NUL 1 バイト (GNU と同じ)。
    pub col_sep: Vec<u8>,
    /// 最後に件数の要約を出力する (`--total`)。
    pub total: bool,
    /// 行の区切り (`-z` なら NUL)。
    pub delim: u8,
    /// FILE1 と FILE2 (`-` は標準入力)。
    pub files: [OsString; 2],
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
    /// 使い方の誤り (`Try 'comm --help' ...` を続けて表示する)。
    Usage(UsageError),
    /// `comm: MSG` だけを表示する誤り。
    Fatal(String),
}

impl From<UsageError> for ArgError {
    fn from(e: UsageError) -> Self {
        ArgError::Usage(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    SuppressFile1,
    SuppressFile2,
    SuppressBoth,
    ZeroTerminated,
    CheckOrder,
    NoCheckOrder,
    OutputDelimiter,
    Total,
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

const SHORT_OPTS: [ShortOpt<Opt>; 4] = [
    short(b'1', Opt::SuppressFile1),
    short(b'2', Opt::SuppressFile2),
    short(b'3', Opt::SuppressBoth),
    short(b'z', Opt::ZeroTerminated),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 7] = [
    long("check-order", HasArg::No, Opt::CheckOrder),
    long("nocheck-order", HasArg::No, Opt::NoCheckOrder),
    long("output-delimiter", HasArg::Required, Opt::OutputDelimiter),
    long("total", HasArg::No, Opt::Total),
    long("zero-terminated", HasArg::No, Opt::ZeroTerminated),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 環境に依存する解析の設定。
#[derive(Clone, Copy, Debug)]
pub struct Env {
    /// 環境変数 `POSIXLY_CORRECT` が設定されている。
    pub posixly_correct: bool,
    /// エラーメッセージの引用符の選択に使う。
    pub utf8: bool,
}

/// 引数 (プログラム名を除く) を解析する。
pub fn parse<I>(args: I, env: Env) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut only_file_1 = true;
    let mut only_file_2 = true;
    let mut both = true;
    let mut check_order = CheckOrder::Default;
    let mut total = false;
    let mut delim = b'\n';
    // 指定された区切り (GNU の `col_sep_len` が 0 でない状態)
    let mut col_sep: Option<Vec<u8>> = None;
    let mut operands: Vec<OsString> = Vec::with_capacity(2);

    let parser = Parser::new(args, &SHORT_OPTS, &LONG_OPTS, env.posixly_correct);
    for arg in parser {
        let (opt, value) = match arg? {
            Arg::Operand(file) => {
                operands.push(file);
                continue;
            }
            Arg::Opt(opt, value) => (opt, value),
        };
        match opt {
            Opt::SuppressFile1 => only_file_1 = false,
            Opt::SuppressFile2 => only_file_2 = false,
            Opt::SuppressBoth => both = false,
            Opt::ZeroTerminated => delim = 0,
            Opt::CheckOrder => check_order = CheckOrder::Enabled,
            Opt::NoCheckOrder => check_order = CheckOrder::Disabled,
            Opt::OutputDelimiter => {
                let value = osstr::to_bytes(&value.unwrap_or_default()).into_owned();
                if col_sep.as_ref().is_some_and(|prev| *prev != value) {
                    return Err(ArgError::Fatal(
                        "multiple output delimiters specified".into(),
                    ));
                }
                col_sep = Some(value);
            }
            Opt::Total => total = true,
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }

    // オペランドは GNU の getopt で並べ替えた後の argv の末尾に当たる
    if operands.len() < 2 {
        return Err(match operands.last() {
            None => UsageError("missing operand".into()),
            Some(last) => UsageError(format!(
                "missing operand after {}",
                locale_quote_bytes(&osstr::to_bytes(last), env.utf8)
            )),
        }
        .into());
    }
    if let Some(extra) = operands.get(2) {
        return Err(UsageError(format!(
            "extra operand {}",
            locale_quote_bytes(&osstr::to_bytes(extra), env.utf8)
        ))
        .into());
    }
    let mut operands = operands.into_iter();
    let files = [
        operands.next().expect("2 つのオペランド"),
        operands.next().expect("2 つのオペランド"),
    ];

    // 空文字列の区切りは NUL 1 バイトとして出力する (GNU の `col_sep_len = 1`)
    let col_sep = match col_sep {
        None => b"\t".to_vec(),
        Some(sep) if sep.is_empty() => vec![0],
        Some(sep) => sep,
    };
    Ok(Command::Run(Options {
        only_file_1,
        only_file_2,
        both,
        check_order,
        col_sep,
        total,
        delim,
        files,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENV: Env = Env {
        posixly_correct: false,
        utf8: false,
    };

    fn run_env(args: &[&str], env: Env) -> Result<Command, ArgError> {
        parse(args.iter().map(OsString::from), env)
    }

    fn opts_env(args: &[&str], env: Env) -> Options {
        match run_env(args, env) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn opts(args: &[&str]) -> Options {
        opts_env(args, ENV)
    }

    fn usage_err(args: &[&str]) -> String {
        match run_env(args, ENV) {
            Err(ArgError::Usage(UsageError(msg))) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn defaults() {
        let o = opts(&["a", "b"]);
        assert!(o.only_file_1 && o.only_file_2 && o.both && !o.total);
        assert_eq!(o.check_order, CheckOrder::Default);
        assert_eq!(o.col_sep, b"\t");
        assert_eq!(o.delim, b'\n');
        assert_eq!(o.files, [OsString::from("a"), OsString::from("b")]);
    }

    #[test]
    fn suppress_columns_and_options_after_operands() {
        let o = opts(&["a", "-12", "b", "-z", "--tot"]);
        assert!(!o.only_file_1 && !o.only_file_2 && o.both && o.total);
        assert_eq!(o.delim, 0);
        let o = opts(&["-3", "--check", "a", "b", "--noch"]);
        assert!(!o.both);
        assert_eq!(o.check_order, CheckOrder::Disabled);
        assert_eq!(
            opts(&["--nocheck-order", "--check-order", "a", "b"]).check_order,
            CheckOrder::Enabled
        );
    }

    #[test]
    fn output_delimiter() {
        assert_eq!(opts(&["--output-delimiter=::", "a", "b"]).col_sep, b"::");
        assert_eq!(opts(&["--output-delimiter", "", "a", "b"]).col_sep, b"\0");
        // 同じ値なら何度指定してもよい
        assert_eq!(
            opts(&["--output-d=x", "--output-delimiter=x", "a", "b"]).col_sep,
            b"x"
        );
        assert_eq!(
            opts(&["--output-d=", "--output-delimiter=", "a", "b"]).col_sep,
            b"\0"
        );
        for args in [
            &["--output-delimiter=x", "--output-delimiter=y", "a", "b"][..],
            &["--output-delimiter=", "--output-delimiter=\t", "a", "b"],
            // 区切りの誤りは --help より先に処理する
            &["--output-delimiter=x", "--output-delimiter=y", "--help"],
        ] {
            assert_eq!(
                run_env(args, ENV),
                Err(ArgError::Fatal(
                    "multiple output delimiters specified".into()
                ))
            );
        }
        // 引数が無い
        assert_eq!(
            usage_err(&["--output-delimiter"]),
            "option '--output-delimiter' requires an argument"
        );
    }

    #[test]
    fn operands() {
        assert_eq!(usage_err(&[]), "missing operand");
        assert_eq!(usage_err(&["-1", "a"]), "missing operand after 'a'");
        assert_eq!(usage_err(&["a", "b", "c", "d"]), "extra operand 'c'");
        // --output-delimiter が次の要素を取る
        assert_eq!(
            usage_err(&["--output-delim", "a", "b"]),
            "missing operand after 'b'"
        );
        let o = opts(&["--", "-1", "-2"]);
        assert!(o.only_file_1);
        assert_eq!(o.files, [OsString::from("-1"), OsString::from("-2")]);
    }

    #[test]
    fn posixly_correct_stops_at_first_operand() {
        let env = Env {
            posixly_correct: true,
            utf8: false,
        };
        let o = opts_env(&["-2", "a", "-1"], env);
        assert!(o.only_file_1 && !o.only_file_2);
        assert_eq!(o.files, [OsString::from("a"), OsString::from("-1")]);
    }

    #[test]
    fn help_version_and_errors_in_order() {
        assert_eq!(run_env(&["--help", "--bogus"], ENV), Ok(Command::Help));
        assert_eq!(run_env(&["--vers"], ENV), Ok(Command::Version));
        assert_eq!(
            run_env(&["-4", "--help"], ENV),
            Err(ArgError::Usage(UsageError("invalid option -- '4'".into())))
        );
        assert_eq!(
            usage_err(&["--bogus", "--help"]),
            "unrecognized option '--bogus'"
        );
        assert_eq!(opts(&["--c", "a", "b"]).check_order, CheckOrder::Enabled);
    }
}
