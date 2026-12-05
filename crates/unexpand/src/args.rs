//! コマンドライン引数の解析 (GNU coreutils 9.4 の unexpand.c と同じ解釈)。
//!
//! - `-t` (`--tabs`) は `-a` (`--all`) も有効にする。`--first-only` は `-a` と `-t` による
//!   有効化を打ち消す (指定の順序によらない)。
//! - 旧形式のタブ位置 (`unexpand -4`、`unexpand -2,6`) は、GNU と同じく数字と `,` を
//!   それぞれ引数を取らない短いオプションとして解析する。数字は (`-1 -2` のように別の要素に
//!   分かれていても) `,` まで 1 つの数としてつなげる。旧形式の指定は `-a` を有効にしない。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;

use fsh_common::tabstops::{Builder, TabStops};

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub tabs: TabStops,
    /// 行の先頭だけでなく、行全体の空白を変換する。
    pub all: bool,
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
    /// 使い方の誤り (`Try 'unexpand --help' ...` を続けて表示する)。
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
    All,
    FirstOnly,
    Tabs,
    Help,
    Version,
    /// 旧形式のタブ位置の区切り。
    Comma,
    /// 旧形式のタブ位置の数字。
    Digit(u8),
}

const fn short(ch: u8, id: Opt) -> ShortOpt<Opt> {
    let has_arg = if ch == b't' {
        HasArg::Required
    } else {
        HasArg::No
    };
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `",0123456789at:"`。
const SHORT_OPTS: [ShortOpt<Opt>; 13] = [
    short(b',', Opt::Comma),
    short(b'0', Opt::Digit(0)),
    short(b'1', Opt::Digit(1)),
    short(b'2', Opt::Digit(2)),
    short(b'3', Opt::Digit(3)),
    short(b'4', Opt::Digit(4)),
    short(b'5', Opt::Digit(5)),
    short(b'6', Opt::Digit(6)),
    short(b'7', Opt::Digit(7)),
    short(b'8', Opt::Digit(8)),
    short(b'9', Opt::Digit(9)),
    short(b'a', Opt::All),
    short(b't', Opt::Tabs),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 5] = [
    long("tabs", HasArg::Required, Opt::Tabs),
    long("all", HasArg::No, Opt::All),
    long("first-only", HasArg::No, Opt::FirstOnly),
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
    let fatal = |e: String| ArgError::Fatal(vec![e]);
    let mut tabs = Builder::new();
    let mut all = false;
    let mut first_only = false;
    // 旧形式で読み途中の数
    let mut tabval: Option<u64> = None;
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
            Opt::All => all = true,
            Opt::FirstOnly => first_only = true,
            Opt::Tabs => {
                all = true;
                let value = value.unwrap_or_default();
                tabs.parse_tab_stops(&osstr::to_bytes(&value), utf8)
                    .map_err(ArgError::Fatal)?;
            }
            Opt::Comma => {
                if let Some(v) = tabval.take() {
                    tabs.add_tab_stop(v).map_err(fatal)?;
                }
            }
            Opt::Digit(d) => {
                tabval = Some(
                    tabval
                        .unwrap_or(0)
                        .checked_mul(10)
                        .and_then(|v| v.checked_add(u64::from(d)))
                        .ok_or_else(|| fatal("tab stop value is too large".to_owned()))?,
                );
            }
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }
    if first_only {
        all = false;
    }
    if let Some(v) = tabval {
        tabs.add_tab_stop(v).map_err(fatal)?;
    }
    let tabs = tabs.finalize().map_err(fatal)?;
    if files.is_empty() {
        files.push(OsString::from("-"));
    }
    Ok(Command::Run(Options { tabs, all, files }))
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

    #[test]
    fn defaults_and_flags() {
        let o = opts(&[]);
        assert_eq!(o.tabs.uniform(), Some(8));
        assert!(!o.all);
        assert_eq!(o.files, ["-"]);
        assert!(opts(&["-a"]).all);
        assert!(opts(&["--al"]).all);
        // -t は -a も有効にする
        let o = opts(&["f", "--tabs=4"]);
        assert!(o.all);
        assert_eq!(o.tabs.uniform(), Some(4));
        assert_eq!(o.files, ["f"]);
        // --first-only は順序によらず -a を打ち消す
        assert!(!opts(&["--first-only", "-a"]).all);
        assert!(!opts(&["-t", "4", "--fi"]).all);
    }

    #[test]
    fn obsolete_tab_stops() {
        let o = opts(&["-4"]);
        assert_eq!(o.tabs.uniform(), Some(4));
        assert!(!o.all);
        // 別の要素の数字もつなげる
        assert_eq!(opts(&["-1", "-2"]).tabs.uniform(), Some(12));
        assert_eq!(opts(&["-3,5"]).tabs.uniform(), None);
        assert_eq!(opts(&["-3", "-,", "-5"]).tabs.uniform(), None);
        assert_eq!(opts(&["-,"]).tabs.uniform(), Some(8));
        assert_eq!(opts(&["-a3"]).tabs.uniform(), Some(3));
        assert_eq!(
            fatal(&["-99999999999999999999"]),
            ["tab stop value is too large"]
        );
        assert_eq!(fatal(&["-0"]), ["tab size cannot be 0"]);
        assert_eq!(fatal(&["-5,3"]), ["tab sizes must be ascending"]);
    }

    #[test]
    fn errors_and_help() {
        assert_eq!(
            fatal(&["-t", "1+2"]),
            ["'+' specifier not at start of number: '+2'"]
        );
        assert_eq!(run(&["-t", "0", "--help"]), Ok(Command::Help));
        assert_eq!(
            run(&["-t"]),
            Err(ArgError::Usage(UsageError(
                "option requires an argument -- 't'".into()
            )))
        );
        assert_eq!(
            run(&["-i"]),
            Err(ArgError::Usage(UsageError("invalid option -- 'i'".into())))
        );
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
    }
}
