//! コマンドライン引数の解析 (GNU uniq の `main` の解析ループと同じ規則)。
//!
//! GNU uniq は `getopt_long` を `"-0123456789Dcdf:is:uw:z"` (先頭の `-` で
//! オペランドを出現順に返す `RETURN_IN_ORDER`) で呼び、次の旧形式も受け付ける。
//!
//! - `-N`: 数字の短いオプションを連ねて `--skip-fields=N` とする (`-1 -2` は 12)。
//!   `-f` の後の数字は値を 0 から数え直す。
//! - `+N`: オペランドのうち `+` で始まり符号なしの整数として読めるものは `--skip-chars=N`。
//!   ただし `_POSIX2_VERSION` が 200112 以上 200809 未満なら通常のオペランド。
//!   `--` より後ろのオペランドは常にファイル名。
//!
//! `POSIXLY_CORRECT` のときは、最初のファイル名より後ろの引数をすべてファイル名として扱う
//! (`--` もファイル名になる)。そうでなければファイル名の後ろのオプションも解釈する。

use std::cell::Cell;
use std::ffi::OsString;

use fsh_common::argmatch::xargmatch;
pub use fsh_common::getopt::UsageError;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;
use fsh_common::xstrtol::{self, Status};

/// 重複行のグループの区切り方 (`--all-repeated[=METHOD]`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delimit {
    /// 区切らない (既定)。
    None,
    /// 各グループの前に空行を出力する。
    Prepend,
    /// グループの間に空行を出力する。
    Separate,
}

const DELIMIT_METHODS: [(&str, Delimit); 3] = [
    ("none", Delimit::None),
    ("prepend", Delimit::Prepend),
    ("separate", Delimit::Separate),
];

/// 全行を出力してグループを区切る方法 (`--group[=METHOD]`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grouping {
    /// `--group` を指定していない。
    None,
    Prepend,
    Append,
    Separate,
    Both,
}

const GROUPING_METHODS: [(&str, Grouping); 4] = [
    ("prepend", Grouping::Prepend),
    ("append", Grouping::Append),
    ("separate", Grouping::Separate),
    ("both", Grouping::Both),
];

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// 比較の前に読み飛ばすフィールド数 (`-f`)。
    pub skip_fields: usize,
    /// フィールドの後に読み飛ばすバイト数 (`-s`)。
    pub skip_chars: usize,
    /// 比較するバイト数の上限 (`-w`)。
    pub check_chars: usize,
    /// 大文字・小文字を区別しない (`-i`)。
    pub ignore_case: bool,
    /// 行の区切り (`-z` なら NUL)。
    pub delim: u8,
    /// 出現回数を前に付ける (`-c`)。
    pub count: bool,
    /// 重複しない行を出力する (`-d` / `-D` で偽)。
    pub output_unique: bool,
    /// 重複する行のグループの先頭を出力する (`-u` で偽)。
    pub output_first_repeated: bool,
    /// 重複する行のグループの 2 行目以降を出力する (`-D`)。
    pub output_later_repeated: bool,
    pub delimit: Delimit,
    pub grouping: Grouping,
    /// 入力ファイル (`-` は標準入力)。
    pub input: OsString,
    /// 出力ファイル (`-` は標準出力)。
    pub output: OsString,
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
    /// 使い方の誤り (`Try 'uniq --help' ...` を続けて表示する)。
    Usage(UsageError),
    /// 数値の誤り (`uniq: MSG` だけを表示する)。ファイル名と同じく任意のバイト列を含む。
    Fatal(Vec<u8>),
}

