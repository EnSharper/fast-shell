//! コマンドライン引数の解析 (GNU coreutils 9.4 の chcon.c と同じ解釈)。
//!
//! 短いオプションは `-H`・`-L`・`-P`・`-R`・`-h`・`-v`・`-u USER`・`-r ROLE`・`-t TYPE`・
//! `-l RANGE`。長いオプションは `--recursive`・`--dereference`・`--no-dereference`・
//! `--no-preserve-root`・`--preserve-root`・`--reference=RFILE`・`--user`・`--role`・`--type`・
//! `--range`・`--verbose`・`--help`・`--version`。

use std::ffi::OsString;

use fsh_common::fts::Follow;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;

/// 新しいコンテキストの指定。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spec {
    /// `CONTEXT` のオペランド。
    Context(Vec<u8>),
    /// `--reference=RFILE` (`-u` 等と同時の指定は、`RFILE` を読んだ後でエラーにする)。
    Reference {
        file: OsString,
        /// `-u`・`-r`・`-t`・`-l` も指定した (`conflicting security context specifiers given`)。
        conflicting: bool,
    },
    /// `-u`・`-r`・`-t`・`-l` で一部を変える。
    Components(Components),
}

/// `-u`・`-r`・`-t`・`-l` の値 (最後の指定が有効)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Components {
    pub user: Option<Vec<u8>>,
    pub role: Option<Vec<u8>>,
    pub type_: Option<Vec<u8>>,
    pub range: Option<Vec<u8>>,
}

impl Components {
    fn any(&self) -> bool {
        self.user.is_some() || self.role.is_some() || self.type_.is_some() || self.range.is_some()
    }
}

/// 実行の設定。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// `-R`。
    pub recurse: bool,
    /// `-v`。
    pub verbose: bool,
    /// `-H`・`-L`・`-P` (`-R` が無ければ常に [`Follow::Physical`])。
    pub follow: Follow,
    /// シンボリックリンクの参照先を変えるか (GNU の `affect_symlink_referent`)。
    pub affect_symlink_referent: bool,
    /// `--preserve-root` (最後に指定したほうが有効)。
    pub preserve_root: bool,
    pub spec: Spec,
    /// 対象のファイル (1 個以上)。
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
    NoDereference,
    Verbose,
    User,
    Role,
    Type,
    Range,
    Dereference,
    NoPreserveRoot,
    PreserveRoot,
    Reference,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

