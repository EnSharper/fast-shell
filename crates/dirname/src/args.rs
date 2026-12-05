//! コマンドライン引数の解析 (GNU coreutils 9.4 の dirname.c と同じ解釈)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// 各行の終わり (`-z` なら NUL)。
    pub line_end: u8,
    pub names: Vec<OsString>,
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
    Zero,
    Help,
    Version,
}

/// GNU の `"z"`。
const SHORT_OPTS: [ShortOpt<Opt>; 1] = [ShortOpt {
    ch: b'z',
    has_arg: HasArg::No,
    id: Opt::Zero,
}];

const LONG_OPTS: [LongOpt<Opt>; 3] = [
    LongOpt {
        name: "zero",
        has_arg: HasArg::No,
        id: Opt::Zero,
    },
    LongOpt {
        name: "help",
        has_arg: HasArg::No,
        id: Opt::Help,
    },
    LongOpt {
        name: "version",
        has_arg: HasArg::No,
        id: Opt::Version,
    },
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初の NAME 以降をすべて NAME として扱う。
/// エラーは `Try 'dirname --help' ...` を続けて表示するもの。
pub fn parse<I>(args: I, posixly_correct: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options {
        line_end: b'\n',
        names: Vec::new(),
    };
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(name) => opts.names.push(name),
            Arg::Opt(Opt::Zero, _) => opts.line_end = 0,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    if opts.names.is_empty() {
        return Err(UsageError("missing operand".to_owned()));
    }
    Ok(Command::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str], posixly_correct: bool) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), posixly_correct)
    }

    #[test]
    fn options_and_operands() {
        assert_eq!(
            run(&["a", "-z", "b"], false),
            Ok(Command::Run(Options {
                line_end: 0,
                names: vec!["a".into(), "b".into()],
            }))
        );
        // POSIXLY_CORRECT では最初の NAME 以降はすべて NAME
        assert_eq!(
            run(&["a", "-z"], true),
            Ok(Command::Run(Options {
                line_end: b'\n',
                names: vec!["a".into(), "-z".into()],
            }))
        );
        assert_eq!(
            run(&["--", "-z"], false),
            Ok(Command::Run(Options {
                line_end: b'\n',
                names: vec!["-z".into()],
            }))
        );
        assert_eq!(run(&["--ze", "--he", "-x"], false), Ok(Command::Help));
        assert_eq!(run(&["--v"], false), Ok(Command::Version));
    }

    #[test]
    fn errors() {
        assert_eq!(run(&[], false), Err(UsageError("missing operand".into())));
        assert_eq!(
            run(&["-z"], false),
            Err(UsageError("missing operand".into()))
        );
        assert_eq!(
            run(&["-x", "a"], false),
            Err(UsageError("invalid option -- 'x'".into()))
        );
    }
}
