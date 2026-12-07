//! コマンドライン引数の解析 (GNU coreutils 9.4 の chmod.c と同じ解釈)。
//!
//! 短いオプションは `-R`・`-c`・`-f`・`-v`。長いオプションは `--changes`・`--recursive`・
//! `--no-preserve-root`・`--preserve-root`・`--quiet`・`--reference=RFILE`・`--silent`・
//! `--verbose`・`--help`・`--version`。
//!
//! GNU は `chmod -w file` のような `-` で始まるモードを受け付けるため、モードに使う文字
//! (`rwxXstugoa,+=` と `0`〜`7`) を「省略可能な引数を取る短いオプション」として getopt に渡し、
//! それが現れたら**そのオプションを含む引数全体** (`argv[optind - 1]`) をモードとして使う
//! (複数あれば `,` でつなぐ)。そのため `-Rw` は `-R` と `-w` ではなく、モード `-Rw` (不正) になる。

use std::cell::RefCell;
use std::ffi::OsString;
use std::rc::Rc;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;

/// `-c`・`-v` の表示の詳しさ。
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

/// モードの指定。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModeSpec {
    /// `MODE` (`from_option` はオプションの形 (`-w` 等) で指定されたか。GNU の
    /// `diagnose_surprises`)。
    Mode { text: Vec<u8>, from_option: bool },
    /// `--reference=RFILE`。
    Reference(OsString),
}

/// 実行の設定。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// `-R`。
    pub recurse: bool,
    /// `-f`: ほとんどのエラーメッセージを表示しない。
    pub silent: bool,
    pub verbosity: Verbosity,
    /// `--preserve-root` (最後に指定したほうが有効)。
    pub preserve_root: bool,
    pub spec: ModeSpec,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    /// モードの文字 (`-w` 等)。
    Mode,
    Recursive,
    Changes,
    Silent,
    Verbose,
    NoPreserveRoot,
    PreserveRoot,
    Reference,
    Help,
    Version,
}

const fn no_arg(ch: u8, id: Opt) -> ShortOpt<Opt> {
    ShortOpt {
        ch,
        has_arg: HasArg::No,
        id,
    }
}

const fn mode_char(ch: u8) -> ShortOpt<Opt> {
    ShortOpt {
        ch,
        has_arg: HasArg::Optional,
        id: Opt::Mode,
    }
}

