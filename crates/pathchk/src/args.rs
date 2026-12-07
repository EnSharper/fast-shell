//! コマンドライン引数の解析 (GNU coreutils 9.4 の pathchk.c と同じ解釈)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// 解析済みのオプション。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// `-p`: POSIX の最小の上限と移植可能な文字集合で検査する。
    pub basic: bool,
    /// `-P`: 空の名前と先頭の `-` を検査する。
    pub extra: bool,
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
    Basic,
    Extra,
    Portability,
    Help,
    Version,
}

/// GNU の `"+pP"`。
const SHORT_OPTS: [ShortOpt<Opt>; 2] = [
    ShortOpt {
        ch: b'p',
        has_arg: HasArg::No,
        id: Opt::Basic,
    },
    ShortOpt {
        ch: b'P',
        has_arg: HasArg::No,
        id: Opt::Extra,
    },
];

const LONG_OPTS: [LongOpt<Opt>; 3] = [
    LongOpt {
        name: "portability",
        has_arg: HasArg::No,
        id: Opt::Portability,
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

/// 引数 (プログラム名を除く) のうち、先頭のオプションの部分の個数 (`--` を含む)。
///
/// GNU は短いオプションの文字列が `+` で始まるため、`POSIXLY_CORRECT` に関係なく
/// 最初の NAME 以降をすべて NAME として扱う。どのオプションも引数を取らないので、
/// `-` で始まる (`-` 自身を除く) 引数が続く間がオプションになる。
/// 残りの NAME は [`parse`] に渡さずに複製せずに扱える。
pub fn option_count<B: AsRef<[u8]>>(args: impl IntoIterator<Item = B>) -> usize {
    let mut n = 0;
    for arg in args {
        let arg = arg.as_ref();
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        n += 1;
        if arg == b"--" {
            break;
        }
    }
    n
}

/// オプションの部分 (`args`) を解析する。`more_names` は `args` の後に NAME が続くかどうか。
///
/// エラーは `Try 'pathchk --help' ...` を続けて表示するもの。
pub fn parse<I>(args: I, more_names: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options::default();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, true) {
        match arg? {
            Arg::Operand(name) => opts.names.push(name),
            Arg::Opt(Opt::Basic, _) => opts.basic = true,
            Arg::Opt(Opt::Extra, _) => opts.extra = true,
            Arg::Opt(Opt::Portability, _) => {
                opts.basic = true;
                opts.extra = true;
            }
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    if opts.names.is_empty() && !more_names {
        return Err(UsageError("missing operand".to_owned()));
    }
    Ok(Command::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// main と同じく、オプションの部分だけを解析して残りを NAME に加える。
    fn run(args: &[&str]) -> Result<Command, UsageError> {
        let n = option_count(args.iter().map(|a| a.as_bytes()));
        let mut cmd = parse(args[..n].iter().map(OsString::from), n < args.len());
        if let Ok(Command::Run(opts)) = &mut cmd {
            opts.names.extend(args[n..].iter().map(OsString::from));
        }
        cmd
    }

    fn opts(basic: bool, extra: bool, names: &[&str]) -> Command {
        Command::Run(Options {
            basic,
            extra,
            names: names.iter().map(OsString::from).collect(),
        })
    }

    #[test]
    fn options_and_operands() {
        assert_eq!(run(&["-p", "a"]), Ok(opts(true, false, &["a"])));
        assert_eq!(run(&["-P", "a"]), Ok(opts(false, true, &["a"])));
        assert_eq!(run(&["-pP", "a", "b"]), Ok(opts(true, true, &["a", "b"])));
        assert_eq!(run(&["--port", "a"]), Ok(opts(true, true, &["a"])));
        // 最初の NAME 以降はすべて NAME (`+pP`)
        assert_eq!(run(&["a", "-p"]), Ok(opts(false, false, &["a", "-p"])));
        assert_eq!(run(&["--", "-p"]), Ok(opts(false, false, &["-p"])));
        assert_eq!(run(&["--he", "-x"]), Ok(Command::Help));
        assert_eq!(run(&["--v"]), Ok(Command::Version));
        assert_eq!(run(&["-", "-p"]), Ok(opts(false, false, &["-", "-p"])));
    }

    #[test]
    fn option_counts() {
        let count = |args: &[&str]| option_count(args.iter().map(|a| a.as_bytes()));
        assert_eq!(count(&[]), 0);
        assert_eq!(count(&["-p", "--port", "a", "-P"]), 2);
        assert_eq!(count(&["-p", "--", "-P"]), 2);
        assert_eq!(count(&["-", "-p"]), 0);
        assert_eq!(count(&["", "-p"]), 0);
    }

    #[test]
    fn errors() {
        assert_eq!(run(&[]), Err(UsageError("missing operand".into())));
        assert_eq!(run(&["-p"]), Err(UsageError("missing operand".into())));
        assert_eq!(
            run(&["-x", "a"]),
            Err(UsageError("invalid option -- 'x'".into()))
        );
    }
}