/// GNU の短いオプションの文字列 `"HLPRhvu:r:t:l:"`。
const SHORT_OPTS: [ShortOpt<Opt>; 10] = [
    short(b'H', HasArg::No, Opt::CommandLine),
    short(b'L', HasArg::No, Opt::Logical),
    short(b'P', HasArg::No, Opt::Physical),
    short(b'R', HasArg::No, Opt::Recursive),
    short(b'h', HasArg::No, Opt::NoDereference),
    short(b'v', HasArg::No, Opt::Verbose),
    short(b'u', HasArg::Required, Opt::User),
    short(b'r', HasArg::Required, Opt::Role),
    short(b't', HasArg::Required, Opt::Type),
    short(b'l', HasArg::Required, Opt::Range),
];

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// chcon の `long_options` と同じ順序 (省略形が複数に一致したときの候補の順に効く)。
const LONG_OPTS: [LongOpt<Opt>; 13] = [
    long("recursive", HasArg::No, Opt::Recursive),
    long("dereference", HasArg::No, Opt::Dereference),
    long("no-dereference", HasArg::No, Opt::NoDereference),
    long("no-preserve-root", HasArg::No, Opt::NoPreserveRoot),
    long("preserve-root", HasArg::No, Opt::PreserveRoot),
    long("reference", HasArg::Required, Opt::Reference),
    long("user", HasArg::Required, Opt::User),
    long("role", HasArg::Required, Opt::Role),
    long("type", HasArg::Required, Opt::Type),
    long("range", HasArg::Required, Opt::Range),
    long("verbose", HasArg::No, Opt::Verbose),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱う。
/// `utf8` はエラーメッセージの引用符 (gnulib の `quote`) を UTF-8 の形にするか。
///
/// `--reference` のファイルの読み込みと、`CONTEXT` の検査 (SELinux が有効なときだけ) は
/// 呼び出し側で行う (GNU と同じく、オペランドの不足の検査より後)。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ParseError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut recurse = false;
    let mut verbose = false;
    let mut follow = Follow::Physical;
    // GNU の `dereference` (1・0・-1)
    let mut dereference: Option<bool> = None;
    let mut preserve_root = false;
    let mut reference = None;
    let mut components = Components::default();
    let mut operands = Vec::new();
    let value = |v: Option<OsString>| {
        Some(osstr::to_bytes(&v.expect("引数を必ず取るオプション")).into_owned())
    };
    let parser = Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct);
    for arg in parser {
        match arg.map_err(ParseError::Usage)? {
            Arg::Operand(s) => operands.push(s),
            Arg::Opt(Opt::CommandLine, _) => follow = Follow::CommandLine,
            Arg::Opt(Opt::Logical, _) => follow = Follow::Logical,
            Arg::Opt(Opt::Physical, _) => follow = Follow::Physical,
            Arg::Opt(Opt::Recursive, _) => recurse = true,
            Arg::Opt(Opt::NoDereference, _) => dereference = Some(false),
            Arg::Opt(Opt::Dereference, _) => dereference = Some(true),
            Arg::Opt(Opt::Verbose, _) => verbose = true,
            Arg::Opt(Opt::User, v) => components.user = value(v),
            Arg::Opt(Opt::Role, v) => components.role = value(v),
            Arg::Opt(Opt::Type, v) => components.type_ = value(v),
            Arg::Opt(Opt::Range, v) => components.range = value(v),
            Arg::Opt(Opt::NoPreserveRoot, _) => preserve_root = false,
            Arg::Opt(Opt::PreserveRoot, _) => preserve_root = true,
            Arg::Opt(Opt::Reference, v) => reference = v,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }

    let affect_symlink_referent;
    if recurse {
        if follow == Follow::Physical {
            if dereference == Some(true) {
                return Err(ParseError::Fatal(
                    "-R --dereference requires either -H or -L".to_owned(),
                ));
            }
            affect_symlink_referent = false;
        } else {
            if dereference == Some(false) {
                return Err(ParseError::Fatal("-R -h requires -P".to_owned()));
            }
            affect_symlink_referent = true;
        }
    } else {
        follow = Follow::Physical;
        affect_symlink_referent = dereference != Some(false);
    }

    let component_specified = components.any();
    let needed = if reference.is_some() || component_specified {
        1
    } else {
        2
    };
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
        Some(file) => Spec::Reference {
            file,
            conflicting: component_specified,
        },
        None if component_specified => Spec::Components(components),
        None => {
            Spec::Context(osstr::to_bytes(&operands.next().expect("2 個以上ある")).into_owned())
        }
    };
    Ok(Command::Run(Options {
        recurse,
        verbose,
        follow,
        affect_symlink_referent,
        preserve_root,
        spec,
        files: operands.collect(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, ParseError> {
        parse(args.iter().map(OsString::from), false, false)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("{other:?}"),
        }
    }

    fn usage(msg: &str) -> Result<Command, ParseError> {
        Err(ParseError::Usage(UsageError(msg.into())))
    }

    fn fatal(msg: &str) -> Result<Command, ParseError> {
        Err(ParseError::Fatal(msg.into()))
    }

    #[test]
    fn defaults() {
        let o = opts(&["u:r:t", "a", "b"]);
        assert_eq!(o.spec, Spec::Context(b"u:r:t".to_vec()));
        assert_eq!(o.files, ["a", "b"]);
        assert_eq!(o.follow, Follow::Physical);
        assert!(o.affect_symlink_referent);
        assert!(!o.recurse && !o.verbose && !o.preserve_root);
    }

    #[test]
    fn components() {
        let o = opts(&["-u", "x", "--role=y", "-tz", "-l", "s0", "--type", "w", "f"]);
        assert_eq!(
            o.spec,
            Spec::Components(Components {
                user: Some(b"x".to_vec()),
                role: Some(b"y".to_vec()),
                type_: Some(b"w".to_vec()),
                range: Some(b"s0".to_vec()),
            })
        );
        assert_eq!(o.files, ["f"]);
        // 空の値も指定したことになる
        let o = opts(&["-t", "", "f"]);
        assert!(matches!(o.spec, Spec::Components(_)));
        let o = opts(&["--reference=r", "-t", "x", "f"]);
        assert_eq!(
            o.spec,
            Spec::Reference {
                file: "r".into(),
                conflicting: true
            }
        );
    }

    #[test]
    fn traversal() {
        let o = opts(&["-R", "c", "f"]);
        assert_eq!(o.follow, Follow::Physical);
        assert!(!o.affect_symlink_referent);
        let o = opts(&["-RHLP", "c", "f"]);
        assert_eq!(o.follow, Follow::Physical);
        let o = opts(&["-RLH", "c", "f"]);
        assert_eq!(o.follow, Follow::CommandLine);
        assert!(o.affect_symlink_referent);
        assert_eq!(run(&["-RL", "-h", "c", "f"]), fatal("-R -h requires -P"));
        assert_eq!(
            run(&["-R", "--dereference", "c", "f"]),
            fatal("-R --dereference requires either -H or -L")
        );
        assert!(opts(&["-RH", "--deref", "c", "f"]).affect_symlink_referent);
        assert_eq!(opts(&["-L", "c", "f"]).follow, Follow::Physical);
        assert!(!opts(&["-h", "c", "f"]).affect_symlink_referent);
        assert!(opts(&["-h", "--dereference", "c", "f"]).affect_symlink_referent);
        // 検査はオペランドの不足より先
        assert_eq!(run(&["-RL", "-h"]), fatal("-R -h requires -P"));
    }

    #[test]
    fn errors() {
        assert_eq!(run(&[]), usage("missing operand"));
        assert_eq!(run(&["-v"]), usage("missing operand"));
        assert_eq!(run(&["c"]), usage("missing operand after 'c'"));
        assert_eq!(run(&["-t", "x"]), usage("missing operand"));
        assert_eq!(run(&["--reference=r"]), usage("missing operand"));
        assert_eq!(run(&["-f"]), usage("invalid option -- 'f'"));
        assert_eq!(
            run(&["--re", "c", "f"]),
            usage("option '--re' is ambiguous; possibilities: '--recursive' '--reference'")
        );
        assert_eq!(run(&["-t"]), usage("option requires an argument -- 't'"));
        assert_eq!(run(&["--help", "-y"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
    }

    #[test]
    fn posixly_correct() {
        match parse(["c", "-v", "f"].map(OsString::from), true, false) {
            Ok(Command::Run(o)) => {
                assert_eq!(o.files, ["-v", "f"]);
                assert!(!o.verbose);
            }
            other => panic!("{other:?}"),
        }
    }
}
