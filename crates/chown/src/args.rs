//! コマンドライン引数の解析 (GNU coreutils 9.4 の chown.c・chgrp.c と同じ解釈)。
//!
//! 短いオプションは `-H`・`-L`・`-P`・`-R`・`-c`・`-f`・`-h`・`-v`。長いオプションは
//! `--changes`・`--dereference`・`--from=CURRENT_OWNER:CURRENT_GROUP` (chown だけ)・
//! `--no-dereference`・`--no-preserve-root`・`--preserve-root`・`--quiet`・`--recursive`・
//! `--reference=RFILE`・`--silent`・`--verbose`・`--help`・`--version`。

use std::ffi::OsStr;

use fsh_common::fts::Follow;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;

use crate::Mode;

/// `-c`・`-v` の表示の詳しさ (GNU の `enum Verbosity`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Verbosity {
    /// 表示しない (既定)。
    #[default]
    Off,
    /// `-c`: 変更したときだけ表示する。
    ChangesOnly,
    /// `-v`: すべてのファイルについて表示する。
    High,
}

/// 新しい所有者の指定。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spec {
    /// `OWNER[:GROUP]` (chown) または `GROUP` (chgrp) のオペランド。
    Operand(Vec<u8>),
    /// `--reference=RFILE`。
    Reference(&'static OsStr),
}

