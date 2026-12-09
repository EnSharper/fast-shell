//! コマンドライン引数の解析 (GNU coreutils 9.4 の ln.c と同じ解釈)。
//!
//! 短いオプションは GNU の `"bdfinrst:vFLPS:T"`。`--backup` だけが省略可能な引数を取り、`-b` は
//! 引数を取らない。GNU の `getopt_long` と同じく先頭から順に処理し、`--help`・`--version`・
//! エラーは現れた時点で結果が決まる。`-t DIR` は現れた時点でディレクトリかを調べる
//! (`ln -t nodir --help` は `failed to access`)。

use std::ffi::OsStr;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// 実行の設定 (GNU の ln.c の静的変数と main の局所変数)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// `-b`・`--backup`・`-S` (`make_backups`)。
    pub make_backups: bool,
    /// `--backup=CONTROL` の値 (`version_control_string`。空の値もそのまま持つ)。
    pub version_control: Option<&'static OsStr>,
    /// `-S SUFFIX` (`backup_suffix`)。
    pub backup_suffix: Option<&'static OsStr>,
    /// `-d`・`-F` (`hard_dir_link`)。
    pub hard_dir_link: bool,
    /// `-f` (`remove_existing_files`)。
    pub force: bool,
    /// `-i` (`interactive`)。
    pub interactive: bool,
    /// `-L`・`-P` (`logical`)。既定はプラットフォームの `link` の動作 (`LINK_FOLLOWS_SYMLINKS`)。
    pub logical: bool,
    /// `-n` の否定 (`dereference_dest_dir_symlinks`)。
    pub dereference_dest_dir_symlinks: bool,
    /// `-r` (`relative`)。
    pub relative: bool,
    /// `-s` (`symbolic_link`)。
    pub symbolic: bool,
    /// `-t DIR` (`target_directory`)。
    pub target_directory: Option<&'static OsStr>,
    /// `-T` (`no_target_directory`)。
    pub no_target_directory: bool,
    /// `-v` (`verbose`)。
    pub verbose: bool,
    /// オペランド。
    pub files: Vec<&'static OsStr>,
}

/// GNU の `LINK_FOLLOWS_SYMLINKS` (`link(2)` がシンボリックリンクを辿るか)。Linux では辿らない
/// (既定は `-P`)。macOS の `link(2)` は辿る (既定は `-L`)。Windows の `CreateHardLinkW` は辿らない。
pub const LINK_FOLLOWS_SYMLINKS: bool = cfg!(target_vendor = "apple");