impl From<UsageError> for ArgError {
    fn from(e: UsageError) -> Self {
        ArgError::Usage(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    /// 旧形式の `-N` の 1 桁。
    Digit(u8),
    Count,
    Repeated,
    AllRepeated,
    Group,
    IgnoreCase,
    Unique,
    SkipFields,
    SkipChars,
    CheckChars,
    ZeroTerminated,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn digit(d: u8) -> ShortOpt<Opt> {
    short(b'0' + d, HasArg::No, Opt::Digit(d))
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

const SHORT_OPTS: [ShortOpt<Opt>; 19] = [
    digit(0),
    digit(1),
    digit(2),
    digit(3),
    digit(4),
    digit(5),
    digit(6),
    digit(7),
    digit(8),
    digit(9),
    // -D は引数を取らない (省略可能な引数は --all-repeated だけ)
    short(b'D', HasArg::No, Opt::AllRepeated),
    short(b'c', HasArg::No, Opt::Count),
    short(b'd', HasArg::No, Opt::Repeated),
    short(b'f', HasArg::Required, Opt::SkipFields),
    short(b'i', HasArg::No, Opt::IgnoreCase),
    short(b's', HasArg::Required, Opt::SkipChars),
    short(b'u', HasArg::No, Opt::Unique),
    short(b'w', HasArg::Required, Opt::CheckChars),
    short(b'z', HasArg::No, Opt::ZeroTerminated),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 12] = [
    long("count", HasArg::No, Opt::Count),
    long("repeated", HasArg::No, Opt::Repeated),
    long("all-repeated", HasArg::Optional, Opt::AllRepeated),
    long("group", HasArg::Optional, Opt::Group),
    long("ignore-case", HasArg::No, Opt::IgnoreCase),
    long("unique", HasArg::No, Opt::Unique),
    long("skip-fields", HasArg::Required, Opt::SkipFields),
    long("skip-chars", HasArg::Required, Opt::SkipChars),
    long("check-chars", HasArg::Required, Opt::CheckChars),
    long("zero-terminated", HasArg::No, Opt::ZeroTerminated),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// `-f` の値がどの形式で指定されたか (GNU の `Skip_field_option_type`)。
#[derive(Clone, Copy, PartialEq, Eq)]
enum SkipFieldForm {
    None,
    Obsolete,
    New,
}

/// 環境に依存する解析の設定。
#[derive(Clone, Copy, Debug)]
pub struct Env {
    /// 環境変数 `POSIXLY_CORRECT` が設定されている。
    pub posixly_correct: bool,
    /// `_POSIX2_VERSION` が 200112 以上 200809 未満 (`+N` を受け付けない)。
    pub strict_posix2: bool,
    /// エラーメッセージの引用符の選択に使う。
    pub utf8: bool,
}

/// GNU の `size_opt`。符号なしの 10 進数 (接尾辞なし) を `usize` に変換する。
/// 大きすぎる値は `usize::MAX` にする。
fn size_opt(value: &OsString, msg: &str) -> Result<usize, ArgError> {
    let bytes = osstr::to_bytes(value);
    let parsed = xstrtol::xstrtoumax(&bytes, Some(""));
    match parsed.status {
        Status::Ok | Status::Overflow => Ok(usize::try_from(parsed.value).unwrap_or(usize::MAX)),
        _ => {
            let mut m = bytes.into_owned();
            m.extend_from_slice(b": ");
            m.extend_from_slice(msg.as_bytes());
            Err(ArgError::Fatal(m))
        }
    }
}

/// `+N` を `--skip-chars=N` として解釈できれば、その値。
fn obsolete_skip_chars(arg: &[u8]) -> Option<usize> {
    if arg.first() != Some(&b'+') {
        return None;
    }
    let parsed = xstrtol::xstrtoumax(arg, Some(""));
    if parsed.status != Status::Ok {
        return None;
    }
    usize::try_from(parsed.value).ok()
}

fn extra_operand(arg: &OsString, utf8: bool) -> ArgError {
    ArgError::Usage(UsageError(format!(
        "extra operand {}",
        locale_quote_bytes(&osstr::to_bytes(arg), utf8)
    )))
}

/// 引数 (プログラム名を除く) を解析する。
pub fn parse<I>(args: I, env: Env) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options {
        skip_fields: 0,
        skip_chars: 0,
        check_chars: usize::MAX,
        ignore_case: false,
        delim: b'\n',
        count: false,
        output_unique: true,
        output_first_repeated: true,
        output_later_repeated: false,
        delimit: Delimit::None,
        grouping: Grouping::None,
        input: OsString::from("-"),
        output: OsString::from("-"),
    };
    let mut files: Vec<OsString> = Vec::with_capacity(2);
    let mut skip_field_form = SkipFieldForm::None;
    // -c/-d/-D/-u のいずれかを指定した
    let mut output_option_used = false;

    // 解析器が読んだ要素の数。`--` の直後のオペランドを見分けるのに使う
    let consumed = Cell::new(0usize);
    let mut raw = args
        .into_iter()
        .inspect(|_| consumed.set(consumed.get() + 1));
    {
        let mut parser = Parser::new(&mut raw, &SHORT_OPTS, &LONG_OPTS, false);
        let mut after_double_dash = false;
        while !(env.posixly_correct && !files.is_empty()) {
            let before = consumed.get();
            let Some(arg) = parser.next() else {
                break;
            };
            let (opt, value) = match arg? {
                Arg::Operand(file) => {
                    // `--` を読み飛ばしてオペランドを返した (GNU では getopt が -1 を返した後)
                    if consumed.get() - before == 2 {
                        after_double_dash = true;
                    }
                    let skip = if after_double_dash || env.strict_posix2 {
                        None
                    } else {
                        obsolete_skip_chars(&osstr::to_bytes(&file))
                    };
                    match skip {
                        Some(n) => opts.skip_chars = n,
                        None if files.len() == 2 => return Err(extra_operand(&file, env.utf8)),
                        None => files.push(file),
                    }
                    continue;
                }
                Arg::Opt(opt, value) => (opt, value),
            };
            match opt {
                Opt::Digit(d) => {
                    if skip_field_form == SkipFieldForm::New {
                        opts.skip_fields = 0;
                    }
                    opts.skip_fields = opts
                        .skip_fields
                        .checked_mul(10)
                        .and_then(|v| v.checked_add(usize::from(d)))
                        .unwrap_or(usize::MAX);
                    skip_field_form = SkipFieldForm::Obsolete;
                }
                Opt::Count => {
                    opts.count = true;
                    output_option_used = true;
                }
                Opt::Repeated => {
                    opts.output_unique = false;
                    output_option_used = true;
                }
                Opt::AllRepeated => {
                    opts.output_unique = false;
                    opts.output_later_repeated = true;
                    opts.delimit = match value {
                        None => Delimit::None,
                        Some(v) => xargmatch(
                            "--all-repeated",
                            &osstr::to_bytes(&v),
                            &DELIMIT_METHODS,
                            env.utf8,
                        )?,
                    };
                    output_option_used = true;
                }
                Opt::Group => {
                    opts.grouping = match value {
                        None => Grouping::Separate,
                        Some(v) => {
                            xargmatch("--group", &osstr::to_bytes(&v), &GROUPING_METHODS, env.utf8)?
                        }
                    };
                }
                Opt::SkipFields => {
                    skip_field_form = SkipFieldForm::New;
                    opts.skip_fields = size_opt(
                        &value.unwrap_or_default(),
                        "invalid number of fields to skip",
                    )?;
                }
                Opt::IgnoreCase => opts.ignore_case = true,
                Opt::SkipChars => {
                    opts.skip_chars = size_opt(
                        &value.unwrap_or_default(),
                        "invalid number of bytes to skip",
                    )?;
                }
                Opt::Unique => {
                    opts.output_first_repeated = false;
                    output_option_used = true;
                }
                Opt::CheckChars => {
                    opts.check_chars = size_opt(
                        &value.unwrap_or_default(),
                        "invalid number of bytes to compare",
                    )?;
                }
                Opt::ZeroTerminated => opts.delim = 0,
                Opt::Help => return Ok(Command::Help),
                Opt::Version => return Ok(Command::Version),
            }
        }
    }
    // POSIXLY_CORRECT で打ち切った後の引数はすべてファイル名
    for file in raw {
        if files.len() == 2 {
            return Err(extra_operand(&file, env.utf8));
        }
        files.push(file);
    }

    if opts.grouping != Grouping::None && output_option_used {
        return Err(UsageError("--group is mutually exclusive with -c/-d/-D/-u".into()).into());
    }
    if opts.grouping != Grouping::None && opts.count {
        return Err(UsageError("grouping and printing repeat counts is meaningless".into()).into());
    }
    if opts.count && opts.output_later_repeated {
        return Err(UsageError(
            "printing all duplicated lines and repeat counts is meaningless".into(),
        )
        .into());
    }

    let mut files = files.into_iter();
    if let Some(input) = files.next() {
        opts.input = input;
    }
    if let Some(output) = files.next() {
        opts.output = output;
    }
    Ok(Command::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENV: Env = Env {
        posixly_correct: false,
        strict_posix2: false,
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

    fn fatal_err(args: &[&str]) -> String {
        match run_env(args, ENV) {
            Err(ArgError::Fatal(msg)) => String::from_utf8(msg).unwrap(),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn defaults() {
        let o = opts(&[]);
        assert_eq!(o.input, "-");
        assert_eq!(o.output, "-");
        assert_eq!(o.check_chars, usize::MAX);
        assert!(o.output_unique && o.output_first_repeated && !o.output_later_repeated);
        assert_eq!(o.delim, b'\n');
    }

    #[test]
    fn files_and_options_in_any_order() {
        let o = opts(&["in", "-c", "out", "-u"]);
        assert_eq!(
            (o.input.as_os_str(), o.output.as_os_str()),
            ("in".as_ref(), "out".as_ref())
        );
        assert!(o.count && !o.output_first_repeated);
        assert_eq!(usage_err(&["a", "b", "c"]), "extra operand 'c'");
    }

    #[test]
    fn obsolete_skip_fields() {
        assert_eq!(opts(&["-12"]).skip_fields, 12);
        assert_eq!(opts(&["-1", "-2"]).skip_fields, 12);
        assert_eq!(opts(&["-f", "3", "-5"]).skip_fields, 5);
        assert_eq!(opts(&["-5", "-f", "3"]).skip_fields, 3);
        assert_eq!(opts(&["-99999999999999999999999"]).skip_fields, usize::MAX);
    }

    #[test]
    fn obsolete_skip_chars() {
        let o = opts(&["+3", "in"]);
        assert_eq!(o.skip_chars, 3);
        assert_eq!(o.input, "in");
        // 2 つのファイルの後でも +N は使える
        assert_eq!(opts(&["a", "b", "+4"]).skip_chars, 4);
        // 数値として読めなければファイル名
        assert_eq!(opts(&["+x"]).input, "+x");
        assert_eq!(opts(&["+"]).input, "+");
        // `--` の後ろはファイル名
        let o = opts(&["--", "+3"]);
        assert_eq!((o.skip_chars, o.input.as_os_str()), (0, "+3".as_ref()));
        // POSIX 1003.1-2001 の厳密モードではファイル名
        let env = Env {
            strict_posix2: true,
            ..ENV
        };
        assert_eq!(opts_env(&["+3"], env).input, "+3");
    }

    #[test]
    fn posixly_correct_stops_after_first_file() {
        let env = Env {
            posixly_correct: true,
            ..ENV
        };
        let o = opts_env(&["-c", "in", "-u"], env);
        assert!(o.count && o.output_first_repeated);
        assert_eq!(
            (o.input.as_os_str(), o.output.as_os_str()),
            ("in".as_ref(), "-u".as_ref())
        );
        // `--` もファイル名になる
        match run_env(&["in", "--", "x"], env) {
            Err(ArgError::Usage(UsageError(m))) => assert_eq!(m, "extra operand 'x'"),
            other => panic!("unexpected: {other:?}"),
        }
        // 最初のファイルより前の +N は解釈する
        assert_eq!(opts_env(&["+2", "in", "+3"], env).output, "+3");
    }

    #[test]
    fn all_repeated_and_group() {
        let o = opts(&["-D"]);
        assert!(o.output_later_repeated && !o.output_unique);
        assert_eq!(o.delimit, Delimit::None);
        assert_eq!(opts(&["--all-repeated=sep"]).delimit, Delimit::Separate);
        assert_eq!(opts(&["--all=p"]).delimit, Delimit::Prepend);
        // 省略可能な引数は次の要素を取らない
        assert_eq!(opts(&["--all-repeated", "separate"]).input, "separate");
        assert_eq!(opts(&["--group"]).grouping, Grouping::Separate);
        assert_eq!(opts(&["--gr=b"]).grouping, Grouping::Both);
        assert_eq!(opts(&["--group=append"]).grouping, Grouping::Append);
        assert_eq!(
            usage_err(&["--all-repeated=x"]),
            "invalid argument 'x' for '--all-repeated'\nValid arguments are:\n  - 'none'\n  - 'prepend'\n  - 'separate'"
        );
        assert!(usage_err(&["--group="]).starts_with("ambiguous argument '' for '--group'"));
    }

    #[test]
    fn conflicts() {
        for args in [
            &["--group", "-c"][..],
            &["-u", "--group"],
            &["--group", "-D"],
        ] {
            assert_eq!(
                usage_err(args),
                "--group is mutually exclusive with -c/-d/-D/-u"
            );
        }
        assert_eq!(
            usage_err(&["-cD"]),
            "printing all duplicated lines and repeat counts is meaningless"
        );
    }

    #[test]
    fn numbers() {
        let o = opts(&["-f", "2", "-s3", "--check-chars=4"]);
        assert_eq!((o.skip_fields, o.skip_chars, o.check_chars), (2, 3, 4));
        assert_eq!(opts(&["-w", " +5"]).check_chars, 5);
        assert_eq!(
            opts(&["-s", "99999999999999999999999"]).skip_chars,
            usize::MAX
        );
        assert_eq!(
            fatal_err(&["-f", "x"]),
            "x: invalid number of fields to skip"
        );
        assert_eq!(
            fatal_err(&["-s", "-1"]),
            "-1: invalid number of bytes to skip"
        );
        assert_eq!(
            fatal_err(&["-w", ""]),
            ": invalid number of bytes to compare"
        );
        assert_eq!(
            fatal_err(&["-w", "1k"]),
            "1k: invalid number of bytes to compare"
        );
    }

    #[test]
    fn help_version_and_errors_in_order() {
        assert_eq!(run_env(&["--help", "--bogus"], ENV), Ok(Command::Help));
        assert_eq!(run_env(&["--vers"], ENV), Ok(Command::Version));
        assert_eq!(
            usage_err(&["--bogus", "--help"]),
            "unrecognized option '--bogus'"
        );
        assert_eq!(
            fatal_err(&["-f", "x", "--help"]),
            "x: invalid number of fields to skip"
        );
        assert_eq!(usage_err(&["-x"]), "invalid option -- 'x'");
        assert_eq!(usage_err(&["-f"]), "option requires an argument -- 'f'");
    }
}
