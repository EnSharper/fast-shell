//! コマンドライン引数の解析 (GNU coreutils 9.4 の sync.c と同じ解釈)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// 解析済みのオプション。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// `-d`, `--data`
    pub data: bool,
    /// `-f`, `--file-system`
    pub file_system: bool,
    /// ファイルの引数 (指定の順)。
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
    Data,
    FileSystem,
    Help,
    Version,
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の optstring `"df"`。
const SHORT_OPTS: [ShortOpt<Opt>; 2] = [
    ShortOpt {
        ch: b'd',
        has_arg: HasArg::No,
        id: Opt::Data,
    },
    ShortOpt {
        ch: b'f',
        has_arg: HasArg::No,
        id: Opt::FileSystem,
    },
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 4] = [
    long("data", HasArg::No, Opt::Data),
    long("file-system", HasArg::No, Opt::FileSystem),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` は `POSIXLY_CORRECT` が設定されているか (最初のオペランド以降は
/// オプションとみなさない)。`--help`・`--version` は読んだ時点で返す (GNU と同じく、
/// 後ろの不正なオプションや `-d` と `-f` の同時指定より優先する)。
pub fn parse<I>(args: I, posixly_correct: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options::default();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(op) => opts.files.push(op),
            Arg::Opt(Opt::Data, _) => opts.data = true,
            Arg::Opt(Opt::FileSystem, _) => opts.file_system = true,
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

    fn usage(args: &[&str]) -> String {
        match run(args) {
            Err(UsageError(msg)) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn options() {
        assert_eq!(opts(&[]), Options::default());
        let o = opts(&["a", "-d", "b"]);
        assert!(o.data && !o.file_system);
        assert_eq!(o.files, ["a", "b"]);
        let o = opts(&["-df", "--", "-x"]);
        assert!(o.data && o.file_system);
        assert_eq!(o.files, ["-x"]);
        assert!(opts(&["--d"]).data);
        let o = opts(&["--da", "--file"]);
        assert!(o.data && o.file_system);
    }

    #[test]
    fn help_and_version() {
        assert_eq!(run(&["-df", "--help"]), Ok(Command::Help));
        assert_eq!(run(&["--vers", "--help"]), Ok(Command::Version));
        assert_eq!(run(&["--help", "-x"]), Ok(Command::Help));
        assert_eq!(usage(&["-x", "--help"]), "invalid option -- 'x'");
    }

    #[test]
    fn usage_errors() {
        assert_eq!(usage(&["-x"]), "invalid option -- 'x'");
        assert_eq!(usage(&["--foo"]), "unrecognized option '--foo'");
        assert_eq!(
            usage(&["--data=1"]),
            "option '--data' doesn't allow an argument"
        );
    }

    #[test]
    fn posixly_correct() {
        let r = parse(["a", "-d"].iter().map(OsString::from), true);
        match r {
            Ok(Command::Run(o)) => {
                assert!(!o.data);
                assert_eq!(o.files, ["a", "-d"]);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}