/// GNU の短いオプションの文字列
/// `"Rcfvr::w::x::X::s::t::u::g::o::a::,::+::=::0::1::2::3::4::5::6::7::"`。
const SHORT_OPTS: [ShortOpt<Opt>; 25] = [
    no_arg(b'R', Opt::Recursive),
    no_arg(b'c', Opt::Changes),
    no_arg(b'f', Opt::Silent),
    no_arg(b'v', Opt::Verbose),
    mode_char(b'r'),
    mode_char(b'w'),
    mode_char(b'x'),
    mode_char(b'X'),
    mode_char(b's'),
    mode_char(b't'),
    mode_char(b'u'),
    mode_char(b'g'),
    mode_char(b'o'),
    mode_char(b'a'),
    mode_char(b','),
    mode_char(b'+'),
    mode_char(b'='),
    mode_char(b'0'),
    mode_char(b'1'),
    mode_char(b'2'),
    mode_char(b'3'),
    mode_char(b'4'),
    mode_char(b'5'),
    mode_char(b'6'),
    mode_char(b'7'),
];

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `long_options` と同じ順序 (省略形が複数に一致したときの候補の順に効く)。
const LONG_OPTS: [LongOpt<Opt>; 10] = [
    long("changes", HasArg::No, Opt::Changes),
    long("recursive", HasArg::No, Opt::Recursive),
    long("no-preserve-root", HasArg::No, Opt::NoPreserveRoot),
    long("preserve-root", HasArg::No, Opt::PreserveRoot),
    long("quiet", HasArg::No, Opt::Silent),
    long("reference", HasArg::Required, Opt::Reference),
    long("silent", HasArg::No, Opt::Silent),
    long("verbose", HasArg::No, Opt::Verbose),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱う。
/// `utf8` はエラーメッセージの引用符 (gnulib の `quote`) を UTF-8 の形にするか。
/// エラーは `Try 'chmod --help' ...` を続けて表示するもの。モードの文字列の検査
/// (`invalid mode`) は呼び出し側で行う (GNU と同じく、オペランドの不足の検査より後)。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    // getopt が最後に読んだ引数 (GNU の `argv[optind - 1]`。モードの文字を含む引数全体を
    // 取り出すため)。
    //
    // この方法は `fsh_common::getopt::Parser` の次の性質に依存している: 引数は 1 つずつ必要に
    // なった時点で読み、先読みしない。省略可能な引数 (`HasArg::Optional`) では次の要素を読まない。
    // そのため、モードの文字が返った時点で最後に読んだ引数が、その文字を含む引数になる。
    // Parser が先読みするように変わるとこの前提が崩れる (args::tests::mode_options で確かめている)。
    // Parser に直前に読んだ引数を返す API があれば、それに置き換える。
    let current: Rc<RefCell<OsString>> = Rc::default();
    let tracked = {
        let current = Rc::clone(&current);
        args.into_iter()
            .inspect(move |a| a.clone_into(&mut current.borrow_mut()))
    };
    let mut recurse = false;
    let mut silent = false;
    let mut verbosity = Verbosity::Off;
    let mut preserve_root = false;
    let mut reference = None;
    let mut mode: Option<Vec<u8>> = None;
    let mut operands = Vec::new();
    for arg in Parser::new(tracked, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(s) => operands.push(s),
            Arg::Opt(Opt::Mode, _) => {
                let current = current.borrow();
                let text = osstr::to_bytes(&current);
                let m = mode.get_or_insert_with(Vec::new);
                if !m.is_empty() {
                    m.push(b',');
                }
                m.extend_from_slice(&text);
            }
            Arg::Opt(Opt::Recursive, _) => recurse = true,
            Arg::Opt(Opt::Changes, _) => verbosity = Verbosity::ChangesOnly,
            Arg::Opt(Opt::Silent, _) => silent = true,
            Arg::Opt(Opt::Verbose, _) => verbosity = Verbosity::High,
            Arg::Opt(Opt::NoPreserveRoot, _) => preserve_root = false,
            Arg::Opt(Opt::PreserveRoot, _) => preserve_root = true,
            Arg::Opt(Opt::Reference, value) => reference = value,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    let mut operands = operands.into_iter();
    let (spec, mode_operand) = match (reference, mode) {
        (Some(_), Some(_)) => {
            return Err(UsageError(
                "cannot combine mode and --reference options".to_owned(),
            ))
        }
        (Some(r), None) => (Some(ModeSpec::Reference(r)), false),
        (None, Some(text)) => (
            Some(ModeSpec::Mode {
                text,
                from_option: true,
            }),
            false,
        ),
        // 最初のオペランドがモード
        (None, None) => (
            operands.next().map(|m| ModeSpec::Mode {
                text: osstr::to_bytes(&m).into_owned(),
                from_option: false,
            }),
            true,
        ),
    };
    let files: Vec<OsString> = operands.collect();
    let spec = match spec {
        Some(spec) if !files.is_empty() => spec,
        Some(ModeSpec::Mode { text, .. }) if mode_operand => {
            return Err(UsageError(format!(
                "missing operand after {}",
                fsh_common::quote::locale_quote_bytes(&text, utf8)
            )));
        }
        _ => return Err(UsageError("missing operand".to_owned())),
    };
    Ok(Command::Run(Options {
        recurse,
        silent,
        verbosity,
        preserve_root,
        spec,
        files,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), false, false)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("{other:?}"),
        }
    }

    fn mode(text: &str, from_option: bool) -> ModeSpec {
        ModeSpec::Mode {
            text: text.as_bytes().to_vec(),
            from_option,
        }
    }

    fn err(msg: &str) -> Result<Command, UsageError> {
        Err(UsageError(msg.into()))
    }

    #[test]
    fn mode_operand() {
        let o = opts(&["644", "a", "b"]);
        assert_eq!(o.spec, mode("644", false));
        assert_eq!(o.files, ["a", "b"]);
        assert_eq!(o.verbosity, Verbosity::Off);
        assert!(!o.recurse && !o.silent && !o.preserve_root);
        let o = opts(&["a", "-R", "--", "-w", "-x"]);
        assert_eq!(o.spec, mode("a", false));
        assert_eq!(o.files, ["-w", "-x"]);
        assert!(o.recurse);
    }

    #[test]
    fn mode_options() {
        let o = opts(&["-w", "f"]);
        assert_eq!(o.spec, mode("-w", true));
        assert_eq!(o.files, ["f"]);
        // 引数全体がモードになり、複数は `,` でつなぐ
        let o = opts(&["-rwx", "f", "-s", "-0"]);
        assert_eq!(o.spec, mode("-rwx,-s,-0", true));
        // 前のオプションの文字も含めた引数全体
        assert_eq!(opts(&["-Rw", "f"]).spec, mode("-Rw", true));
        assert_eq!(opts(&["-cvw", "f"]).spec, mode("-cvw", true));
        assert_eq!(opts(&["-c", "-v", "f", "g"]).verbosity, Verbosity::High);
        assert_eq!(
            opts(&["-v", "-c", "f", "g"]).verbosity,
            Verbosity::ChangesOnly
        );
        let o = opts(&["-f", "--preserve-root", "--recursive", "f", "g"]);
        assert!(o.silent && o.preserve_root && o.recurse);
        assert!(!opts(&["--preserve", "--no-p", "f", "g"]).preserve_root);
        assert!(opts(&["--q", "f", "g"]).silent);
        assert!(opts(&["--si", "f", "g"]).silent);
    }

    #[test]
    fn reference() {
        let o = opts(&["--reference=r", "f"]);
        assert_eq!(o.spec, ModeSpec::Reference("r".into()));
        assert_eq!(o.files, ["f"]);
        let o = opts(&["--ref", "r", "f", "g"]);
        assert_eq!(o.files, ["f", "g"]);
        assert_eq!(
            run(&["--reference=r", "-w", "f"]),
            err("cannot combine mode and --reference options")
        );
        assert_eq!(run(&["--reference=r"]), err("missing operand"));
    }

    #[test]
    fn posixly_correct() {
        let r = parse(["644", "-w", "f"].map(OsString::from), true, false);
        match r {
            Ok(Command::Run(o)) => {
                assert_eq!(o.spec, mode("644", false));
                assert_eq!(o.files, ["-w", "f"]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn errors() {
        assert_eq!(run(&[]), err("missing operand"));
        assert_eq!(run(&["-w"]), err("missing operand"));
        assert_eq!(run(&["-v"]), err("missing operand"));
        assert_eq!(run(&["644"]), err("missing operand after '644'"));
        assert_eq!(run(&["--", "644"]), err("missing operand after '644'"));
        assert_eq!(run(&["-y"]), err("invalid option -- 'y'"));
        assert_eq!(
            run(&["--re", "f"]),
            err("option '--re' is ambiguous; possibilities: '--recursive' '--reference'")
        );
        assert_eq!(
            run(&["--reference"]),
            err("option '--reference' requires an argument")
        );
        assert_eq!(run(&["--help", "-y"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
    }
}
