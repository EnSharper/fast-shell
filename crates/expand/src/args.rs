//! コマンドライン引数の解析 (GNU coreutils 9.4 の expand.c と同じ解釈)。
//!
//! 旧形式のタブ位置 (`expand -4`、`expand -2,6`) は、GNU と同じく数字を省略可能な引数を取る
//! 短いオプション (`"0::1::...9::"`) として解析し、数字とその引数をつなげてタブ位置の
//! リストにする。`-i4` は `-i` と `-4`、`-4i` はリスト `4i` (不正な文字) になる。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;

use fsh_common::tabstops::{Builder, TabStops};

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub tabs: TabStops,
    /// 行の最初の空白以外のバイトより後ろのタブは変換しない (`-i`)。
    pub initial: bool,
    /// 入力ファイル (指定が無ければ `-`)。
    pub files: Vec<OsString>,
}

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run(Options),
    Help,
    Version,
}

/// 引数のエラー。
#[derive(Debug, PartialEq, Eq)]
pub enum ArgError {
    /// 使い方の誤り (`Try 'expand --help' ...` を続けて表示する)。
    Usage(UsageError),
    /// タブ位置の誤り (メッセージだけを順に表示する)。
    Fatal(Vec<String>),
}

impl From<UsageError> for ArgError {
    fn from(e: UsageError) -> Self {
        ArgError::Usage(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Initial,
    Tabs,
    Help,
    Version,
    /// 旧形式のタブ位置の先頭の数字 (`-12` の `1`)。
    Digit(u8),
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"it:0::1::2::3::4::5::6::7::8::9::"`。
const SHORT_OPTS: [ShortOpt<Opt>; 12] = [
    short(b'i', HasArg::No, Opt::Initial),
    short(b't', HasArg::Required, Opt::Tabs),
    short(b'0', HasArg::Optional, Opt::Digit(b'0')),
    short(b'1', HasArg::Optional, Opt::Digit(b'1')),
    short(b'2', HasArg::Optional, Opt::Digit(b'2')),
    short(b'3', HasArg::Optional, Opt::Digit(b'3')),
    short(b'4', HasArg::Optional, Opt::Digit(b'4')),
    short(b'5', HasArg::Optional, Opt::Digit(b'5')),
    short(b'6', HasArg::Optional, Opt::Digit(b'6')),
    short(b'7', HasArg::Optional, Opt::Digit(b'7')),
    short(b'8', HasArg::Optional, Opt::Digit(b'8')),
    short(b'9', HasArg::Optional, Opt::Digit(b'9')),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 4] = [
    long("tabs", HasArg::Required, Opt::Tabs),
    long("initial", HasArg::No, Opt::Initial),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のファイル名以降をすべてファイル名として扱う。
/// `utf8` はエラーメッセージの引用符 ('…' / ‘…’) を決める。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut tabs = Builder::new();
    let mut initial = false;
    let mut files = Vec::new();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let (opt, value) = match arg? {
            Arg::Operand(file) => {
                files.push(file);
                continue;
            }
            Arg::Opt(opt, value) => (opt, value),
        };
        match opt {
            Opt::Initial => initial = true,
            Opt::Tabs => {
                let value = value.unwrap_or_default();
                tabs.parse_tab_stops(&osstr::to_bytes(&value), utf8)
                    .map_err(ArgError::Fatal)?;
            }
            Opt::Digit(d) => {
                let mut s = vec![d];
                if let Some(rest) = value {
                    s.extend_from_slice(&osstr::to_bytes(&rest));
                }
                tabs.parse_tab_stops(&s, utf8).map_err(ArgError::Fatal)?;
            }
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }
    let tabs = tabs.finalize().map_err(|e| ArgError::Fatal(vec![e]))?;
    if files.is_empty() {
        files.push(OsString::from("-"));
    }
    Ok(Command::Run(Options {
        tabs,
        initial,
        files,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, ArgError> {
        parse(args.iter().map(OsString::from), false, false)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn fatal(args: &[&str]) -> Vec<String> {
        match run(args) {
            Err(ArgError::Fatal(msgs)) => msgs,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn uniform(args: &[&str]) -> Option<u64> {
        opts(args).tabs.uniform()
    }

    #[test]
    fn defaults_and_flags() {
        let o = opts(&[]);
        assert_eq!(o.tabs.uniform(), Some(8));
        assert!(!o.initial);
        assert_eq!(o.files, ["-"]);
        let o = opts(&["--init", "f", "--tabs=4", "-"]);
        assert!(o.initial);
        assert_eq!(o.tabs.uniform(), Some(4));
        assert_eq!(o.files, ["f", "-"]);
    }

    #[test]
    fn obsolete_tab_stops() {
        assert_eq!(uniform(&["-4"]), Some(4));
        assert_eq!(uniform(&["-12"]), Some(12));
        assert_eq!(uniform(&["-i3"]), Some(3));
        assert!(opts(&["-i3"]).initial);
        // 各指定はリストに追加される
        assert_eq!(uniform(&["-2,6"]), None);
        assert_eq!(uniform(&["-2", "-t", "6"]), None);
        assert_eq!(
            fatal(&["-4i"]),
            ["tab size contains invalid character(s): 'i'"]
        );
        // 引数は同じ要素の中にあるときだけ取る
        assert_eq!(opts(&["-1", "2"]).files, ["2"]);
    }

    #[test]
    fn errors_and_help() {
        assert_eq!(fatal(&["-t", "3,2"]), ["tab sizes must be ascending"]);
        // タブ位置の検査は全オプションの後
        assert_eq!(run(&["-t", "0", "--help"]), Ok(Command::Help));
        // リストの誤りはその場でエラーになる
        assert_eq!(
            fatal(&["-t", "x", "--help"]),
            ["tab size contains invalid character(s): 'x'"]
        );
        assert_eq!(
            run(&["-t"]),
            Err(ArgError::Usage(UsageError(
                "option requires an argument -- 't'".into()
            )))
        );
        assert_eq!(
            run(&["-x"]),
            Err(ArgError::Usage(UsageError("invalid option -- 'x'".into())))
        );
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
    }
}
