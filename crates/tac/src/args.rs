//! コマンドライン引数の解析 (GNU coreutils 9.4 の tac.c と同じ解釈)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// 区切り文字列 (`-s`)。既定は改行。
    pub separator: Vec<u8>,
    /// 区切りを正規表現として扱う (`-r`)。
    pub regex: bool,
    /// 区切りを後ろのレコードの先頭に付ける (`-b`)。偽なら前のレコードの末尾に付ける。
    pub before: bool,
    pub files: Vec<OsString>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            separator: b"\n".to_vec(),
            regex: false,
            before: false,
            files: Vec::new(),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Before,
    Regex,
    Separator,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"brs:"`。
const SHORT_OPTS: [ShortOpt<Opt>; 3] = [
    short(b'b', HasArg::No, Opt::Before),
    short(b'r', HasArg::No, Opt::Regex),
    short(b's', HasArg::Required, Opt::Separator),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 5] = [
    long("before", HasArg::No, Opt::Before),
    long("regex", HasArg::No, Opt::Regex),
    long("separator", HasArg::Required, Opt::Separator),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のファイル名以降をすべてファイル名として扱う。
pub fn parse<I>(args: I, posixly_correct: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options::default();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(file) => opts.files.push(file),
            Arg::Opt(Opt::Before, _) => opts.before = true,
            Arg::Opt(Opt::Regex, _) => opts.regex = true,
            Arg::Opt(Opt::Separator, value) => {
                opts.separator = osstr::to_bytes(&value.unwrap_or_default()).into_owned();
            }
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    Ok(Command::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), false)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn defaults() {
        assert_eq!(opts(&[]), Options::default());
        assert_eq!(Options::default().separator, b"\n");
    }

    #[test]
    fn options() {
        let o = opts(&["-brs", "x", "f"]);
        assert!(o.before && o.regex);
        assert_eq!(o.separator, b"x");
        assert_eq!(o.files, ["f"]);
        let o = opts(&["f", "--sep=", "--reg", "--bef", "g"]);
        assert!(o.before && o.regex && o.separator.is_empty());
        assert_eq!(o.files, ["f", "g"]);
        // 後に指定したものが優先される
        assert_eq!(opts(&["-sa", "-s", "b"]).separator, b"b");
        assert_eq!(opts(&["--", "-b"]).files, ["-b"]);
    }

    #[test]
    fn errors_and_help() {
        assert_eq!(
            run(&["-x"]),
            Err(UsageError("invalid option -- 'x'".into()))
        );
        assert_eq!(
            run(&["-s"]),
            Err(UsageError("option requires an argument -- 's'".into()))
        );
        assert_eq!(run(&["--he", "-x"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
    }

    #[test]
    fn posixly_correct_stops_at_first_operand() {
        match parse(["a", "-b"].map(OsString::from), true) {
            Ok(Command::Run(o)) => {
                assert!(!o.before);
                assert_eq!(o.files, ["a", "-b"]);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}
