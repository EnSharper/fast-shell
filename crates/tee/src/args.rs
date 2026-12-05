//! コマンドライン引数の解析 (`fsh_common::getopt` を使う GNU getopt_long 互換)。

use std::ffi::OsString;

use fsh_common::argmatch::xargmatch;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;

/// 書き込みエラーのときの動作 (GNU の `enum output_error`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputError {
    /// `--output-error` の指定が無い。パイプへの書き込みエラーで直ちに終了し、
    /// それ以外の出力先のエラーは報告して続ける (GNU は SIGPIPE で終了する)。
    #[default]
    Sigpipe,
    /// すべての出力先のエラーを報告して続ける。
    Warn,
    /// パイプ以外の出力先のエラーを報告して続ける (EPIPE は報告しない)。
    WarnNopipe,
    /// どの出力先のエラーでも報告して終了する。
    Exit,
    /// パイプ以外の出力先のエラーで報告して終了する (EPIPE は報告しない)。
    ExitNopipe,
}

impl OutputError {
    /// エラーで直ちに終了するモードか。
    pub fn exits(self) -> bool {
        matches!(self, OutputError::Exit | OutputError::ExitNopipe)
    }

    /// EPIPE を報告しないモード (`*-nopipe`) か。
    pub fn is_nopipe(self) -> bool {
        matches!(self, OutputError::WarnNopipe | OutputError::ExitNopipe)
    }
}

/// `--output-error` の引数の候補 (GNU と同じ並び。エラーメッセージの候補の表示順になる)。
const OUTPUT_ERROR_ARGS: &[(&str, OutputError)] = &[
    ("warn", OutputError::Warn),
    ("warn-nopipe", OutputError::WarnNopipe),
    ("exit", OutputError::Exit),
    ("exit-nopipe", OutputError::ExitNopipe),
];

/// 解析済みのオプション。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// ファイルを切り詰めずに追記する (`-a`)。
    pub append: bool,
    /// SIGINT を無視する (`-i`)。
    pub ignore_interrupts: bool,
    /// 書き込みエラーのときの動作 (`-p`, `--output-error`)。
    pub output_error: OutputError,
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
    Append,
    IgnoreInterrupts,
    OutputError,
    Help,
    Version,
}

/// GNU の短いオプションは `aip` (`-p` は引数を取らない)。
const SHORT_OPTS: [ShortOpt<Opt>; 3] = [
    ShortOpt {
        ch: b'a',
        has_arg: HasArg::No,
        id: Opt::Append,
    },
    ShortOpt {
        ch: b'i',
        has_arg: HasArg::No,
        id: Opt::IgnoreInterrupts,
    },
    ShortOpt {
        ch: b'p',
        has_arg: HasArg::No,
        id: Opt::OutputError,
    },
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 5] = [
    LongOpt {
        name: "append",
        has_arg: HasArg::No,
        id: Opt::Append,
    },
    LongOpt {
        name: "ignore-interrupts",
        has_arg: HasArg::No,
        id: Opt::IgnoreInterrupts,
    },
    LongOpt {
        name: "output-error",
        has_arg: HasArg::Optional,
        id: Opt::OutputError,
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
/// `posixly_correct` が真なら、最初のファイル名以降をすべてファイル名として扱う。
/// `utf8` はエラーメッセージの引用符の選択に使う。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options::default();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let (opt, value) = match arg? {
            Arg::Operand(file) => {
                opts.files.push(file);
                continue;
            }
            Arg::Opt(opt, value) => (opt, value),
        };
        match opt {
            Opt::Append => opts.append = true,
            Opt::IgnoreInterrupts => opts.ignore_interrupts = true,
            Opt::OutputError => {
                opts.output_error = match value {
                    Some(mode) => xargmatch(
                        "--output-error",
                        &osstr::to_bytes(&mode),
                        OUTPUT_ERROR_ARGS,
                        utf8,
                    )?,
                    None => OutputError::WarnNopipe,
                };
            }
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }
    Ok(Command::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn defaults() {
        let o = opts(&["a", "-", "b"]);
        assert_eq!(o.output_error, OutputError::Sigpipe);
        assert!(!o.append && !o.ignore_interrupts);
        assert_eq!(o.files, ["a", "-", "b"]);
    }

    #[test]
    fn short_options() {
        let o = opts(&["-aip", "x"]);
        assert!(o.append && o.ignore_interrupts);
        assert_eq!(o.output_error, OutputError::WarnNopipe);
        assert_eq!(o.files, ["x"]);
    }

    #[test]
    fn output_error_modes() {
        let mode = |args: &[&str]| opts(args).output_error;
        assert_eq!(mode(&["--output-error"]), OutputError::WarnNopipe);
        assert_eq!(mode(&["--output-error=warn"]), OutputError::Warn);
        assert_eq!(mode(&["--output-error=warn-"]), OutputError::WarnNopipe);
        assert_eq!(mode(&["--output-error=exit"]), OutputError::Exit);
        assert_eq!(mode(&["--outp=exit-n"]), OutputError::ExitNopipe);
        // 最後の指定が有効
        assert_eq!(
            mode(&["--output-error=exit", "-p"]),
            OutputError::WarnNopipe
        );
        // 省略可能な引数は別の要素から取らない
        let o = opts(&["--output-error", "exit"]);
        assert_eq!(o.output_error, OutputError::WarnNopipe);
        assert_eq!(o.files, ["exit"]);
    }

    #[test]
    fn errors() {
        assert_eq!(err(&["-x"]), "invalid option -- 'x'");
        // -p は引数を取らないので、続く文字は別のオプションになる
        assert_eq!(err(&["-pwarn"]), "invalid option -- 'w'");
        assert_eq!(
            err(&["--output-error=e"]),
            "ambiguous argument 'e' for '--output-error'\n\
             Valid arguments are:\n  - 'warn'\n  - 'warn-nopipe'\n  - 'exit'\n  - 'exit-nopipe'"
        );
        assert_eq!(
            err(&["--output-error=x"]),
            "invalid argument 'x' for '--output-error'\n\
             Valid arguments are:\n  - 'warn'\n  - 'warn-nopipe'\n  - 'exit'\n  - 'exit-nopipe'"
        );
        assert_eq!(
            err(&["--append=1"]),
            "option '--append' doesn't allow an argument"
        );
    }

    #[test]
    fn help_and_version() {
        assert_eq!(run(&["--h"]), Ok(Command::Help));
        assert_eq!(run(&["--v"]), Ok(Command::Version));
    }

    #[test]
    fn posixly_correct_stops_at_first_operand() {
        match parse(["a", "-a"].map(OsString::from), true, false) {
            Ok(Command::Run(o)) => {
                assert!(!o.append);
                assert_eq!(o.files, ["a", "-a"]);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}
