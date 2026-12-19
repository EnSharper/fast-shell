//! コマンドライン引数の解析 (GNU coreutils 9.4 の mv.c の `main` と同じ解釈)。
//!
//! 短いオプションは GNU の `"bfint:uvS:TZ"`。`--backup`・`--update` は省略可能な引数を取り、
//! 短いオプション (`-b`・`-u`) は引数を取らない。GNU の `getopt_long` と同じく先頭から順に処理し、
//! `--help`・`--version`・エラー (`--update` の不正な値を含む) は現れた時点で結果が決まる。

use std::ffi::OsStr;

use cp::options::{CpOptions, Interactive};
use fsh_common::argmatch::xargmatch;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// `mv` の実行の設定 (GNU の mv.c の `main` の局所変数)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// コピー (移動) の設定 (`struct cp_options`)。`backup_type` は [`crate::run`] で決める。
    pub x: CpOptions,
    /// `-b`・`--backup`・`-S` (`make_backups`)。
    pub make_backups: bool,
    /// `--backup=CONTROL` の値 (`version_control_string`)。
    pub version_control: Option<&'static OsStr>,
    /// `-S SUFFIX` (`backup_suffix`)。
    pub backup_suffix: Option<&'static OsStr>,
    /// `-t DIR` (`target_directory`)。
    pub target_directory: Option<&'static OsStr>,
    /// `-T` (`no_target_directory`)。
    pub no_target_directory: bool,
    /// `--strip-trailing-slashes` (`remove_trailing_slashes`)。
    pub remove_trailing_slashes: bool,
    /// オペランド。
    pub files: Vec<&'static OsStr>,
}

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run(Box<Options>),
    Help,
    Version,
}

