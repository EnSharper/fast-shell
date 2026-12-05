//! コマンドライン引数の解析 (GNU coreutils 9.4 の sleep.c と同じ解釈)。
//!
//! GNU は `parse_gnu_standard_options_only` で `--help` と `--version` だけを解釈し、
//! 短いオプションは持たない (`sleep -1` は `invalid option -- '1'`)。
//! 時間は `cl_strtod` で数値として読める部分の後ろに、接尾辞を 1 文字だけ付けられる。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;
use fsh_common::xstrtod;

/// 引数解析の結果。
#[derive(Debug, PartialEq)]
pub enum Command {
    /// 合計の秒数だけ待つ。
    Sleep(f64),
    Help,
    Version,
}

/// 引数のエラー。メッセージ (複数行のこともある) の後に `Try 'sleep --help' ...` を表示する。
#[derive(Debug, PartialEq, Eq)]
pub struct ArgError(pub Vec<String>);

impl From<UsageError> for ArgError {
    fn from(e: UsageError) -> Self {
        ArgError(vec![e.0])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Help,
    Version,
}

const LONG_OPTS: [LongOpt<Opt>; 2] = [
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
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱う。
/// `utf8` はエラーメッセージの引用符 ('…' / ‘…’) を決める。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut args = args.into_iter().peekable();
    // GNU は引数が 1 つも無いときだけ missing operand にする (`sleep --` は 0 秒待つ)
    if args.peek().is_none() {
        return Err(ArgError(vec!["missing operand".to_owned()]));
    }
    let shorts: &[ShortOpt<Opt>] = &[];
    let mut operands = Vec::new();
    for arg in Parser::new(args, shorts, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(s) => operands.push(s),
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }

    let mut seconds = 0.0;
    let mut errors = Vec::new();
    for arg in &operands {
        let arg = osstr::to_bytes(arg);
        match parse_interval(&arg) {
            Some(s) => seconds += s,
            None => errors.push(format!(
                "invalid time interval {}",
                locale_quote_bytes(&arg, utf8)
            )),
        }
    }
    if errors.is_empty() {
        Ok(Command::Sleep(seconds))
    } else {
        Err(ArgError(errors))
    }
}

/// 1 つの時間 (`1.5`、`2m`、`0x1p-2h`、`inf` 等) を秒数にする。不正なら `None`。
///
/// GNU の条件 `xstrtod (arg, &p, &s, cl_strtod) || errno == ERANGE` は、数値として読めた
/// (あふれ・アンダーフローを含む) ことと同じ。負の数と NaN は不正。
fn parse_interval(arg: &[u8]) -> Option<f64> {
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

    fn run(args: &[&str], posixly_correct: bool) -> Result<Command, ArgError> {
        parse(args.iter().map(OsString::from), posixly_correct, false)
    }

    fn errors(args: &[&str]) -> Vec<String> {
        match run(args, false) {
            Err(ArgError(e)) => e,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn intervals() {
        assert_eq!(parse_interval(b"1"), Some(1.0));
        assert_eq!(parse_interval(b" 1.5s"), Some(1.5));
        assert_eq!(parse_interval(b"2m"), Some(120.0));
        assert_eq!(parse_interval(b".5h"), Some(1800.0));
        assert_eq!(parse_interval(b"1d"), Some(86400.0));
        assert_eq!(parse_interval(b"0x1p-2"), Some(0.25));
        assert_eq!(parse_interval(b"0x10m"), Some(960.0));
        assert_eq!(parse_interval(b"1e2"), Some(100.0));
        assert_eq!(parse_interval(b"-0"), Some(0.0));
        assert_eq!(parse_interval(b"inf"), Some(f64::INFINITY));
        assert_eq!(parse_interval(b"INFINITYd"), Some(f64::INFINITY));
        // あふれ・アンダーフローは受け付ける
        assert_eq!(parse_interval(b"1e999"), Some(f64::INFINITY));
        assert_eq!(parse_interval(b"1e-999"), Some(0.0));
        for bad in [
            "", " ", "s", "1ss", "1x", "1 ", "-1", "-inf", "nan", "1e", "1.5.", "m", "infinit",
        ] {
            assert_eq!(parse_interval(bad.as_bytes()), None, "{bad:?}");
        }
    }

    #[test]
    fn sums_operands() {
        assert_eq!(run(&["1", "2m", ".5"], false), Ok(Command::Sleep(121.5)));
        // 引数があってオペランドが無ければ 0 秒
        assert_eq!(run(&["--"], false), Ok(Command::Sleep(0.0)));
        assert_eq!(run(&["--", "1"], false), Ok(Command::Sleep(1.0)));
    }

    #[test]
    fn options() {
        assert_eq!(run(&["1", "--he"], false), Ok(Command::Help));
        assert_eq!(run(&["x", "--v"], false), Ok(Command::Version));
        assert_eq!(errors(&["1", "-1"]), ["invalid option -- '1'".to_owned()]);
        assert_eq!(
            errors(&["--help=x"]),
            ["option '--help' doesn't allow an argument".to_owned()]
        );
        // POSIXLY_CORRECT では最初のオペランド以降はオペランド
        match run(&["1", "--help"], true) {
            Err(ArgError(e)) => assert_eq!(e, ["invalid time interval '--help'"]),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn interval_errors() {
        assert_eq!(errors(&[]), ["missing operand"]);
        assert_eq!(
            errors(&["x", "1", "--", "-1", "2y"]),
            [
                "invalid time interval 'x'",
                "invalid time interval '-1'",
                "invalid time interval '2y'"
            ]
        );
        match parse([OsString::from("a")], false, true) {
            Err(ArgError(e)) => assert_eq!(e, ["invalid time interval ‘a’"]),
            other => panic!("unexpected: {other:?}"),
        }
    }
}
