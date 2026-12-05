//! コマンドライン引数の解析 (`fsh_common::getopt` を使う GNU getopt_long 互換)。
//!
//! GNU の tr は `getopt_long` に `"+AcCdst"` を渡すため、`POSIXLY_CORRECT` に関係なく
//! 最初のオペランド以降はすべてオペランドになる (`tr a -d` の `-d` は STRING2)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// 解析済みのオプション。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// SET1 の補集合を使う (`-c`, `-C`)。
    pub complement: bool,
    /// SET1 の文字を削除する (`-d`)。
    pub delete: bool,
    /// 連続する同じ文字を 1 つにまとめる (`-s`)。
    pub squeeze: bool,
    /// SET1 を SET2 の長さに切り詰める (`-t`)。
    pub truncate_set1: bool,
    /// C ロケールで動く (`-A`。AIX 互換の非公開のオプション)。
    pub c_locale: bool,
    /// STRING1・STRING2 (個数の検査は呼び出し側で行う)。
    pub operands: Vec<OsString>,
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
    CLocale,
    Complement,
    Delete,
    Squeeze,
    Truncate,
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

const SHORT_OPTS: [ShortOpt<Opt>; 6] = [
    short(b'A', Opt::CLocale),
    short(b'c', Opt::Complement),
    short(b'C', Opt::Complement),
    short(b'd', Opt::Delete),
    short(b's', Opt::Squeeze),
    short(b't', Opt::Truncate),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 6] = [
    long("complement", Opt::Complement),
    long("delete", Opt::Delete),
    long("squeeze-repeats", Opt::Squeeze),
    long("truncate-set1", Opt::Truncate),
    long("help", Opt::Help),
    long("version", Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
pub fn parse<I>(args: I) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options::default();
    // GNU は optstring の先頭に '+' を付けるため、常に最初のオペランドで解析を止める
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, true) {
        let opt = match arg? {
            Arg::Operand(s) => {
                opts.operands.push(s);
                continue;
            }
            Arg::Opt(opt, _) => opt,
        };
        match opt {
            Opt::CLocale => opts.c_locale = true,
            Opt::Complement => opts.complement = true,
            Opt::Delete => opts.delete = true,
            Opt::Squeeze => opts.squeeze = true,
            Opt::Truncate => opts.truncate_set1 = true,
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
        parse(args.iter().map(OsString::from))
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn short_and_long_options() {
        let o = opts(&["-cdst", "a", "b"]);
        assert!(o.complement && o.delete && o.squeeze && o.truncate_set1 && !o.c_locale);
        assert_eq!(o.operands, ["a", "b"]);
        assert!(opts(&["-C", "x"]).complement);
        assert!(opts(&["-A", "x"]).c_locale);
        let o = opts(&["--compl", "--del", "--sq", "--tr", "x"]);
        assert!(o.complement && o.delete && o.squeeze && o.truncate_set1);
        assert_eq!(run(&["--he"]), Ok(Command::Help));
        assert_eq!(run(&["--v"]), Ok(Command::Version));
    }

    #[test]
    fn stops_at_first_operand() {
        let o = opts(&["a", "-d"]);
        assert!(!o.delete);
        assert_eq!(o.operands, ["a", "-d"]);
        let o = opts(&["--", "-a", "--"]);
        assert_eq!(o.operands, ["-a", "--"]);
        assert_eq!(opts(&["-", "x"]).operands, ["-", "x"]);
    }

    #[test]
    fn errors() {
        assert_eq!(
            run(&["-x"]),
            Err(UsageError("invalid option -- 'x'".to_owned()))
        );
        assert_eq!(
            run(&["--delete=1"]),
            Err(UsageError(
                "option '--delete' doesn't allow an argument".to_owned()
            ))
        );
    }
}
