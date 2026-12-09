//! コマンドライン引数の解析 (GNU coreutils 9.4 の basename.c と同じ解釈)。
//!
//! GNU の短いオプションは `"+as:z"` なので、`POSIXLY_CORRECT` に関わらず最初の NAME 以降は
//! すべて NAME として扱う (`basename a -s x` の `-s` も NAME)。

use std::ffi::OsStr;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// 取り除く接尾辞。
    pub suffix: Option<&'static OsStr>,
    /// 各行の終わり (`-z` なら NUL)。
    pub line_end: u8,
    /// 処理する NAME。
    pub names: Vec<&'static OsStr>,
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
    Multiple,
    Suffix,
    Zero,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"+as:z"`。
const SHORT_OPTS: [ShortOpt<Opt>; 3] = [
    short(b'a', HasArg::No, Opt::Multiple),
    short(b's', HasArg::Required, Opt::Suffix),
    short(b'z', HasArg::No, Opt::Zero),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 5] = [
    long("multiple", HasArg::No, Opt::Multiple),
    long("suffix", HasArg::Required, Opt::Suffix),
    long("zero", HasArg::No, Opt::Zero),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く。[`fsh_common::argv::args_os`]) を解析する。
///
/// `-a` / `-s` が無ければ旧形式 `NAME [SUFFIX]` として解釈する。
/// エラーは `Try 'basename --help' ...` を続けて表示するもの。
/// `utf8` はエラーメッセージの引用符 ('…' / ‘…’) を決める。
pub fn parse<I>(args: I, utf8: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = &'static OsStr>,
{
    let mut multiple = false;
    let mut suffix = None;
    let mut line_end = b'\n';
    let args = args.into_iter();
    // オペランドの数は高々引数の数 (伸長のたびの再確保と触るページを減らす)
    let mut names = Vec::with_capacity(args.size_hint().0);
    // "+" で始まる optstring なので常に最初のオペランドで止まる
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, true) {
        match arg? {
            Arg::Operand(name) => names.push(name),
            Arg::Opt(Opt::Suffix, value) => {
                suffix = value;
                multiple = true;
            }
            Arg::Opt(Opt::Multiple, _) => multiple = true,
            Arg::Opt(Opt::Zero, _) => line_end = 0,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    if names.is_empty() {
        return Err(UsageError("missing operand".to_owned()));
    }
    if !multiple {
        if let Some(extra) = names.get(2) {
            return Err(UsageError(format!(
                "extra operand {}",
                locale_quote_bytes(&osstr::to_bytes(extra), utf8)
            )));
        }
        // 旧形式: 2 つ目は接尾辞
        if names.len() == 2 {
            suffix = names.pop();
        }
    }
    Ok(Command::Run(Options {
        suffix,
        line_end,
        names,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&'static str]) -> Result<Command, UsageError> {
        parse(args.iter().copied().map(OsStr::new), false)
    }

    fn opts(args: &[&'static str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn usage(args: &[&'static str]) -> String {
        match run(args) {
            Err(UsageError(msg)) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn obsolete_form() {
        let o = opts(&["a/b.c"]);
        assert_eq!((o.suffix, o.names), (None, vec![OsStr::new("a/b.c")]));
        let o = opts(&["a/b.c", ".c"]);
        assert_eq!(
            (o.suffix, o.names),
            (Some(OsStr::new(".c")), vec![OsStr::new("a/b.c")])
        );
        assert_eq!(usage(&["a", "b", "c"]), "extra operand 'c'");
        // 最初の NAME より後ろはオプションとみなさない
        let o = opts(&["a", "-z"]);
        assert_eq!((o.suffix, o.line_end), (Some(OsStr::new("-z")), b'\n'));
    }

    #[test]
    fn multiple_and_suffix() {
        let o = opts(&["-a", "x", "y", "z"]);
        assert_eq!((o.suffix, o.names.len()), (None, 3));
        let o = opts(&["-s", ".h", "-s.c", "x"]);
        assert_eq!(
            (o.suffix, o.names),
            (Some(OsStr::new(".c")), vec![OsStr::new("x")])
        );
        let o = opts(&["--suf=", "-z", "x", "y"]);
        assert_eq!((o.suffix, o.line_end), (Some(OsStr::new("")), 0));
        let o = opts(&["--mul", "--", "-a"]);
        assert_eq!(o.names, ["-a"]);
    }

    #[test]
    fn errors_and_help() {
        assert_eq!(usage(&[]), "missing operand");
        assert_eq!(usage(&["-z"]), "missing operand");
        assert_eq!(usage(&["-s"]), "option requires an argument -- 's'");
        assert_eq!(usage(&["-x", "a"]), "invalid option -- 'x'");
        assert_eq!(run(&["-a", "--he", "a"]), Ok(Command::Help));
        assert_eq!(run(&["--v"]), Ok(Command::Version));
        // 最初の NAME より後ろの --help は NAME
        assert_eq!(opts(&["-a", "x", "--help"]).names, ["x", "--help"]);
        match parse(["a", "b", "c"].map(OsStr::new), true) {
            Err(UsageError(msg)) => assert_eq!(msg, "extra operand ‘c’"),
            other => panic!("unexpected: {other:?}"),
        }
    }
}