impl Default for Options {
    fn default() -> Self {
        Options {
            make_backups: false,
            version_control: None,
            backup_suffix: None,
            hard_dir_link: false,
            force: false,
            interactive: false,
            logical: LINK_FOLLOWS_SYMLINKS,
            dereference_dest_dir_symlinks: true,
            relative: false,
            symbolic: false,
            target_directory: None,
            no_target_directory: false,
            verbose: false,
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
    /// `Try 'ln --help' ...` を続けて表示するエラー。
    Usage(UsageError),
    /// メッセージだけ表示して終了コード 1 で終わるエラー (GNU の `error (EXIT_FAILURE, ...)`)。
    Fatal(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Backup,
    BackupArg,
    Directory,
    Force,
    Interactive,
    NoDereference,
    Relative,
    Symbolic,
    TargetDirectory,
    Verbose,
    Logical,
    Physical,
    Suffix,
    NoTargetDirectory,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

/// GNU の短いオプションの文字列 `"bdfinrst:vFLPS:T"`。
const SHORT_OPTS: [ShortOpt<Opt>; 14] = [
    short(b'b', HasArg::No, Opt::Backup),
    short(b'd', HasArg::No, Opt::Directory),
    short(b'f', HasArg::No, Opt::Force),
    short(b'i', HasArg::No, Opt::Interactive),
    short(b'n', HasArg::No, Opt::NoDereference),
    short(b'r', HasArg::No, Opt::Relative),
    short(b's', HasArg::No, Opt::Symbolic),
    short(b't', HasArg::Required, Opt::TargetDirectory),
    short(b'v', HasArg::No, Opt::Verbose),
    short(b'F', HasArg::No, Opt::Directory),
    short(b'L', HasArg::No, Opt::Logical),
    short(b'P', HasArg::No, Opt::Physical),
    short(b'S', HasArg::Required, Opt::Suffix),
    short(b'T', HasArg::No, Opt::NoTargetDirectory),
];

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `long_options` と同じ順序 (省略形が複数に一致したときの候補の順に効く)。
const LONG_OPTS: [LongOpt<Opt>; 15] = [
    long("backup", HasArg::Optional, Opt::BackupArg),
    long("directory", HasArg::No, Opt::Directory),
    long("no-dereference", HasArg::No, Opt::NoDereference),
    long("no-target-directory", HasArg::No, Opt::NoTargetDirectory),
    long("force", HasArg::No, Opt::Force),
    long("interactive", HasArg::No, Opt::Interactive),
    long("suffix", HasArg::Required, Opt::Suffix),
    long("target-directory", HasArg::Required, Opt::TargetDirectory),
    long("logical", HasArg::No, Opt::Logical),
    long("physical", HasArg::No, Opt::Physical),
    long("relative", HasArg::No, Opt::Relative),
    long("symbolic", HasArg::No, Opt::Symbolic),
    long("verbose", HasArg::No, Opt::Verbose),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱う。
/// `check_target` は `-t DIR` の `DIR` を調べ、ディレクトリでなければ表示するエラーメッセージを
/// 返す (GNU の `stat` と `S_ISDIR` の検査)。
pub fn parse<I>(
    args: I,
    posixly_correct: bool,
    check_target: &mut dyn FnMut(&OsStr) -> Result<(), String>,
) -> Result<Command, ParseError>
where
    I: IntoIterator<Item = &'static OsStr>,
{
    let args = args.into_iter();
    // オペランドの数は高々引数の数 (伸長のたびの再確保と触るページを減らす)
    let mut o = Options {
        files: Vec::with_capacity(args.size_hint().0),
        ..Options::default()
    };
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let arg = arg.map_err(ParseError::Usage)?;
        match arg {
            Arg::Operand(s) => o.files.push(s),
            Arg::Opt(Opt::Backup, _) => o.make_backups = true,
            // `--backup[=CONTROL]` (`-b` は引数を取らない)
            Arg::Opt(Opt::BackupArg, value) => {
                o.make_backups = true;
                if value.is_some() {
                    o.version_control = value;
                }
            }
            Arg::Opt(Opt::Directory, _) => o.hard_dir_link = true,
            Arg::Opt(Opt::Force, _) => {
                o.force = true;
                o.interactive = false;
            }
            Arg::Opt(Opt::Interactive, _) => {
                o.force = false;
                o.interactive = true;
            }
            Arg::Opt(Opt::Logical, _) => o.logical = true,
            Arg::Opt(Opt::NoDereference, _) => o.dereference_dest_dir_symlinks = false,
            Arg::Opt(Opt::Physical, _) => o.logical = false,
            Arg::Opt(Opt::Relative, _) => o.relative = true,
            Arg::Opt(Opt::Symbolic, _) => o.symbolic = true,
            Arg::Opt(Opt::TargetDirectory, value) => {
                let dir = value.unwrap_or_default();
                if o.target_directory.is_some() {
                    return Err(ParseError::Fatal(
                        "multiple target directories specified".to_owned(),
                    ));
                }
                check_target(dir).map_err(ParseError::Fatal)?;
                o.target_directory = Some(dir);
            }
            Arg::Opt(Opt::NoTargetDirectory, _) => o.no_target_directory = true,
            Arg::Opt(Opt::Verbose, _) => o.verbose = true,
            Arg::Opt(Opt::Suffix, value) => {
                o.make_backups = true;
                o.backup_suffix = value;
            }
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    Ok(Command::Run(o))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&'static str]) -> Result<Command, ParseError> {
        let mut check = |d: &OsStr| {
            if d == "nodir" {
                Err("target 'nodir' is not a directory".to_owned())
            } else {
                Ok(())
            }
        };
        parse(args.iter().copied().map(OsStr::new), false, &mut check)
    }

    fn opts(args: &[&'static str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("{args:?}: {other:?}"),
        }
    }

    #[test]
    fn flags() {
        let o = opts(&["-sfv", "a", "b"]);
        assert!(o.symbolic && o.force && o.verbose && !o.interactive);
        assert_eq!(o.files, ["a", "b"]);
        let o = opts(&["-fi", "a"]);
        assert!(!o.force && o.interactive);
        let o = opts(&["-if", "a"]);
        assert!(o.force && !o.interactive);
        assert!(opts(&["-L"]).logical);
        assert!(!opts(&["-LP"]).logical);
        assert!(opts(&["-PL"]).logical);
        assert!(!opts(&["-n"]).dereference_dest_dir_symlinks);
        assert!(opts(&["-d"]).hard_dir_link && opts(&["-F"]).hard_dir_link);
        assert!(opts(&["--dir"]).hard_dir_link);
        assert!(opts(&["-T"]).no_target_directory);
        assert!(opts(&["-r"]).relative);
    }

    #[test]
    fn backups() {
        let o = opts(&["-b"]);
        assert!(o.make_backups && o.version_control.is_none());
        let o = opts(&["--backup=t", "-b"]);
        assert_eq!(o.version_control, Some(OsStr::new("t")));
        let o = opts(&["--backup="]);
        assert_eq!(o.version_control, Some(OsStr::new("")));
        // `--backup x` の x はオペランド
        let o = opts(&["--backup", "x"]);
        assert!(o.version_control.is_none());
        assert_eq!(o.files, ["x"]);
        let o = opts(&["-S", ".bak"]);
        assert!(o.make_backups);
        assert_eq!(o.backup_suffix, Some(OsStr::new(".bak")));
        assert_eq!(
            run(&["-b=x"]),
            Err(ParseError::Usage(UsageError(
                "invalid option -- '='".into()
            )))
        );
    }

    #[test]
    fn target_directory() {
        let o = opts(&["-t", "d", "a"]);
        assert_eq!(o.target_directory, Some(OsStr::new("d")));
        assert_eq!(
            run(&["-t", "d", "--target-directory=e"]),
            Err(ParseError::Fatal(
                "multiple target directories specified".into()
            ))
        );
        // 調べるのは現れた時点 (後ろの --help より先)
        assert_eq!(
            run(&["-tnodir", "--help"]),
            Err(ParseError::Fatal(
                "target 'nodir' is not a directory".into()
            ))
        );
        assert_eq!(
            run(&["--foo", "-tnodir"]),
            Err(ParseError::Usage(UsageError(
                "unrecognized option '--foo'".into()
            )))
        );
    }

    #[test]
    fn help_and_version() {
        assert_eq!(run(&["a", "--help", "--foo"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
        assert_eq!(
            run(&["--ver"]),
            Err(ParseError::Usage(UsageError(
                "option '--ver' is ambiguous; possibilities: '--verbose' '--version'".into()
            )))
        );
    }
}
