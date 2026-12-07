//! コマンドライン引数の解析 (GNU coreutils 9.4 の readlink.c と同じ解釈)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use realpath::canon::Mode;

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// 正規化の方法 (`-f`・`-e`・`-m`)。`None` ならシンボリックリンクの値を出力する。
    pub mode: Option<Mode>,
    /// 区切りを出力しない (`-n`)。
    pub no_newline: bool,
    /// エラーメッセージを表示する (`-v`。既定は表示しない)。
    pub verbose: bool,
    /// 各行の終わり (`-z` なら NUL)。
    pub line_end: u8,
    /// 処理するファイル。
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
    Canonicalize,
    Existing,
    Missing,
    NoNewline,
    Quiet,
    Verbose,
    Zero,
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

const fn long(name: &'static str, id: Opt) -> LongOpt<Opt> {
    LongOpt {
        name,
        has_arg: HasArg::No,
        id,
    }
}

/// GNU の `"efmnqsvz"`。
const SHORT_OPTS: [ShortOpt<Opt>; 8] = [
    short(b'e', Opt::Existing),
    short(b'f', Opt::Canonicalize),
    short(b'm', Opt::Missing),
    short(b'n', Opt::NoNewline),
    short(b'q', Opt::Quiet),
    short(b's', Opt::Quiet),
    short(b'v', Opt::Verbose),
    short(b'z', Opt::Zero),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 10] = [
    long("canonicalize", Opt::Canonicalize),
    long("canonicalize-existing", Opt::Existing),
    long("canonicalize-missing", Opt::Missing),
    long("no-newline", Opt::NoNewline),
    long("quiet", Opt::Quiet),
    long("silent", Opt::Quiet),
    long("verbose", Opt::Verbose),
    long("zero", Opt::Zero),
    long("help", Opt::Help),
    long("version", Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
pub fn parse<I>(args: I, posixly_correct: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut o = Options {
        mode: None,
        no_newline: false,
        verbose: false,
        line_end: b'\n',
        files: Vec::new(),
    };
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(name) => o.files.push(name),
            Arg::Opt(Opt::Existing, _) => o.mode = Some(Mode::Existing),
            Arg::Opt(Opt::Canonicalize, _) => o.mode = Some(Mode::AllButLast),
            Arg::Opt(Opt::Missing, _) => o.mode = Some(Mode::Missing),
            Arg::Opt(Opt::NoNewline, _) => o.no_newline = true,
            Arg::Opt(Opt::Quiet, _) => o.verbose = false,
            Arg::Opt(Opt::Verbose, _) => o.verbose = true,
            Arg::Opt(Opt::Zero, _) => o.line_end = 0,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    if o.files.is_empty() {
        return Err(UsageError("missing operand".to_owned()));
    }
    Ok(Command::Run(o))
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
    fn options() {
        let o = opts(&["x"]);
        assert_eq!((o.mode, o.verbose, o.no_newline), (None, false, false));
        assert_eq!(opts(&["-fem", "x"]).mode, Some(Mode::Missing));
        assert_eq!(opts(&["-mf", "x"]).mode, Some(Mode::AllButLast));
        assert_eq!(opts(&["--canonicalize-e", "x"]).mode, Some(Mode::Existing));
        assert!(opts(&["-v", "x"]).verbose);
        assert!(!opts(&["-vs", "x"]).verbose);
        assert!(!opts(&["-v", "--sil", "x"]).verbose);
        let o = opts(&["x", "-nz"]);
        assert_eq!((o.no_newline, o.line_end), (true, 0));
    }

    #[test]
    fn errors_and_help() {
        assert_eq!(run(&[]), Err(UsageError("missing operand".into())));
        assert_eq!(run(&["-n"]), Err(UsageError("missing operand".into())));
        assert_eq!(run(&["x", "--he"]), Ok(Command::Help));
        // --canonicalize と --canonicalize-existing 等の省略形は曖昧
        assert!(run(&["--canon", "x"]).is_err());
    }
}
