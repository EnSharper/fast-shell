//! コマンドライン引数の解析 (GNU coreutils 9.4 の rm.c と同じ解釈)。
//!
//! 短いオプションは `-d`・`-f`・`-i`・`-r`・`-v`・`-I`・`-R`。長いオプションは `--force`・
//! `--interactive[=WHEN]`・`--one-file-system`・`--no-preserve-root`・`--preserve-root[=all]`・
//! `---presume-input-tty` (試験用の隠しオプション)・`--recursive`・`--dir`・`--verbose`・`--help`・
//! `--version`。GNU の `getopt_long` と同じく先頭から順に処理し、`--help`・`--version` やエラーは
//! 現れた時点で結果が決まる。

use std::ffi::OsStr;

use fsh_common::argmatch::xargmatch;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::{shell_quote, Style};

/// 問い合わせの方針 (GNU の `enum rm_interactive`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Interactive {
    /// 常に問い合わせる (`-i`・`--interactive=always`)。
    Always,
    /// 標準入力が端末で、書き込み禁止のファイルのときだけ問い合わせる (既定・`-I`)。
    #[default]
    Sometimes,
    /// 問い合わせない (`-f`・`--interactive=never`)。
    Never,
}

/// 実行の設定 (GNU の `struct rm_options` と、main の `preserve_root`・`prompt_once`)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// `-f`: 存在しないファイルを無視する (`ignore_missing_files`)。
    pub ignore_missing: bool,
    pub interactive: Interactive,
    /// `--one-file-system`。
    pub one_file_system: bool,
    /// `-d`: 空のディレクトリを削除する。
    pub remove_empty_dirs: bool,
    /// `-r`・`-R`。
    pub recursive: bool,
    /// `--preserve-root` (既定) か。
    pub preserve_root: bool,
    /// `--preserve-root=all`。
    pub preserve_all_root: bool,
    /// `---presume-input-tty` が指定されたか (指定が無ければ標準入力が端末かで決める)。
    pub presume_tty: bool,
    /// `-v`。
    pub verbose: bool,
    /// `-I`・`--interactive=once`: 3 個より多いか再帰なら最初に一度だけ問い合わせる。
    pub prompt_once: bool,
    /// 対象のファイル (0 個もありうる。呼び出し側で `missing operand` を判定する)。
    pub files: Vec<&'static OsStr>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            ignore_missing: false,
            interactive: Interactive::Sometimes,
            one_file_system: false,
            remove_empty_dirs: false,
            recursive: false,
            preserve_root: true,
            preserve_all_root: false,
            presume_tty: false,
            verbose: false,
            prompt_once: false,
            files: Vec::new(),
        }
    }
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
    /// `Try 'rm --help' ...` を続けて表示するエラー。`hint` は getopt のエラー (GNU の
    /// `default:` の場合) で、`-` で始まるファイル名のヒント (`diagnose_leading_hyphen`) を
    /// 表示するか。
    Usage { error: UsageError, hint: bool },
    /// メッセージだけ表示して終了コード 1 で終わるエラー (GNU の `error (EXIT_FAILURE, ...)`)。
    Fatal(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Dir,
    Force,
    Interactive,
    InteractiveOnce,
    InteractiveWhen,
    Recursive,
    Verbose,
    OneFileSystem,
    NoPreserveRoot,
    PreserveRoot,
    PresumeInputTty,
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

/// GNU の短いオプションの文字列 `"dfirvIR"`。
const SHORT_OPTS: [ShortOpt<Opt>; 7] = [
    short(b'd', Opt::Dir),
    short(b'f', Opt::Force),
    short(b'i', Opt::Interactive),
    short(b'r', Opt::Recursive),
    short(b'v', Opt::Verbose),
    short(b'I', Opt::InteractiveOnce),
    short(b'R', Opt::Recursive),
];

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `long_opts` と同じ順序 (省略形が複数に一致したときの候補の順に効く)。
const LONG_OPTS: [LongOpt<Opt>; 11] = [
    long("force", HasArg::No, Opt::Force),
    long("interactive", HasArg::Optional, Opt::InteractiveWhen),
    long("one-file-system", HasArg::No, Opt::OneFileSystem),
    long("no-preserve-root", HasArg::No, Opt::NoPreserveRoot),
    long("preserve-root", HasArg::Optional, Opt::PreserveRoot),
    // 試験専用で、ヘルプには載せない (GNU と同じ)
    long("-presume-input-tty", HasArg::No, Opt::PresumeInputTty),
    long("recursive", HasArg::No, Opt::Recursive),
    long("dir", HasArg::No, Opt::Dir),
    long("verbose", HasArg::No, Opt::Verbose),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// `--interactive=WHEN` の候補 (GNU の `interactive_args`)。
const INTERACTIVE_ARGS: &[(&str, When)] = &[
    ("never", When::Never),
    ("no", When::Never),
    ("none", When::Never),
    ("once", When::Once),
    ("always", When::Always),
    ("yes", When::Always),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum When {
    Never,
    Once,
    Always,
}

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱う。
/// `utf8` はエラーメッセージの引用符を UTF-8 の形にするか。オペランドが無い場合の判定
/// (`-f` なら成功、そうでなければ `missing operand`) は呼び出し側で行う。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ParseError>
where
    I: IntoIterator<Item = &'static OsStr>,
{
    let args = args.into_iter();
    // オペランドの数は高々引数の数 (伸長のたびの再確保と触るページを減らす)
    let mut o = Options {
        files: Vec::with_capacity(args.size_hint().0),
        ..Options::default()
    };
    let mut parser = Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct);
    while let Some(arg) = parser.next() {
        let arg = arg.map_err(|error| ParseError::Usage { error, hint: true })?;
        match arg {
            Arg::Operand(s) => o.files.push(s),
            Arg::Opt(Opt::Dir, _) => o.remove_empty_dirs = true,
            Arg::Opt(Opt::Force, _) => {
                o.interactive = Interactive::Never;
                o.ignore_missing = true;
                o.prompt_once = false;
            }
            Arg::Opt(Opt::Interactive, _) => set_when(&mut o, When::Always),
            Arg::Opt(Opt::InteractiveOnce, _) => set_when(&mut o, When::Once),
            Arg::Opt(Opt::InteractiveWhen, value) => {
                let when = match value {
                    Some(v) => {
                        xargmatch("--interactive", &osstr::to_bytes(v), INTERACTIVE_ARGS, utf8)
                            .map_err(|error| ParseError::Usage { error, hint: false })?
                    }
                    None => When::Always,
                };
                set_when(&mut o, when);
            }
            Arg::Opt(Opt::Recursive, _) => o.recursive = true,
            Arg::Opt(Opt::Verbose, _) => o.verbose = true,
            Arg::Opt(Opt::OneFileSystem, _) => o.one_file_system = true,
            Arg::Opt(Opt::NoPreserveRoot, _) => {
                if parser
                    .current_arg()
                    .is_none_or(|a| a != "--no-preserve-root")
                {
                    return Err(ParseError::Fatal(
                        "you may not abbreviate the --no-preserve-root option".to_owned(),
                    ));
                }
                o.preserve_root = false;
            }
            Arg::Opt(Opt::PreserveRoot, value) => {
                if let Some(v) = value {
                    let v = osstr::to_bytes(v);
                    if *v != *b"all" {
                        return Err(ParseError::Fatal(format!(
                            "unrecognized --preserve-root argument: {}",
                            shell_quote(&v, Style::Always, utf8)
                        )));
                    }
                    o.preserve_all_root = true;
                }
                o.preserve_root = true;
            }
            Arg::Opt(Opt::PresumeInputTty, _) => o.presume_tty = true,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    Ok(Command::Run(o))
}

/// `-i`・`-I`・`--interactive=WHEN` の設定 (`never` は `ignore_missing` を変えない)。
fn set_when(o: &mut Options, when: When) {
    match when {
        When::Never => {
            o.interactive = Interactive::Never;
            o.prompt_once = false;
        }
        When::Once => {
            o.interactive = Interactive::Sometimes;
            o.ignore_missing = false;
            o.prompt_once = true;
        }
        When::Always => {
            o.interactive = Interactive::Always;
            o.ignore_missing = false;
            o.prompt_once = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&'static str]) -> Result<Command, ParseError> {
        parse(args.iter().copied().map(OsStr::new), false, false)
    }

    fn opts(args: &[&'static str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("{other:?}"),
        }
    }

    fn usage(msg: &str, hint: bool) -> Result<Command, ParseError> {
        Err(ParseError::Usage {
            error: UsageError(msg.into()),
            hint,
        })
    }

    #[test]
    fn defaults() {
        let o = opts(&["a", "b"]);
        assert_eq!(o.files, ["a", "b"]);
        assert_eq!(
            o,
            Options {
                files: o.files.clone(),
                ..Options::default()
            }
        );
        assert!(o.preserve_root);
        assert_eq!(o.interactive, Interactive::Sometimes);
    }

    #[test]
    fn force_and_interactive_order() {
        let o = opts(&["-f"]);
        assert!(o.ignore_missing && o.interactive == Interactive::Never);
        let o = opts(&["-fi", "x"]);
        assert!(!o.ignore_missing && o.interactive == Interactive::Always);
        let o = opts(&["-if", "x"]);
        assert!(o.ignore_missing && o.interactive == Interactive::Never);
        let o = opts(&["-fI", "x"]);
        assert!(!o.ignore_missing && o.prompt_once);
        assert_eq!(o.interactive, Interactive::Sometimes);
        let o = opts(&["-If", "x"]);
        assert!(!o.prompt_once);
        // never は -f の ignore_missing を残す
        let o = opts(&["-f", "--interactive=never", "x"]);
        assert!(o.ignore_missing && o.interactive == Interactive::Never);
        let o = opts(&["-f", "--interactive", "x"]);
        assert!(!o.ignore_missing && o.interactive == Interactive::Always);
        assert_eq!(o.files, ["x"]);
        let o = opts(&["--interactive=o", "x"]);
        assert!(o.prompt_once);
        let o = opts(&["--inter=yes", "x"]);
        assert_eq!(o.interactive, Interactive::Always);
    }

    #[test]
    fn other_options() {
        let o = opts(&["-rRdv", "--one-file-system", "---presume-input-tty", "x"]);
        assert!(o.recursive && o.remove_empty_dirs && o.verbose && o.one_file_system);
        assert!(o.presume_tty);
        assert!(opts(&["--recursive", "--dir", "x"]).recursive);
        assert!(opts(&["---p", "x"]).presume_tty);
        let o = opts(&["--no-preserve-root", "x"]);
        assert!(!o.preserve_root);
        let o = opts(&["--no-preserve-root", "--preserve-root=all", "x"]);
        assert!(o.preserve_root && o.preserve_all_root);
        let o = opts(&["--preserve-root=all", "--no-preserve-root", "x"]);
        assert!(!o.preserve_root && o.preserve_all_root);
        let o = opts(&["--pres", "x"]);
        assert!(o.preserve_root && !o.preserve_all_root);
        // 省略可能な引数は次の要素から取らない
        assert_eq!(opts(&["--preserve-root", "all"]).files, ["all"]);
    }

    #[test]
    fn errors() {
        assert_eq!(
            run(&["--no-preserve", "x"]),
            Err(ParseError::Fatal(
                "you may not abbreviate the --no-preserve-root option".into()
            ))
        );
        assert_eq!(
            run(&["--preserve-root=al"]),
            Err(ParseError::Fatal(
                "unrecognized --preserve-root argument: 'al'".into()
            ))
        );
        assert_eq!(
            run(&["--preserve-root="]),
            Err(ParseError::Fatal(
                "unrecognized --preserve-root argument: ''".into()
            ))
        );
        assert_eq!(run(&["-x"]), usage("invalid option -- 'x'", true));
        assert_eq!(
            run(&["--interactive=x"]),
            usage(
                "invalid argument 'x' for '--interactive'\n\
                 Valid arguments are:\n  - 'never', 'no', 'none'\n  - 'once'\n  - 'always', 'yes'",
                false
            )
        );
        assert_eq!(
            run(&["--interactive=n"]),
            Ok(Command::Run(Options {
                interactive: Interactive::Never,
                ..Options::default()
            }))
        );
        assert_eq!(run(&["--help", "-x"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
        assert_eq!(
            run(&["--force=1"]),
            usage("option '--force' doesn't allow an argument", true)
        );
    }

    #[test]
    fn posixly_correct() {
        match parse(["a", "-r"].map(OsStr::new), true, false) {
            Ok(Command::Run(o)) => {
                assert_eq!(o.files, ["a", "-r"]);
                assert!(!o.recursive);
            }
            other => panic!("{other:?}"),
        }
    }
}
