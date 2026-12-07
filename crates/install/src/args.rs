//! コマンドライン引数の解析 (GNU coreutils 9.4 の install.c の `main` と同じ解釈)。
//!
//! 短いオプションは GNU の `"bcCsDdg:m:o:pt:TvS:Z"`。`--backup`・`--context` は省略可能な引数を
//! 取り、短いオプション (`-b`・`-Z`) は引数を取らない。GNU の `getopt_long` と同じく先頭から
//! 順に処理し、`--help`・`--version`・エラーは現れた時点で結果が決まる (それより前の
//! `--preserve-context` 等の警告は表示される)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// `install` の実行の設定 (GNU の install.c の `main` の局所変数と静的変数)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// `-b`・`--backup`・`-S` (`make_backups`)。
    pub make_backups: bool,
    /// `--backup=CONTROL` の値 (`version_control_string`)。
    pub version_control: Option<OsString>,
    /// `-S SUFFIX` (`backup_suffix`)。
    pub backup_suffix: Option<OsString>,
    /// `-C` (`copy_only_if_needed`)。
    pub compare: bool,
    /// `-s` (`strip_files`)。
    pub strip: bool,
    /// `--strip-program` (`strip_program`。指定されたら `strip_program_specified`)。
    pub strip_program: Option<OsString>,
    /// `--debug`。
    pub debug: bool,
    /// `-d` (`dir_arg`)。
    pub dir_arg: bool,
    /// `-D` (`mkdir_and_install`)。
    pub mkdir_and_install: bool,
    /// `-v`。
    pub verbose: bool,
    /// `-g` (`group_name`)。
    pub group: Option<OsString>,
    /// `-m` (`specified_mode`)。
    pub mode: Option<OsString>,
    /// `-o` (`owner_name`)。
    pub owner: Option<OsString>,
    /// `-p` (`preserve_timestamps`)。
    pub preserve_timestamps: bool,
    /// `-t` (`target_directory`)。
    pub target_directory: Option<OsString>,
    /// `-T` (`no_target_directory`)。
    pub no_target_directory: bool,
    /// オペランド。
    pub files: Vec<OsString>,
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
    /// `Try 'install --help' ...` を続けて表示するエラー。
    Usage(UsageError),
    /// メッセージだけ表示して終了コード 1 で終わるエラー (GNU の `error (EXIT_FAILURE, ...)`)。
    Fatal(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Backup,
    BackupArg,
    Ignored,
    Compare,
    Strip,
    Mkdir,
    Directory,
    Group,
    Mode,
    Owner,
    PreserveTimestamps,
    TargetDirectory,
    NoTargetDirectory,
    Verbose,
    Suffix,
    Context,
    Debug,
    PreserveContext,
    StripProgram,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

/// GNU の短いオプションの文字列 `"bcCsDdg:m:o:pt:TvS:Z"`。
const SHORT_OPTS: [ShortOpt<Opt>; 15] = [
    short(b'b', HasArg::No, Opt::Backup),
    short(b'c', HasArg::No, Opt::Ignored),
    short(b'C', HasArg::No, Opt::Compare),
    short(b's', HasArg::No, Opt::Strip),
    short(b'D', HasArg::No, Opt::Mkdir),
    short(b'd', HasArg::No, Opt::Directory),
    short(b'g', HasArg::Required, Opt::Group),
    short(b'm', HasArg::Required, Opt::Mode),
    short(b'o', HasArg::Required, Opt::Owner),
    short(b'p', HasArg::No, Opt::PreserveTimestamps),
    short(b't', HasArg::Required, Opt::TargetDirectory),
    short(b'T', HasArg::No, Opt::NoTargetDirectory),
    short(b'v', HasArg::No, Opt::Verbose),
    short(b'S', HasArg::Required, Opt::Suffix),
    short(b'Z', HasArg::No, Opt::Context),
];

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `long_options` と同じ順序 (省略形が複数に一致したときの候補の順に効く)。
const LONG_OPTS: [LongOpt<Opt>; 18] = [
    long("backup", HasArg::Optional, Opt::BackupArg),
    long("compare", HasArg::No, Opt::Compare),
    long("context", HasArg::Optional, Opt::Context),
    long("debug", HasArg::No, Opt::Debug),
    long("directory", HasArg::No, Opt::Directory),
    long("group", HasArg::Required, Opt::Group),
    long("mode", HasArg::Required, Opt::Mode),
    long("no-target-directory", HasArg::No, Opt::NoTargetDirectory),
    long("owner", HasArg::Required, Opt::Owner),
    long("preserve-timestamps", HasArg::No, Opt::PreserveTimestamps),
    long("preserve-context", HasArg::No, Opt::PreserveContext),
    long("strip", HasArg::No, Opt::Strip),
    long("strip-program", HasArg::Required, Opt::StripProgram),
    long("suffix", HasArg::Required, Opt::Suffix),
    long("target-directory", HasArg::Required, Opt::TargetDirectory),
    long("verbose", HasArg::No, Opt::Verbose),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数を解析する。`warn` は解析の途中で表示する警告 (GNU の `error (0, 0, ...)`) を受け取る。
pub fn parse<I>(
    args: I,
    posixly_correct: bool,
    mut warn: impl FnMut(&str),
) -> Result<Command, ParseError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut o = Options::default();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg.map_err(ParseError::Usage)? {
            Arg::Operand(s) => o.files.push(s),
            Arg::Opt(Opt::Backup, _) => o.make_backups = true,
            Arg::Opt(Opt::BackupArg, v) => {
                o.make_backups = true;
                if v.is_some() {
                    o.version_control = v;
                }
            }
            Arg::Opt(Opt::Ignored, _) => {}
            Arg::Opt(Opt::Compare, _) => o.compare = true,
            Arg::Opt(Opt::Strip, _) => o.strip = true,
            Arg::Opt(Opt::Debug, _) => {
                o.debug = true;
                o.verbose = true;
            }
            Arg::Opt(Opt::StripProgram, v) => o.strip_program = v,
            Arg::Opt(Opt::Directory, _) => o.dir_arg = true,
            Arg::Opt(Opt::Mkdir, _) => o.mkdir_and_install = true,
            Arg::Opt(Opt::Verbose, _) => o.verbose = true,
            Arg::Opt(Opt::Group, v) => o.group = v,
            Arg::Opt(Opt::Mode, v) => o.mode = v,
            Arg::Opt(Opt::Owner, v) => o.owner = v,
            Arg::Opt(Opt::PreserveTimestamps, _) => o.preserve_timestamps = true,
            Arg::Opt(Opt::Suffix, v) => {
                o.make_backups = true;
                o.backup_suffix = v;
            }
            Arg::Opt(Opt::TargetDirectory, v) => {
                if o.target_directory.is_some() {
                    return Err(ParseError::Fatal(
                        "multiple target directories specified".to_owned(),
                    ));
                }
                o.target_directory = v;
            }
            Arg::Opt(Opt::NoTargetDirectory, _) => o.no_target_directory = true,
            // SELinux には対応しない (GNU の SELinux が無効な環境と同じ)
            Arg::Opt(Opt::PreserveContext, _) => {
                warn("WARNING: ignoring --preserve-context; this kernel is not SELinux-enabled");
            }
            Arg::Opt(Opt::Context, None) => {}
            Arg::Opt(Opt::Context, Some(_)) => {
                warn("warning: ignoring --context; it requires an SELinux-enabled kernel");
            }
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    Ok(Command::Run(Box::new(o)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> (Result<Command, ParseError>, Vec<String>) {
        let mut warnings = Vec::new();
        let r = parse(args.iter().map(OsString::from), false, |w| {
            warnings.push(w.to_owned())
        });
        (r, warnings)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args).0 {
            Ok(Command::Run(o)) => *o,
            other => panic!("{args:?}: {other:?}"),
        }
    }

    #[test]
    fn short_options() {
        let o = opts(&["-bcCsDdpTv", "-g", "g", "-m644", "-o", "u", "-S.bak", "x"]);
        assert!(o.make_backups && o.compare && o.strip && o.mkdir_and_install && o.dir_arg);
        assert!(o.preserve_timestamps && o.no_target_directory && o.verbose);
        assert_eq!(o.group, Some("g".into()));
        assert_eq!(o.mode, Some("644".into()));
        assert_eq!(o.owner, Some("u".into()));
        assert_eq!(o.backup_suffix, Some(".bak".into()));
        assert_eq!(o.files, vec![OsString::from("x")]);
    }

    #[test]
    fn long_options() {
        let o = opts(&[
            "--backup=numbered",
            "--debug",
            "--strip-prog=true",
            "--tar=d",
            "a",
        ]);
        assert!(o.make_backups && o.debug && o.verbose);
        assert_eq!(o.version_control, Some("numbered".into()));
        assert_eq!(o.strip_program, Some("true".into()));
        assert_eq!(o.target_directory, Some("d".into()));
        // --backup に値が無ければ前の値を保つ
        let o = opts(&["--backup=t", "--backup", "a"]);
        assert_eq!(o.version_control, Some("t".into()));
    }

    #[test]
    fn errors_and_warnings() {
        assert_eq!(
            run(&["-t", "a", "-t", "b"]).0,
            Err(ParseError::Fatal(
                "multiple target directories specified".to_owned()
            ))
        );
        let (r, w) = run(&["--preserve-context", "--context=x", "-Z", "--help"]);
        assert_eq!(r.unwrap(), Command::Help);
        assert_eq!(w.len(), 2);
        assert!(matches!(run(&["--st"]).0, Err(ParseError::Usage(_))));
        assert!(matches!(run(&["-x"]).0, Err(ParseError::Usage(_))));
    }
}