/// 引数のエラー。
#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    /// `Try 'mv --help' ...` を続けて表示するエラー。
    Usage(UsageError),
    /// メッセージだけ表示して終了コード 1 で終わるエラー (GNU の `error (EXIT_FAILURE, ...)`)。
    Fatal(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Backup,
    BackupArg,
    Context,
    Debug,
    Force,
    Interactive,
    NoClobber,
    NoCopy,
    NoTargetDirectory,
    StripTrailingSlashes,
    Suffix,
    TargetDirectory,
    Update,
    UpdateArg,
    Verbose,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

/// GNU の短いオプションの文字列 `"bfint:uvS:TZ"`。
const SHORT_OPTS: [ShortOpt<Opt>; 10] = [
    short(b'b', HasArg::No, Opt::Backup),
    short(b'f', HasArg::No, Opt::Force),
    short(b'i', HasArg::No, Opt::Interactive),
    short(b'n', HasArg::No, Opt::NoClobber),
    short(b't', HasArg::Required, Opt::TargetDirectory),
    short(b'u', HasArg::No, Opt::Update),
    short(b'v', HasArg::No, Opt::Verbose),
    short(b'S', HasArg::Required, Opt::Suffix),
    short(b'T', HasArg::No, Opt::NoTargetDirectory),
    short(b'Z', HasArg::No, Opt::Context),
];

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `long_options` と同じ順序 (省略形が複数に一致したときの候補の順に効く)。
const LONG_OPTS: [LongOpt<Opt>; 15] = [
    long("backup", HasArg::Optional, Opt::BackupArg),
    long("context", HasArg::No, Opt::Context),
    long("debug", HasArg::No, Opt::Debug),
    long("force", HasArg::No, Opt::Force),
    long("interactive", HasArg::No, Opt::Interactive),
    long("no-clobber", HasArg::No, Opt::NoClobber),
    long("no-copy", HasArg::No, Opt::NoCopy),
    long("no-target-directory", HasArg::No, Opt::NoTargetDirectory),
    long(
        "strip-trailing-slashes",
        HasArg::No,
        Opt::StripTrailingSlashes,
    ),
    long("suffix", HasArg::Required, Opt::Suffix),
    long("target-directory", HasArg::Required, Opt::TargetDirectory),
    long("update", HasArg::Optional, Opt::UpdateArg),
    long("verbose", HasArg::No, Opt::Verbose),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UpdateType {
    All,
    None,
    Older,
}

const UPDATE_ARGS: &[(&str, UpdateType)] = &[
    ("all", UpdateType::All),
    ("none", UpdateType::None),
    ("older", UpdateType::Older),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱う。
/// `base` は `cp_option_init` の結果。
pub fn parse<I>(
    args: I,
    posixly_correct: bool,
    base: CpOptions,
    utf8: bool,
) -> Result<Command, ParseError>
where
    I: IntoIterator<Item = &'static OsStr>,
{
    let args = args.into_iter();
    let mut o = Options {
        x: base,
        make_backups: false,
        version_control: None,
        backup_suffix: None,
        target_directory: None,
        no_target_directory: false,
        remove_trailing_slashes: false,
        // オペランドの数は高々引数の数 (伸長のたびの再確保と触るページを減らす)
        files: Vec::with_capacity(args.size_hint().0),
    };
    let usage = ParseError::Usage;
    let x = &mut o.x;
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let arg = arg.map_err(usage)?;
        match arg {
            Arg::Operand(s) => o.files.push(s),
            Arg::Opt(Opt::Backup, _) => o.make_backups = true,
            Arg::Opt(Opt::BackupArg, v) => {
                o.make_backups = true;
                if v.is_some() {
                    o.version_control = v;
                }
            }
            Arg::Opt(Opt::Force, _) => x.interactive = Interactive::AlwaysYes,
            Arg::Opt(Opt::Interactive, _) => x.interactive = Interactive::AskUser,
            Arg::Opt(Opt::NoClobber, _) => x.interactive = Interactive::AlwaysNo,
            Arg::Opt(Opt::Debug, _) => {
                x.debug = true;
                x.verbose = true;
            }
            Arg::Opt(Opt::NoCopy, _) => x.no_copy = true,
            Arg::Opt(Opt::StripTrailingSlashes, _) => o.remove_trailing_slashes = true,
            Arg::Opt(Opt::TargetDirectory, v) => {
                if o.target_directory.is_some() {
                    return Err(ParseError::Fatal(
                        "multiple target directories specified".to_owned(),
                    ));
                }
                o.target_directory = Some(v.unwrap_or_default());
            }
            Arg::Opt(Opt::NoTargetDirectory, _) => o.no_target_directory = true,
            Arg::Opt(Opt::Update, _) | Arg::Opt(Opt::UpdateArg, None) => x.update = true,
            Arg::Opt(Opt::UpdateArg, Some(v)) => {
                // -n が優先する (GNU は値を照合もしない)
                if x.interactive != Interactive::AlwaysNo {
                    let v = fsh_common::osstr::to_bytes(v);
                    match xargmatch("--update", &v, UPDATE_ARGS, utf8).map_err(usage)? {
                        UpdateType::All => {
                            x.update = false;
                            x.interactive = Interactive::Unspecified;
                        }
                        UpdateType::None => {
                            x.update = false;
                            x.interactive = Interactive::AlwaysSkip;
                        }
                        UpdateType::Older => {
                            x.update = true;
                            x.interactive = Interactive::Unspecified;
                        }
                    }
                }
            }
            Arg::Opt(Opt::Verbose, _) => x.verbose = true,
            Arg::Opt(Opt::Suffix, v) => {
                o.make_backups = true;
                o.backup_suffix = v;
            }
            // SELinux には対応しない (GNU の SELinux が無効な環境と同じく何もしない)
            Arg::Opt(Opt::Context, _) => {}
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    Ok(Command::Run(Box::new(o)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&'static str]) -> Result<Command, ParseError> {
        parse(
            args.iter().copied().map(OsStr::new),
            false,
            CpOptions::default_for(false),
            false,
        )
    }

    fn opts(args: &[&'static str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => *o,
            other => panic!("{args:?}: {other:?}"),
        }
    }

    #[test]
    fn interactive_last_wins() {
        assert_eq!(opts(&["-if"]).x.interactive, Interactive::AlwaysYes);
        assert_eq!(opts(&["-fi"]).x.interactive, Interactive::AskUser);
        assert_eq!(opts(&["-fn"]).x.interactive, Interactive::AlwaysNo);
        assert_eq!(opts(&["-ni"]).x.interactive, Interactive::AskUser);
    }

    #[test]
    fn update_and_no_clobber() {
        let o = opts(&["-n", "--update=all"]);
        assert_eq!(o.x.interactive, Interactive::AlwaysNo);
        // -n の後の不正な --update の値は照合しない
        let o = opts(&["-n", "--update=foo"]);
        assert_eq!(o.x.interactive, Interactive::AlwaysNo);
        let o = opts(&["--update=none"]);
        assert_eq!(o.x.interactive, Interactive::AlwaysSkip);
        assert!(!o.x.update);
        let o = opts(&["--update=none", "--update=o"]);
        assert_eq!(o.x.interactive, Interactive::Unspecified);
        assert!(o.x.update);
        assert!(opts(&["-u"]).x.update);
        assert!(opts(&["--update"]).x.update);
        assert_eq!(
            run(&["--update=x"]),
            Err(ParseError::Usage(UsageError(
                "invalid argument 'x' for '--update'\nValid arguments are:\n  - 'all'\n  - 'none'\n  - 'older'".into()
            )))
        );
    }

    #[test]
    fn backup_and_suffix() {
        let o = opts(&["--backup=t", "-b"]);
        assert!(o.make_backups);
        assert_eq!(o.version_control, Some(OsStr::new("t")));
        let o = opts(&["-S", ".x"]);
        assert!(o.make_backups);
        assert_eq!(o.backup_suffix, Some(OsStr::new(".x")));
    }

    #[test]
    fn misc() {
        assert!(opts(&["--no-copy"]).x.no_copy);
        let o = opts(&["--debug"]);
        assert!(o.x.debug && o.x.verbose);
        assert!(opts(&["--strip"]).remove_trailing_slashes);
        assert_eq!(
            run(&["-t", "d", "--target-directory=e"]),
            Err(ParseError::Fatal(
                "multiple target directories specified".into()
            ))
        );
        assert_eq!(run(&["a", "--help", "--foo"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
        assert!(matches!(run(&["--context=x"]), Err(ParseError::Usage(_))));
        assert!(matches!(run(&["--no"]), Err(ParseError::Usage(_))));
    }
}