/// 実行の設定。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// `-R`。
    pub recurse: bool,
    /// `-f`: ほとんどのエラーメッセージを表示しない。
    pub silent: bool,
    pub verbosity: Verbosity,
    /// `-H`・`-L`・`-P` (`-R` が無ければ常に [`Follow::Physical`])。
    pub follow: Follow,
    /// シンボリックリンクの参照先を変えるか (GNU の `affect_symlink_referent`)。
    pub affect_symlink_referent: bool,
    /// `--preserve-root` (最後に指定したほうが有効)。
    pub preserve_root: bool,
    /// `--from` の所有者とグループ (`u32::MAX` は条件なし)。
    pub required_uid: u32,
    pub required_gid: u32,
    pub spec: Spec,
    /// 対象のファイル (1 個以上)。
    pub files: Vec<&'static OsStr>,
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
pub enum ParseError {
    /// `Try '... --help'` を続けて表示するもの。
    Usage(UsageError),
    /// それだけを表示して終了コード 1 で終了するもの (GNU の `error (EXIT_FAILURE, ...)`)。
    Fatal(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    CommandLine,
    Logical,
    Physical,
    Recursive,
    Changes,
    Silent,
    NoDereference,
    Verbose,
    Dereference,
    From,
    NoPreserveRoot,
    PreserveRoot,
    Reference,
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

/// GNU の短いオプションの文字列 `"HLPRcfhv"`。
const SHORT_OPTS: [ShortOpt<Opt>; 8] = [
    short(b'H', Opt::CommandLine),
    short(b'L', Opt::Logical),
    short(b'P', Opt::Physical),
    short(b'R', Opt::Recursive),
    short(b'c', Opt::Changes),
    short(b'f', Opt::Silent),
    short(b'h', Opt::NoDereference),
    short(b'v', Opt::Verbose),
];

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// chown の `long_options` と同じ順序 (省略形が複数に一致したときの候補の順に効く)。
const CHOWN_LONG_OPTS: [LongOpt<Opt>; 13] = [
    long("recursive", HasArg::No, Opt::Recursive),
    long("changes", HasArg::No, Opt::Changes),
    long("dereference", HasArg::No, Opt::Dereference),
    long("from", HasArg::Required, Opt::From),
    long("no-dereference", HasArg::No, Opt::NoDereference),
    long("no-preserve-root", HasArg::No, Opt::NoPreserveRoot),
    long("preserve-root", HasArg::No, Opt::PreserveRoot),
    long("quiet", HasArg::No, Opt::Silent),
    long("silent", HasArg::No, Opt::Silent),
    long("reference", HasArg::Required, Opt::Reference),
    long("verbose", HasArg::No, Opt::Verbose),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// chgrp の `long_options` (chown から `--from` を除いたもの)。
const CHGRP_LONG_OPTS: [LongOpt<Opt>; 12] = [
    long("recursive", HasArg::No, Opt::Recursive),
    long("changes", HasArg::No, Opt::Changes),
    long("dereference", HasArg::No, Opt::Dereference),
    long("no-dereference", HasArg::No, Opt::NoDereference),
    long("no-preserve-root", HasArg::No, Opt::NoPreserveRoot),
    long("preserve-root", HasArg::No, Opt::PreserveRoot),
    long("quiet", HasArg::No, Opt::Silent),
    long("silent", HasArg::No, Opt::Silent),
    long("reference", HasArg::Required, Opt::Reference),
    long("verbose", HasArg::No, Opt::Verbose),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱う。
/// `utf8` はエラーメッセージの引用符 (gnulib の `quote`) を UTF-8 の形にするか。
///
/// `--from` の値は、GNU と同じく現れた時点で `parse_from` で解釈する (警告は `parse_from` が
/// 表示し、致命的なエラーは `Err` の文面で返す)。所有者の指定 (`OWNER:GROUP`・`GROUP`) の解釈と
/// `--reference` のファイルの `stat` は呼び出し側で行う (GNU と同じく、オペランドの不足の検査より後)。
pub fn parse<I>(
    mode: Mode,
    args: I,
    posixly_correct: bool,
    utf8: bool,
    mut parse_from: impl FnMut(&[u8]) -> Result<(u32, u32), String>,
) -> Result<Command, ParseError>
where
    I: IntoIterator<Item = &'static OsStr>,
{
    let mut recurse = false;
    let mut silent = false;
    let mut verbosity = Verbosity::Off;
    let mut follow = Follow::Physical;
    // GNU の `dereference` (1・0・-1)
    let mut dereference: Option<bool> = None;
    let mut preserve_root = false;
    let mut reference = None;
    let mut required = (u32::MAX, u32::MAX);
    let args = args.into_iter();
    // オペランドの数は高々引数の数 (伸長のたびの再確保と触るページを減らす)
    let mut operands = Vec::with_capacity(args.size_hint().0);
    let longs: &[LongOpt<Opt>] = match mode {
        Mode::Chown => &CHOWN_LONG_OPTS,
        Mode::Chgrp => &CHGRP_LONG_OPTS,
    };
    let parser = Parser::new(args, &SHORT_OPTS, longs, posixly_correct);
    for arg in parser {
        match arg.map_err(ParseError::Usage)? {
            Arg::Operand(s) => operands.push(s),
            Arg::Opt(Opt::CommandLine, _) => follow = Follow::CommandLine,
            Arg::Opt(Opt::Logical, _) => follow = Follow::Logical,
            Arg::Opt(Opt::Physical, _) => follow = Follow::Physical,
            Arg::Opt(Opt::Recursive, _) => recurse = true,
            Arg::Opt(Opt::Changes, _) => verbosity = Verbosity::ChangesOnly,
            Arg::Opt(Opt::Silent, _) => silent = true,
            Arg::Opt(Opt::NoDereference, _) => dereference = Some(false),
            Arg::Opt(Opt::Verbose, _) => verbosity = Verbosity::High,
            Arg::Opt(Opt::Dereference, _) => dereference = Some(true),
            Arg::Opt(Opt::From, value) => {
                let value = value.expect("引数を必ず取るオプション");
                required = parse_from(&osstr::to_bytes(value)).map_err(ParseError::Fatal)?;
            }
            Arg::Opt(Opt::NoPreserveRoot, _) => preserve_root = false,
            Arg::Opt(Opt::PreserveRoot, _) => preserve_root = true,
            Arg::Opt(Opt::Reference, value) => reference = value,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }

    if recurse {
        if follow == Follow::Physical {
            if dereference == Some(true) {
                return Err(ParseError::Fatal(
                    "-R --dereference requires either -H or -L".to_owned(),
                ));
            }
            dereference = Some(false);
        }
    } else {
        follow = Follow::Physical;
    }

    let needed = if reference.is_some() { 1 } else { 2 };
    if operands.len() < needed {
        let msg = match operands.last() {
            None => "missing operand".to_owned(),
            // GNU は argv の最後の要素 (並べ替えた後なので最後のオペランド) を表示する
            Some(last) => format!(
                "missing operand after {}",
                fsh_common::quote::locale_quote_bytes(&osstr::to_bytes(last), utf8)
            ),
        };
        return Err(ParseError::Usage(UsageError(msg)));
    }
    let mut operands = operands.into_iter();
    let spec = match reference {
        Some(r) => Spec::Reference(r),
        None => Spec::Operand(osstr::to_bytes(operands.next().expect("2 個以上ある")).into_owned()),
    };
    Ok(Command::Run(Options {
        recurse,
        silent,
        verbosity,
        follow,
        affect_symlink_referent: dereference != Some(false),
        preserve_root,
        required_uid: required.0,
        required_gid: required.1,
        spec,
        files: operands.collect(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_mode(mode: Mode, args: &[&'static str]) -> Result<Command, ParseError> {
        parse(
            mode,
            args.iter().copied().map(OsStr::new),
            false,
            false,
            |s| {
                if s == b"bad" {
                    Err("invalid user: 'bad'".to_owned())
                } else {
                    Ok((1, 2))
                }
            },
        )
    }

    fn run(args: &[&'static str]) -> Result<Command, ParseError> {
        run_mode(Mode::Chown, args)
    }

    fn opts(args: &[&'static str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("{other:?}"),
        }
    }

    fn usage(msg: &str) -> Result<Command, ParseError> {
        Err(ParseError::Usage(UsageError(msg.into())))
    }

    #[test]
    fn defaults() {
        let o = opts(&["u:g", "a", "b"]);
        assert_eq!(o.spec, Spec::Operand(b"u:g".to_vec()));
        assert_eq!(o.files, ["a", "b"]);
        assert_eq!(o.verbosity, Verbosity::Off);
        assert_eq!(o.follow, Follow::Physical);
        assert!(o.affect_symlink_referent);
        assert!(!o.recurse && !o.silent && !o.preserve_root);
        assert_eq!((o.required_uid, o.required_gid), (u32::MAX, u32::MAX));
    }

    #[test]
    fn traversal() {
        // -R だけなら -P と同じく参照先を変えない
        let o = opts(&["-R", "u", "f"]);
        assert_eq!(o.follow, Follow::Physical);
        assert!(!o.affect_symlink_referent);
        // 最後の指定が有効
        let o = opts(&["-RHLP", "u", "f"]);
        assert_eq!(o.follow, Follow::Physical);
        let o = opts(&["-RLH", "u", "f"]);
        assert_eq!(o.follow, Follow::CommandLine);
        assert!(o.affect_symlink_referent);
        let o = opts(&["-RL", "-h", "u", "f"]);
        assert_eq!(o.follow, Follow::Logical);
        assert!(!o.affect_symlink_referent);
        // -R が無ければ無視
        assert_eq!(opts(&["-L", "u", "f"]).follow, Follow::Physical);
        assert!(!opts(&["-h", "u", "f"]).affect_symlink_referent);
        assert!(opts(&["-h", "--dereference", "u", "f"]).affect_symlink_referent);
        assert_eq!(
            run(&["-R", "--dereference", "u", "f"]),
            Err(ParseError::Fatal(
                "-R --dereference requires either -H or -L".into()
            ))
        );
        assert!(opts(&["-RH", "--deref", "u", "f"]).affect_symlink_referent);
        // 検査はオペランドの不足より先
        assert_eq!(
            run(&["-R", "--dereference"]),
            Err(ParseError::Fatal(
                "-R --dereference requires either -H or -L".into()
            ))
        );
    }

    #[test]
    fn verbosity_and_flags() {
        assert_eq!(opts(&["-c", "-v", "u", "f"]).verbosity, Verbosity::High);
        assert_eq!(
            opts(&["-v", "-c", "u", "f"]).verbosity,
            Verbosity::ChangesOnly
        );
        let o = opts(&["-f", "--preserve-root", "--recursive", "u", "f"]);
        assert!(o.silent && o.preserve_root && o.recurse);
        assert!(!opts(&["--preserve", "--no-p", "u", "f"]).preserve_root);
        assert!(opts(&["--q", "u", "f"]).silent);
        assert!(opts(&["--si", "u", "f"]).silent);
    }

    #[test]
    fn from_and_reference() {
        let o = opts(&["--from=x", "u", "f"]);
        assert_eq!((o.required_uid, o.required_gid), (1, 2));
        assert_eq!(
            run(&["--from=bad", "-y"]),
            Err(ParseError::Fatal("invalid user: 'bad'".into()))
        );
        let o = opts(&["--reference=r", "f"]);
        assert_eq!(o.spec, Spec::Reference(OsStr::new("r")));
        assert_eq!(o.files, ["f"]);
        assert_eq!(run(&["--reference=r"]), usage("missing operand"));
        // chgrp には --from が無い
        assert_eq!(
            run_mode(Mode::Chgrp, &["--from=x", "g", "f"]),
            usage("unrecognized option '--from=x'")
        );
    }

    #[test]
    fn errors() {
        assert_eq!(run(&[]), usage("missing operand"));
        assert_eq!(run(&["-v"]), usage("missing operand"));
        assert_eq!(run(&["u"]), usage("missing operand after 'u'"));
        assert_eq!(run(&["--", "-u"]), usage("missing operand after '-u'"));
        assert_eq!(run(&["-y"]), usage("invalid option -- 'y'"));
        assert_eq!(
            run(&["--re", "u", "f"]),
            usage("option '--re' is ambiguous; possibilities: '--recursive' '--reference'")
        );
        assert_eq!(
            run(&["--reference"]),
            usage("option '--reference' requires an argument")
        );
        assert_eq!(run(&["--help", "-y"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
    }

    #[test]
    fn posixly_correct() {
        let r = parse(
            Mode::Chown,
            ["u", "-v", "f"].map(OsStr::new),
            true,
            false,
            |_| Ok((0, 0)),
        );
        match r {
            Ok(Command::Run(o)) => {
                assert_eq!(o.files, ["-v", "f"]);
                assert_eq!(o.verbosity, Verbosity::Off);
            }
            other => panic!("{other:?}"),
        }
    }
}
