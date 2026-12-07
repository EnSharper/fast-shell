//! コマンドライン引数の解析 (GNU coreutils 9.4 の cp.c の `main` と同じ解釈)。
//!
//! 短いオプションは GNU の `"abdfHilLnprst:uvxPRS:TZ"`。`--backup`・`--preserve`・`--reflink`・
//! `--update`・`--context` は省略可能な引数を取り、短いオプション (`-b`・`-p`・`-u`・`-Z`) は
//! 引数を取らない。GNU の `getopt_long` と同じく先頭から順に処理し、`--help`・`--version`・
//! エラー (`--sparse` 等の不正な値を含む) は現れた時点で結果が決まる。

use std::ffi::OsString;

use fsh_common::argmatch::xargmatch;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

use crate::options::{CpOptions, Dereference, Interactive, ReflinkType, SparseType};

/// `cp` の実行の設定 (GNU の cp.c の `main` の局所変数と静的変数)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// コピーの設定 (`struct cp_options`)。`backup_type` は [`crate::run`] で決める。
    pub x: CpOptions,
    /// `-b`・`--backup`・`-S` (`make_backups`)。
    pub make_backups: bool,
    /// `--backup=CONTROL` の値 (`version_control_string`)。
    pub version_control: Option<OsString>,
    /// `-S SUFFIX` (`backup_suffix`)。
    pub backup_suffix: Option<OsString>,
    /// `--copy-contents` (`copy_contents`)。
    pub copy_contents: bool,
    /// `-t DIR` (`target_directory`)。
    pub target_directory: Option<OsString>,
    /// `-T` (`no_target_directory`)。
    pub no_target_directory: bool,
    /// `--parents` (`parents_option`)。
    pub parents: bool,
    /// `--strip-trailing-slashes` (`remove_trailing_slashes`)。
    pub remove_trailing_slashes: bool,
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
    /// `Try 'cp --help' ...` を続けて表示するエラー。
    Usage(UsageError),
    /// メッセージだけ表示して終了コード 1 で終わるエラー (GNU の `error (EXIT_FAILURE, ...)`)。
    Fatal(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Archive,
    AttributesOnly,
    Backup,
    BackupArg,
    CopyContents,
    Debug,
    NoDerefPreserveLinks,
    Force,
    DerefCommandLine,
    Interactive,
    Link,
    Dereference,
    NoClobber,
    NoDereference,
    NoPreserve,
    NoTargetDirectory,
    OneFileSystem,
    Parents,
    Preserve,
    PreserveArg,
    Recursive,
    RemoveDestination,
    Sparse,
    Reflink,
    StripTrailingSlashes,
    Suffix,
    SymbolicLink,
    TargetDirectory,
    Update,
    UpdateArg,
    Verbose,
    Context,
    ContextArg,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

/// GNU の短いオプションの文字列 `"abdfHilLnprst:uvxPRS:TZ"`。
const SHORT_OPTS: [ShortOpt<Opt>; 21] = [
    short(b'a', HasArg::No, Opt::Archive),
    short(b'b', HasArg::No, Opt::Backup),
    short(b'd', HasArg::No, Opt::NoDerefPreserveLinks),
    short(b'f', HasArg::No, Opt::Force),
    short(b'H', HasArg::No, Opt::DerefCommandLine),
    short(b'i', HasArg::No, Opt::Interactive),
    short(b'l', HasArg::No, Opt::Link),
    short(b'L', HasArg::No, Opt::Dereference),
    short(b'n', HasArg::No, Opt::NoClobber),
    short(b'p', HasArg::No, Opt::Preserve),
    short(b'r', HasArg::No, Opt::Recursive),
    short(b's', HasArg::No, Opt::SymbolicLink),
    short(b't', HasArg::Required, Opt::TargetDirectory),
    short(b'u', HasArg::No, Opt::Update),
    short(b'v', HasArg::No, Opt::Verbose),
    short(b'x', HasArg::No, Opt::OneFileSystem),
    short(b'P', HasArg::No, Opt::NoDereference),
    short(b'R', HasArg::No, Opt::Recursive),
    short(b'S', HasArg::Required, Opt::Suffix),
    short(b'T', HasArg::No, Opt::NoTargetDirectory),
    short(b'Z', HasArg::No, Opt::Context),
];

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `long_opts` と同じ順序 (省略形が複数に一致したときの候補の順に効く)。
const LONG_OPTS: [LongOpt<Opt>; 30] = [
    long("archive", HasArg::No, Opt::Archive),
    long("attributes-only", HasArg::No, Opt::AttributesOnly),
    long("backup", HasArg::Optional, Opt::BackupArg),
    long("copy-contents", HasArg::No, Opt::CopyContents),
    long("debug", HasArg::No, Opt::Debug),
    long("dereference", HasArg::No, Opt::Dereference),
    long("force", HasArg::No, Opt::Force),
    long("interactive", HasArg::No, Opt::Interactive),
    long("link", HasArg::No, Opt::Link),
    long("no-clobber", HasArg::No, Opt::NoClobber),
    long("no-dereference", HasArg::No, Opt::NoDereference),
    long("no-preserve", HasArg::Required, Opt::NoPreserve),
    long("no-target-directory", HasArg::No, Opt::NoTargetDirectory),
    long("one-file-system", HasArg::No, Opt::OneFileSystem),
    long("parents", HasArg::No, Opt::Parents),
    long("path", HasArg::No, Opt::Parents),
    long("preserve", HasArg::Optional, Opt::PreserveArg),
    long("recursive", HasArg::No, Opt::Recursive),
    long("remove-destination", HasArg::No, Opt::RemoveDestination),
    long("sparse", HasArg::Required, Opt::Sparse),
    long("reflink", HasArg::Optional, Opt::Reflink),
    long(
        "strip-trailing-slashes",
        HasArg::No,
        Opt::StripTrailingSlashes,
    ),
    long("suffix", HasArg::Required, Opt::Suffix),
    long("symbolic-link", HasArg::No, Opt::SymbolicLink),
    long("target-directory", HasArg::Required, Opt::TargetDirectory),
    long("update", HasArg::Optional, Opt::UpdateArg),
    long("verbose", HasArg::No, Opt::Verbose),
    long("context", HasArg::Optional, Opt::ContextArg),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

const SPARSE_ARGS: &[(&str, SparseType)] = &[
    ("never", SparseType::Never),
    ("auto", SparseType::Auto),
    ("always", SparseType::Always),
];

const REFLINK_ARGS: &[(&str, ReflinkType)] = &[
    ("auto", ReflinkType::Auto),
    ("always", ReflinkType::Always),
    ("never", ReflinkType::Never),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Attr {
    Mode,
    Timestamps,
    Ownership,
    Links,
    Context,
    Xattr,
    All,
}

const PRESERVE_ARGS: &[(&str, Attr)] = &[
    ("mode", Attr::Mode),
    ("timestamps", Attr::Timestamps),
    ("ownership", Attr::Ownership),
    ("links", Attr::Links),
    ("context", Attr::Context),
    ("xattr", Attr::Xattr),
    ("all", Attr::All),
];

fn bytes(s: &OsString) -> std::borrow::Cow<'_, [u8]> {
    fsh_common::osstr::to_bytes(s)
}

/// GNU の `decode_preserve_arg`: `,` で区切った属性の一覧を `on` にする・外す。
fn decode_preserve_arg(
    arg: &[u8],
    x: &mut CpOptions,
    on: bool,
    selinux_enabled: bool,
    utf8: bool,
) -> Result<(), UsageError> {
    let context = if on { "--preserve" } else { "--no-preserve" };
    for s in arg.split(|&b| b == b',') {
        match xargmatch(context, s, PRESERVE_ARGS, utf8)? {
            Attr::Mode => {
                x.preserve_mode = on;
                x.explicit_no_preserve_mode = !on;
            }
            Attr::Timestamps => x.preserve_timestamps = on,
            Attr::Ownership => x.preserve_ownership = on,
            Attr::Links => x.preserve_links = on,
            Attr::Context => {
                x.require_preserve_context = on;
                x.preserve_security_context = on;
            }
            Attr::Xattr => {
                x.preserve_xattr = on;
                x.require_preserve_xattr = on;
            }
            Attr::All => {
                x.preserve_mode = on;
                x.preserve_timestamps = on;
                x.preserve_ownership = on;
                x.preserve_links = on;
                x.explicit_no_preserve_mode = !on;
                if selinux_enabled {
                    x.preserve_security_context = on;
                }
                x.preserve_xattr = on;
            }
        }
    }
    Ok(())
}

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱い、
/// 作る先のぶら下がったシンボリックリンクを辿って書き込む (`open_dangling_dest_symlink`)。
/// `base` は `cp_option_init` の結果 (権限の判定などを含む)。
pub fn parse<I>(
    args: I,
    posixly_correct: bool,
    base: CpOptions,
    utf8: bool,
) -> Result<Command, ParseError>
where
    I: IntoIterator<Item = OsString>,
{
    // SELinux には対応しない (常に無効として扱う。README を参照)
    let selinux_enabled = false;
    let mut o = Options {
        x: base,
        make_backups: false,
        version_control: None,
        backup_suffix: None,
        copy_contents: false,
        target_directory: None,
        no_target_directory: false,
        parents: false,
        remove_trailing_slashes: false,
        files: Vec::new(),
    };
    let usage = ParseError::Usage;
    let x = &mut o.x;
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let arg = arg.map_err(usage)?;
        match arg {
            Arg::Operand(s) => o.files.push(s),
            Arg::Opt(Opt::Sparse, v) => {
                let v = v.unwrap_or_default();
                x.sparse_mode =
                    xargmatch("--sparse", &bytes(&v), SPARSE_ARGS, utf8).map_err(usage)?;
            }
            Arg::Opt(Opt::Reflink, v) => {
                x.reflink_mode = match v {
                    None => ReflinkType::Always,
                    Some(v) => {
                        xargmatch("--reflink", &bytes(&v), REFLINK_ARGS, utf8).map_err(usage)?
                    }
                };
            }
            Arg::Opt(Opt::Archive, _) => {
                x.dereference = Dereference::Never;
                x.preserve_links = true;
                x.preserve_ownership = true;
                x.preserve_mode = true;
                x.preserve_timestamps = true;
                x.require_preserve = true;
                if selinux_enabled {
                    x.preserve_security_context = true;
                }
                x.preserve_xattr = true;
                x.reduce_diagnostics = true;
                x.recursive = true;
            }
            Arg::Opt(Opt::Backup, _) => o.make_backups = true,
            Arg::Opt(Opt::BackupArg, v) => {
                o.make_backups = true;
                if v.is_some() {
                    o.version_control = v;
                }
            }
            Arg::Opt(Opt::AttributesOnly, _) => x.data_copy_required = false,
            Arg::Opt(Opt::Debug, _) => {
                x.debug = true;
                x.verbose = true;
            }
            Arg::Opt(Opt::CopyContents, _) => o.copy_contents = true,
            Arg::Opt(Opt::NoDerefPreserveLinks, _) => {
                x.preserve_links = true;
                x.dereference = Dereference::Never;
            }
            Arg::Opt(Opt::Force, _) => x.unlink_dest_after_failed_open = true,
            Arg::Opt(Opt::DerefCommandLine, _) => {
                x.dereference = Dereference::CommandLineArguments;
            }
            Arg::Opt(Opt::Interactive, _) => x.interactive = Interactive::AskUser,
            Arg::Opt(Opt::Link, _) => x.hard_link = true,
            Arg::Opt(Opt::Dereference, _) => x.dereference = Dereference::Always,
            Arg::Opt(Opt::NoClobber, _) => {
                // Debian・Ubuntu の coreutils 9.4 (cp-n.diff) と同じく、既存のファイルを黙って飛ばし
                // (`--update=none` と同じ)、現れるたびに警告する。GNU 9.4 の本来の動作
                // (`not replacing` と終了コード 1) とは異なる (README を参照)
                x.interactive = Interactive::AlwaysSkip;
                fsh_common::report_error(
                    "cp",
                    "warning: behavior of -n is non-portable and may change in future; \
                     use --update=none instead",
                );
            }
            Arg::Opt(Opt::NoDereference, _) => x.dereference = Dereference::Never,
            Arg::Opt(Opt::NoPreserve, v) => {
                let v = v.unwrap_or_default();
                decode_preserve_arg(&bytes(&v), x, false, selinux_enabled, utf8).map_err(usage)?;
            }
            Arg::Opt(Opt::PreserveArg, Some(v)) => {
                decode_preserve_arg(&bytes(&v), x, true, selinux_enabled, utf8).map_err(usage)?;
                x.require_preserve = true;
            }
            Arg::Opt(Opt::Preserve | Opt::PreserveArg, _) => {
                x.preserve_ownership = true;
                x.preserve_mode = true;
                x.preserve_timestamps = true;
                x.require_preserve = true;
            }
            Arg::Opt(Opt::Parents, _) => o.parents = true,
            Arg::Opt(Opt::Recursive, _) => x.recursive = true,
            Arg::Opt(Opt::RemoveDestination, _) => x.unlink_dest_before_opening = true,
            Arg::Opt(Opt::StripTrailingSlashes, _) => o.remove_trailing_slashes = true,
            Arg::Opt(Opt::SymbolicLink, _) => x.symbolic_link = true,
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
                    match xargmatch("--update", &bytes(&v), UPDATE_ARGS, utf8).map_err(usage)? {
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
            Arg::Opt(Opt::OneFileSystem, _) => x.one_file_system = true,
            Arg::Opt(Opt::Context, _) | Arg::Opt(Opt::ContextArg, None) => {}
            Arg::Opt(Opt::ContextArg, Some(_)) => {
                // SELinux が無効なら警告して無視する (GNU の `error (0, 0, ...)`。続ける)
                fsh_common::report_error(
                    "cp",
                    "warning: ignoring --context; it requires an SELinux-enabled kernel",
                );
            }
            Arg::Opt(Opt::Suffix, v) => {
                o.make_backups = true;
                o.backup_suffix = v;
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

    fn run(args: &[&str]) -> Result<Command, ParseError> {
        parse(
            args.iter().map(OsString::from),
            false,
            CpOptions::cp_default(false),
            false,
        )
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => *o,
            other => panic!("{args:?}: {other:?}"),
        }
    }

    #[test]
    fn archive_and_preserve() {
        let o = opts(&["-a", "x", "y"]);
        assert!(o.x.recursive && o.x.preserve_links && o.x.preserve_mode);
        assert!(o.x.reduce_diagnostics && o.x.preserve_xattr && !o.x.require_preserve_xattr);
        assert_eq!(o.x.dereference, Dereference::Never);
        let o = opts(&["--preserve=mode,xattr"]);
        assert!(o.x.preserve_mode && o.x.require_preserve_xattr && !o.x.preserve_ownership);
        let o = opts(&["-a", "--no-preserve=mode"]);
        assert!(!o.x.preserve_mode && o.x.explicit_no_preserve_mode);
        assert_eq!(
            run(&["--preserve=foo"]),
            Err(ParseError::Usage(UsageError(
                "invalid argument 'foo' for '--preserve'\nValid arguments are:\n  - 'mode'\n  - 'timestamps'\n  - 'ownership'\n  - 'links'\n  - 'context'\n  - 'xattr'\n  - 'all'".into()
            )))
        );
    }

    #[test]
    fn update_and_no_clobber() {
        let o = opts(&["-n", "a"]);
        assert_eq!(o.x.interactive, Interactive::AlwaysSkip);
        let o = opts(&["-n", "--update=all"]);
        assert_eq!(o.x.interactive, Interactive::Unspecified);
        assert!(matches!(
            run(&["-n", "--update=foo"]),
            Err(ParseError::Usage(_))
        ));
        let o = opts(&["--update=none"]);
        assert_eq!(o.x.interactive, Interactive::AlwaysSkip);
        assert!(!o.x.update);
        assert!(opts(&["-u"]).x.update);
        assert!(opts(&["--update"]).x.update);
    }

    #[test]
    fn reflink_and_sparse() {
        assert_eq!(opts(&["--reflink"]).x.reflink_mode, ReflinkType::Always);
        assert_eq!(opts(&["--reflink=n"]).x.reflink_mode, ReflinkType::Never);
        assert_eq!(opts(&["--sparse=al"]).x.sparse_mode, SparseType::Always);
        assert!(matches!(run(&["--sparse=a"]), Err(ParseError::Usage(_))));
    }

    #[test]
    fn target_directory() {
        assert_eq!(
            run(&["-t", "d", "--target-directory=e"]),
            Err(ParseError::Fatal(
                "multiple target directories specified".into()
            ))
        );
        assert_eq!(run(&["a", "--help", "--foo"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
    }
}
