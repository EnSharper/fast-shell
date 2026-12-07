//! コマンドライン引数の解析 (GNU coreutils 9.4 の timeout.c と同じ解釈)。
//!
//! GNU は `getopt_long (argc, argv, "+k:s:v", ...)` で解析する。先頭の `+` により、
//! `POSIXLY_CORRECT` の有無にかかわらず最初のオペランド (DURATION) でオプションの解釈をやめる
//! (`timeout 1 ls -l` の `-l` は COMMAND の引数)。オプションのエラーは現れた順に、
//! その場で報告して終了する (`-k x --help` は `invalid time interval`)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;
use fsh_common::signal::operand2sig;
use fsh_common::xstrtod;

/// SIGTERM (`kill` コマンドと同じ既定のシグナル)。Linux・macOS・Windows で同じ番号。
pub const SIGTERM: i32 = 15;

/// 解析したオプションとコマンド。
#[derive(Debug, PartialEq)]
pub struct Options {
    /// 時間切れまでの秒数 (0 なら時間切れにしない)。
    pub duration: f64,
    /// `-k`: 時間切れのシグナルを送ってから SIGKILL を送るまでの秒数 (0 なら送らない)。
    pub kill_after: f64,
    /// `-s`: 時間切れで送るシグナル。
    pub signal: i32,
    pub foreground: bool,
    pub preserve_status: bool,
    pub verbose: bool,
    /// 実行するコマンドとその引数 (1 つ以上)。
    pub command: Vec<OsString>,
}

/// 引数解析の結果。
#[derive(Debug, PartialEq)]
pub enum Command {
    Run(Options),
    Help,
    Version,
}

/// 引数のエラー。メッセージ (無いこともある) の後に `Try 'timeout --help' ...` を表示する。
///
/// GNU はオペランドが足りないとき、メッセージを出さずに `Try ...` だけを表示する。
#[derive(Debug, PartialEq, Eq)]
pub struct ArgError(pub Option<String>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    KillAfter,
    Signal,
    Verbose,
    Foreground,
    PreserveStatus,
    Help,
    Version,
}

const SHORT_OPTS: [ShortOpt<Opt>; 3] = [
    ShortOpt {
        ch: b'k',
        has_arg: HasArg::Required,
        id: Opt::KillAfter,
    },
    ShortOpt {
        ch: b's',
        has_arg: HasArg::Required,
        id: Opt::Signal,
    },
    ShortOpt {
        ch: b'v',
        has_arg: HasArg::No,
        id: Opt::Verbose,
    },
];

