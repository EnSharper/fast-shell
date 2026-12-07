//! コマンドライン引数の解析 (GNU coreutils 9.4 の uname.c の `decode_switches` と同じ解釈)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;

use crate::Mode;

/// 表示する要素のビット (GNU の `PRINT_*`)。
pub const KERNEL_NAME: u32 = 1;
pub const NODENAME: u32 = 2;
pub const KERNEL_RELEASE: u32 = 4;
pub const KERNEL_VERSION: u32 = 8;
pub const MACHINE: u32 = 16;
pub const PROCESSOR: u32 = 32;
pub const HARDWARE_PLATFORM: u32 = 64;
pub const OPERATING_SYSTEM: u32 = 128;
/// `-a` (GNU の `UINT_MAX`)。`-p`・`-i` が不明なら省く目印にもなる。
pub const ALL: u32 = u32::MAX;

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// 表示する要素のビットの集合 (指定が無ければ 0)。
    Run(u32),
    Help,
    Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    /// `-a`。
    All,
    /// `-s` などの要素のビット。
    Element(u32),
    Help,
    Version,
}

const fn short(ch: u8, bit: u32) -> ShortOpt<Opt> {
    ShortOpt {
        ch,
        has_arg: HasArg::No,
        id: Opt::Element(bit),
    }
}

const fn long(name: &'static str, id: Opt) -> LongOpt<Opt> {
    LongOpt {
        name,
        has_arg: HasArg::No,
        id,
    }
}

/// GNU の `"asnrvmpio"`。
const UNAME_SHORT_OPTS: [ShortOpt<Opt>; 9] = [
    ShortOpt {
        ch: b'a',
        has_arg: HasArg::No,
        id: Opt::All,
    },
    short(b's', KERNEL_NAME),
    short(b'n', NODENAME),
    short(b'r', KERNEL_RELEASE),
    short(b'v', KERNEL_VERSION),
    short(b'm', MACHINE),
    short(b'p', PROCESSOR),
    short(b'i', HARDWARE_PLATFORM),
    short(b'o', OPERATING_SYSTEM),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const UNAME_LONG_OPTS: [LongOpt<Opt>; 13] = [
    long("all", Opt::All),
    long("kernel-name", Opt::Element(KERNEL_NAME)),
    long("sysname", Opt::Element(KERNEL_NAME)),
    long("nodename", Opt::Element(NODENAME)),
    long("kernel-release", Opt::Element(KERNEL_RELEASE)),
    long("release", Opt::Element(KERNEL_RELEASE)),
    long("kernel-version", Opt::Element(KERNEL_VERSION)),
    long("machine", Opt::Element(MACHINE)),
    long("processor", Opt::Element(PROCESSOR)),
    long("hardware-platform", Opt::Element(HARDWARE_PLATFORM)),
    long("operating-system", Opt::Element(OPERATING_SYSTEM)),
    long("help", Opt::Help),
    long("version", Opt::Version),
];

/// arch は `--help`・`--version` だけ (短いオプションは無い)。
const ARCH_LONG_OPTS: [LongOpt<Opt>; 2] = [long("help", Opt::Help), long("version", Opt::Version)];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` は `POSIXLY_CORRECT` が設定されているか (最初のオペランド以降を
/// オプションとみなさない)。`utf8` はエラーメッセージの引用符 ('…' / ‘…’) を決める。
/// エラーは `Try 'uname --help' ...` を続けて表示するもの。
pub fn parse<I>(
    mode: Mode,
    args: I,
    posixly_correct: bool,
    utf8: bool,
) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let (shorts, longs): (&[ShortOpt<Opt>], &[LongOpt<Opt>]) = match mode {
        Mode::Uname => (&UNAME_SHORT_OPTS, &UNAME_LONG_OPTS),
        Mode::Arch => (&[], &ARCH_LONG_OPTS),
    };
    let mut toprint = 0;
    let mut first_operand = None;
    for arg in Parser::new(args, shorts, longs, posixly_correct) {
        match arg? {
            // GNU は全オプションを解釈してから余分な引数を報告する (それまでの --help が優先)
            Arg::Operand(op) => {
                first_operand.get_or_insert(op);
            }
            // GNU は `toprint = UINT_MAX` と代入する (それ以前の指定は -a に含まれる)
            Arg::Opt(Opt::All, _) => toprint = ALL,
            Arg::Opt(Opt::Element(bit), _) => toprint |= bit,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    if let Some(op) = first_operand {
        return Err(UsageError(format!(
            "extra operand {}",
            locale_quote_bytes(&osstr::to_bytes(&op), utf8)
        )));
    }
    if mode == Mode::Arch {
        toprint = MACHINE;
    }
    Ok(Command::Run(toprint))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(mode: Mode, args: &[&str], posixly_correct: bool) -> Result<Command, UsageError> {
        parse(
            mode,
            args.iter().map(OsString::from),
            posixly_correct,
            false,
        )
    }

    fn bits(args: &[&str]) -> u32 {
        match run(Mode::Uname, args, false) {
            Ok(Command::Run(b)) => b,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn usage(mode: Mode, args: &[&str], posixly_correct: bool) -> String {
        match run(mode, args, posixly_correct) {
            Err(UsageError(msg)) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn elements() {
        assert_eq!(bits(&[]), 0);
        assert_eq!(bits(&["-s"]), KERNEL_NAME);
        assert_eq!(bits(&["-mn"]), MACHINE | NODENAME);
        assert_eq!(bits(&["--sys", "--rel", "--kernel-v"]), 1 | 4 | 8);
        assert_eq!(
            bits(&["-pio"]),
            PROCESSOR | HARDWARE_PLATFORM | OPERATING_SYSTEM
        );
        assert_eq!(bits(&["-s", "-a"]), ALL);
        assert_eq!(bits(&["-a", "-s"]), ALL);
        assert_eq!(bits(&["--all"]), ALL);
    }

    #[test]
    fn errors_and_help() {
        assert_eq!(usage(Mode::Uname, &["-x"], false), "invalid option -- 'x'");
        assert_eq!(usage(Mode::Uname, &["a", "b"], false), "extra operand 'a'");
        assert_eq!(usage(Mode::Uname, &["-s", "a"], false), "extra operand 'a'");
        assert!(usage(Mode::Uname, &["--k"], false).starts_with("option '--k' is ambiguous"));
        assert_eq!(run(Mode::Uname, &["a", "--he"], false), Ok(Command::Help));
        assert_eq!(
            usage(Mode::Uname, &["a", "--help"], true),
            "extra operand 'a'"
        );
        assert_eq!(run(Mode::Uname, &["--v"], false), Ok(Command::Version));
        // オプションのエラーは余分な引数より先
        assert_eq!(
            usage(Mode::Uname, &["a", "-x"], false),
            "invalid option -- 'x'"
        );
    }

    #[test]
    fn arch() {
        assert_eq!(run(Mode::Arch, &[], false), Ok(Command::Run(MACHINE)));
        assert_eq!(usage(Mode::Arch, &["-m"], false), "invalid option -- 'm'");
        assert_eq!(
            usage(Mode::Arch, &["--machine"], false),
            "unrecognized option '--machine'"
        );
        assert_eq!(usage(Mode::Arch, &["x"], false), "extra operand 'x'");
        assert_eq!(run(Mode::Arch, &["--h"], false), Ok(Command::Help));
    }
}
