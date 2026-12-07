//! コマンドライン引数の解析 (GNU coreutils 9.4 の realpath.c と同じ解釈)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use realpath::canon::Mode;

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// 要素の存在の要求 (`-e`・`-m`。既定は最後の要素以外が存在すること)。
    pub mode: Mode,
    /// シンボリックリンクを解決しない (`CAN_NOLINKS`。`-s` と `-L`)。
    pub nolinks: bool,
    /// `-L`: `..` を先に字面で解決してから、もう一度シンボリックリンクを解決する。
    pub logical: bool,
    /// エラーメッセージを表示する (`-q` で偽)。
    pub verbose: bool,
    /// 各行の終わり (`-z` なら NUL)。
    pub line_end: u8,
    /// `--relative-to` (`--relative-base` だけなら同じ値)。
    pub relative_to: Option<OsString>,
    /// `--relative-base`。
    pub relative_base: Option<OsString>,
    /// `--relative-base` だけが指定され、`relative_to` がその値を使っているか
    /// (GNU では同じポインタになり、正規化を 1 回で済ませる)。
    pub base_is_to: bool,
    /// 処理するファイル。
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
    Existing,
    Missing,
    RelativeTo,
    RelativeBase,
    Quiet,
    Strip,
    Zero,
    Logical,
    Physical,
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

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"eLmPqsz"`。
const SHORT_OPTS: [ShortOpt<Opt>; 7] = [
    short(b'e', Opt::Existing),
    short(b'L', Opt::Logical),
    short(b'm', Opt::Missing),
    short(b'P', Opt::Physical),
    short(b'q', Opt::Quiet),
    short(b's', Opt::Strip),
    short(b'z', Opt::Zero),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 12] = [
    long("canonicalize-existing", HasArg::No, Opt::Existing),
    long("canonicalize-missing", HasArg::No, Opt::Missing),
    long("relative-to", HasArg::Required, Opt::RelativeTo),
    long("relative-base", HasArg::Required, Opt::RelativeBase),
    long("quiet", HasArg::No, Opt::Quiet),
    long("strip", HasArg::No, Opt::Strip),
    long("no-symlinks", HasArg::No, Opt::Strip),
    long("zero", HasArg::No, Opt::Zero),
    long("logical", HasArg::No, Opt::Logical),
    long("physical", HasArg::No, Opt::Physical),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
pub fn parse<I>(args: I, posixly_correct: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut o = Options {
        mode: Mode::AllButLast,
        nolinks: false,
        logical: false,
        verbose: true,
        line_end: b'\n',
        relative_to: None,
        relative_base: None,
        base_is_to: false,
        files: Vec::new(),
    };
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(name) => o.files.push(name),
            Arg::Opt(Opt::Existing, _) => o.mode = Mode::Existing,
            Arg::Opt(Opt::Missing, _) => o.mode = Mode::Missing,
            Arg::Opt(Opt::Logical, _) => {
                o.nolinks = true;
                o.logical = true;
            }
            Arg::Opt(Opt::Strip, _) => {
                o.nolinks = true;
                o.logical = false;
            }
            Arg::Opt(Opt::Physical, _) => {
                o.nolinks = false;
                o.logical = false;
            }
            Arg::Opt(Opt::Quiet, _) => o.verbose = false,
            Arg::Opt(Opt::Zero, _) => o.line_end = 0,
            Arg::Opt(Opt::RelativeTo, v) => o.relative_to = v,
            Arg::Opt(Opt::RelativeBase, v) => o.relative_base = v,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    if o.files.is_empty() {
        return Err(UsageError("missing operand".to_owned()));
    }
    if o.relative_base.is_some() && o.relative_to.is_none() {
        o.relative_to.clone_from(&o.relative_base);
        o.base_is_to = true;
    }
    Ok(Command::Run(o))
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

    #[test]
    fn modes_and_links() {
        let o = opts(&["x"]);
        assert_eq!(
            (o.mode, o.nolinks, o.logical),
            (Mode::AllButLast, false, false)
        );
        let o = opts(&["-em", "x"]);
        assert_eq!(o.mode, Mode::Missing);
        let o = opts(&["-me", "x"]);
        assert_eq!(o.mode, Mode::Existing);
        let o = opts(&["-L", "x"]);
        assert_eq!((o.nolinks, o.logical), (true, true));
        let o = opts(&["-Ls", "x"]);
        assert_eq!((o.nolinks, o.logical), (true, false));
        let o = opts(&["-sP", "x"]);
        assert_eq!((o.nolinks, o.logical), (false, false));
        let o = opts(&["--no-s", "x", "-qz"]);
        assert_eq!((o.nolinks, o.verbose, o.line_end), (true, false, 0));
    }

    #[test]
    fn relative_options() {
        let o = opts(&["--relative-base=/a", "x"]);
        assert_eq!(
            (o.relative_to, o.relative_base, o.base_is_to),
            (Some("/a".into()), Some("/a".into()), true)
        );
        let o = opts(&["--relative-to", "/b", "--relative-base=/a", "x"]);
        assert_eq!(
            (o.relative_to, o.relative_base, o.base_is_to),
            (Some("/b".into()), Some("/a".into()), false)
        );
    }

    #[test]
    fn errors_and_help() {
        assert_eq!(run(&[]), Err(UsageError("missing operand".into())));
        assert_eq!(run(&["-q"]), Err(UsageError("missing operand".into())));
        assert_eq!(run(&["x", "--he"]), Ok(Command::Help));
        assert!(matches!(run(&["--s", "x"]), Ok(Command::Run(_))));
        assert!(run(&["--relative", "x"]).is_err());
    }
}
