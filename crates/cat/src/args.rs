//! コマンドライン引数の解析 (`fsh_common::getopt` を使う GNU getopt_long 互換)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// 解析済みのオプション。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// 行番号を付ける (`-n`, `-b`)。
    pub number: bool,
    /// 空でない行だけに行番号を付ける (`-b`)。`number` も真になる。
    pub number_nonblank: bool,
    /// 連続する空行を 1 行にまとめる (`-s`)。
    pub squeeze_blank: bool,
    /// 行末に `$` を表示する (`-E`)。
    pub show_ends: bool,
    /// 制御文字等を `^` と `M-` の形で表示する (`-v`)。
    pub show_nonprinting: bool,
    /// タブを `^I` と表示する (`-T`)。
    pub show_tabs: bool,
    pub files: Vec<OsString>,
}

impl Options {
    /// 入力を加工せずそのままコピーするか。
    pub fn is_plain(&self) -> bool {
        !(self.number
            || self.squeeze_blank
            || self.show_ends
            || self.show_nonprinting
            || self.show_tabs)
    }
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
    NumberNonblank,
    ShowEndsNonprinting,
    Number,
    SqueezeBlank,
    ShowTabsNonprinting,
    Unbuffered,
    ShowNonprinting,
    ShowAll,
    ShowEnds,
    ShowTabs,
    Help,
    Version,
}

const fn short(ch: u8, id: Opt) -> ShortOpt<Opt> {
    ShortOpt {
        ch,
        has_arg: HasArg::No,
        id,
    }
}

const fn long(name: &'static str, id: Opt) -> LongOpt<Opt> {
    LongOpt {
        name,
        has_arg: HasArg::No,
        id,
    }
}

const SHORT_OPTS: [ShortOpt<Opt>; 10] = [
    short(b'b', Opt::NumberNonblank),
    short(b'e', Opt::ShowEndsNonprinting),
    short(b'n', Opt::Number),
    short(b's', Opt::SqueezeBlank),
    short(b't', Opt::ShowTabsNonprinting),
    short(b'u', Opt::Unbuffered),
    short(b'v', Opt::ShowNonprinting),
    short(b'A', Opt::ShowAll),
    short(b'E', Opt::ShowEnds),
    short(b'T', Opt::ShowTabs),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 9] = [
    long("number-nonblank", Opt::NumberNonblank),
    long("number", Opt::Number),
    long("squeeze-blank", Opt::SqueezeBlank),
    long("show-nonprinting", Opt::ShowNonprinting),
    long("show-ends", Opt::ShowEnds),
    long("show-tabs", Opt::ShowTabs),
    long("show-all", Opt::ShowAll),
    long("help", Opt::Help),
    long("version", Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のファイル名以降をすべてファイル名として扱う。
pub fn parse<I>(args: I, posixly_correct: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options::default();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let opt = match arg? {
            Arg::Operand(file) => {
                opts.files.push(file);
                continue;
            }
            Arg::Opt(opt, _) => opt,
        };
        match opt {
            Opt::NumberNonblank => {
                opts.number = true;
                opts.number_nonblank = true;
            }
            Opt::ShowEndsNonprinting => {
                opts.show_ends = true;
                opts.show_nonprinting = true;
            }
            Opt::Number => opts.number = true,
            Opt::SqueezeBlank => opts.squeeze_blank = true,
            Opt::ShowTabsNonprinting => {
                opts.show_tabs = true;
                opts.show_nonprinting = true;
            }
            // 出力は常にバッファリングしない (GNU と同じく無視する)
            Opt::Unbuffered => {}
            Opt::ShowNonprinting => opts.show_nonprinting = true,
            Opt::ShowAll => {
                opts.show_nonprinting = true;
                opts.show_ends = true;
                opts.show_tabs = true;
            }
            Opt::ShowEnds => opts.show_ends = true,
            Opt::ShowTabs => opts.show_tabs = true,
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
        parse(args.iter().map(OsString::from), false)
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
    fn no_options_is_plain() {
        let o = opts(&["a", "-", "b"]);
        assert!(o.is_plain());
        assert_eq!(o.files, ["a", "-", "b"]);
        // -u は無視する
        assert!(opts(&["-u"]).is_plain());
    }

    #[test]
    fn combined_short_options() {
        let o = opts(&["-A"]);
        assert!(o.show_nonprinting && o.show_ends && o.show_tabs && !o.number);
        let o = opts(&["-e"]);
        assert!(o.show_nonprinting && o.show_ends && !o.show_tabs);
        let o = opts(&["-t"]);
        assert!(o.show_nonprinting && o.show_tabs && !o.show_ends);
        let o = opts(&["-bs", "x", "-n"]);
        assert!(o.number && o.number_nonblank && o.squeeze_blank);
        assert_eq!(o.files, ["x"]);
    }

    #[test]
    fn long_options() {
        let o = opts(&["--number", "--show-e", "--sq", "--show-t"]);
        assert!(o.number && !o.number_nonblank && o.show_ends && o.squeeze_blank && o.show_tabs);
        assert!(!o.show_nonprinting);
        assert!(opts(&["--number-n"]).number_nonblank);
        assert!(opts(&["--show-a"]).show_nonprinting);
        assert_eq!(run(&["--he"]), Ok(Command::Help));
        assert_eq!(run(&["--v"]), Ok(Command::Version));
    }

    #[test]
    fn errors() {
        assert_eq!(err(&["-x"]), "invalid option -- 'x'");
        assert_eq!(
            err(&["--num"]),
            "option '--num' is ambiguous; possibilities: '--number-nonblank' '--number'"
        );
        assert_eq!(
            err(&["--show"]),
            "option '--show' is ambiguous; possibilities: '--show-nonprinting' '--show-ends' '--show-tabs' '--show-all'"
        );
        assert_eq!(
            err(&["--number=1"]),
            "option '--number' doesn't allow an argument"
        );
    }

    #[test]
    fn posixly_correct_stops_at_first_operand() {
        match parse(["a", "-n"].map(OsString::from), true) {
            Ok(Command::Run(o)) => {
                assert!(o.is_plain());
                assert_eq!(o.files, ["a", "-n"]);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}