/// GNU の `long_options` と同じ並び (省略形が曖昧なときの候補の表示順)。
const LONG_OPTS: [LongOpt<Opt>; 7] = [
    LongOpt {
        name: "kill-after",
        has_arg: HasArg::Required,
        id: Opt::KillAfter,
    },
    LongOpt {
        name: "signal",
        has_arg: HasArg::Required,
        id: Opt::Signal,
    },
    LongOpt {
        name: "verbose",
        has_arg: HasArg::No,
        id: Opt::Verbose,
    },
    LongOpt {
        name: "foreground",
        has_arg: HasArg::No,
        id: Opt::Foreground,
    },
    LongOpt {
        name: "preserve-status",
        has_arg: HasArg::No,
        id: Opt::PreserveStatus,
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

/// 引数 (プログラム名を除く) を解析する。`utf8` はエラーメッセージの引用符 ('…' / ‘…’) を決める。
pub fn parse<I>(args: I, utf8: bool) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options {
        duration: 0.0,
        kill_after: 0.0,
        signal: SIGTERM,
        foreground: false,
        preserve_status: false,
        verbose: false,
        command: Vec::new(),
    };
    let mut operands = Vec::new();
    // 最初のオペランド以降はすべてオペランド (getopt の `+`)
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, true) {
        match arg.map_err(|e| ArgError(Some(e.0)))? {
            Arg::Operand(s) => operands.push(s),
            Arg::Opt(Opt::KillAfter, v) => {
                opts.kill_after = parse_duration(&osstr::to_bytes(&v.unwrap_or_default()), utf8)?;
            }
            Arg::Opt(Opt::Signal, v) => {
                let v = osstr::to_bytes(&v.unwrap_or_default()).into_owned();
                opts.signal = operand2sig(&v).ok_or_else(|| {
                    ArgError(Some(format!(
                        "{}: invalid signal",
                        locale_quote_bytes(&v, utf8)
                    )))
                })?;
            }
            Arg::Opt(Opt::Verbose, _) => opts.verbose = true,
            Arg::Opt(Opt::Foreground, _) => opts.foreground = true,
            Arg::Opt(Opt::PreserveStatus, _) => opts.preserve_status = true,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    if operands.len() < 2 {
        return Err(ArgError(None));
    }
    let mut operands = operands.into_iter();
    let duration = operands.next().unwrap_or_default();
    opts.duration = parse_duration(&osstr::to_bytes(&duration), utf8)?;
    opts.command = operands.collect();
    Ok(Command::Run(opts))
}

/// GNU の `parse_duration`。不正なら `invalid time interval 'X'`。
fn parse_duration(arg: &[u8], utf8: bool) -> Result<f64, ArgError> {
    duration_seconds(arg).ok_or_else(|| {
        ArgError(Some(format!(
            "invalid time interval {}",
            locale_quote_bytes(arg, utf8)
        )))
    })
}

/// 時間 (`1.5`、`2m`、`0x1p-2h`、`inf` 等) を秒数にする。不正なら `None`。
///
/// GNU の条件 `xstrtod (str, &ep, &d, cl_strtod) || errno == ERANGE` は、数値として読めた
/// (あふれ・アンダーフローを含む) ことと同じ。負の数と NaN は不正。数値の後ろは接尾辞
/// (`s`・`m`・`h`・`d`) 1 文字だけ許す。
fn duration_seconds(arg: &[u8]) -> Option<f64> {
    let r = xstrtod::strtod(arg);
    if r.len == 0 || r.value.is_nan() || r.value < 0.0 {
        return None;
    }
    let multiplier = match &arg[r.len..] {
        [] | [b's'] => 1.0,
        [b'm'] => 60.0,
        [b'h'] => 60.0 * 60.0,
        [b'd'] => 60.0 * 60.0 * 24.0,
        _ => return None,
    };
    Some(r.value * multiplier)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, ArgError> {
        parse(args.iter().map(OsString::from), false)
    }

    fn error(args: &[&str]) -> Option<String> {
        match run(args) {
            Err(ArgError(e)) => e,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn options(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn durations() {
        assert_eq!(duration_seconds(b"1"), Some(1.0));
        assert_eq!(duration_seconds(b" 1.5s"), Some(1.5));
        assert_eq!(duration_seconds(b"2m"), Some(120.0));
        assert_eq!(duration_seconds(b".5h"), Some(1800.0));
        assert_eq!(duration_seconds(b"1d"), Some(86400.0));
        assert_eq!(duration_seconds(b"0x1p-2"), Some(0.25));
        assert_eq!(duration_seconds(b"-0"), Some(0.0));
        assert_eq!(duration_seconds(b"inf"), Some(f64::INFINITY));
        assert_eq!(duration_seconds(b"1e999"), Some(f64::INFINITY));
        assert_eq!(duration_seconds(b"1e-999"), Some(0.0));
        for bad in ["", " ", "s", "1ss", "1x", "1 ", "-1", "-inf", "nan", "1e"] {
            assert_eq!(duration_seconds(bad.as_bytes()), None, "{bad:?}");
        }
    }

    #[test]
    fn options_and_command() {
        let o = options(&[
            "-v",
            "-k1m",
            "--signal=int",
            "--fore",
            "--pres",
            "2",
            "ls",
            "-l",
        ]);
        assert_eq!(
            o,
            Options {
                duration: 2.0,
                kill_after: 60.0,
                signal: 2,
                foreground: true,
                preserve_status: true,
                verbose: true,
                command: vec!["ls".into(), "-l".into()],
            }
        );
        // 最初のオペランドの後ろはすべてコマンドの引数
        let o = options(&["1", "--", "--help"]);
        assert_eq!(o.command, ["--", "--help"]);
        assert_eq!(o.signal, SIGTERM);
        assert_eq!(options(&["-s", "0", "1", "x"]).signal, 0);
        // INT・TERM は Windows (MSVC の表) にもある
        assert_eq!(options(&["-s", "SigTerm", "1", "x"]).signal, 15);
        #[cfg(unix)]
        {
            assert_eq!(options(&["-s", "kill", "1", "x"]).signal, 9);
            assert_eq!(options(&["-s", "SIGHUP", "1", "x"]).signal, 1);
        }
        #[cfg(windows)]
        assert_eq!(
            error(&["-s", "KILL", "1", "x"]).unwrap(),
            "'KILL': invalid signal"
        );
        assert_eq!(options(&["-s", "130", "1", "x"]).signal, 2);
    }

    #[test]
    fn errors() {
        assert_eq!(error(&[]), None);
        assert_eq!(error(&["1"]), None);
        assert_eq!(error(&["-v", "--", "1"]), None);
        assert_eq!(error(&["x", "y"]).unwrap(), "invalid time interval 'x'");
        assert_eq!(
            error(&["-k", "-1", "1", "y"]).unwrap(),
            "invalid time interval '-1'"
        );
        // その場で報告するので、後ろの --help より先
        assert_eq!(
            error(&["-k", "x", "--help"]).unwrap(),
            "invalid time interval 'x'"
        );
        assert_eq!(
            error(&["-s", "FOO", "--help"]).unwrap(),
            "'FOO': invalid signal"
        );
        assert_eq!(error(&["-x"]).unwrap(), "invalid option -- 'x'");
        assert_eq!(
            error(&["-s"]).unwrap(),
            "option requires an argument -- 's'"
        );
        assert_eq!(run(&["--help", "-x"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
        assert_eq!(
            error(&["--ver"]).unwrap(),
            "option '--ver' is ambiguous; possibilities: '--verbose' '--version'"
        );
    }
}
