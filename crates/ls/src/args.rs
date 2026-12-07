//! コマンドライン引数と環境変数の解釈 (ls.c の `decode_switches` と `main` の前半)。
//!
//! GNU と同じく、オプションは前から順に処理し、不正なオプションや値はその場で終了する
//! (`--help`・`--version` もその場で処理する)。

use std::ffi::OsString;

use fsh_common::argmatch::{argmatch, invalid_message, xargmatch};
use fsh_common::getopt::{Arg, HasArg, LongOpt, OptionName, Parser, ShortOpt};
use fsh_common::human;
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;
use fsh_common::xstrtol::{self, xstrtoumax_base, Status};

use crate::glob::Glob;
use crate::{Mode, TimeType};
use fsh_common::quotearg::{QuotingStyle, QUOTING_STYLE_ARGS};

/// 表示の形式 (`enum format`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Long,
    OnePerLine,
    ManyPerLine,
    Horizontal,
    WithCommas,
}

/// 並べ方 (`enum sort_type`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortType {
    Name,
    Extension,
    Width,
    Size,
    Version,
    Time,
    None,
}

/// 種類を表す記号の付け方 (`enum indicator_style`)。順序に意味がある。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum IndicatorStyle {
    None,
    Slash,
    FileType,
    Classify,
}

/// シンボリックリンクのたどり方 (`enum Dereference_symlink`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deref {
    Undefined,
    Never,
    CommandLineArguments,
    CommandLineSymlinkToDir,
    Always,
}

/// 無視する項目 (`ignore_mode`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IgnoreMode {
    /// `.` で始まる名前と `--hide`・`-I` に一致する名前を無視する。
    Default,
    /// `.`・`..` と `-I` に一致する名前を無視する (`-A`)。
    DotAndDotDot,
    /// `-I` に一致する名前だけを無視する (`-a`)。
    Minimal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum When {
    Always,
    Never,
    IfTty,
}

const WHEN_ARGS: &[(&str, When)] = &[
    ("always", When::Always),
    ("yes", When::Always),
    ("force", When::Always),
    ("never", When::Never),
    ("no", When::Never),
    ("none", When::Never),
    ("auto", When::IfTty),
    ("tty", When::IfTty),
    ("if-tty", When::IfTty),
];

const FORMAT_ARGS: &[(&str, Format)] = &[
    ("verbose", Format::Long),
    ("long", Format::Long),
    ("commas", Format::WithCommas),
    ("horizontal", Format::Horizontal),
    ("across", Format::Horizontal),
    ("vertical", Format::ManyPerLine),
    ("single-column", Format::OnePerLine),
];

const SORT_ARGS: &[(&str, SortType)] = &[
    ("none", SortType::None),
    ("time", SortType::Time),
    ("size", SortType::Size),
    ("extension", SortType::Extension),
    ("version", SortType::Version),
    ("width", SortType::Width),
];

const TIME_ARGS: &[(&str, TimeType)] = &[
    ("atime", TimeType::Atime),
    ("access", TimeType::Atime),
    ("use", TimeType::Atime),
    ("ctime", TimeType::Ctime),
    ("status", TimeType::Ctime),
    ("mtime", TimeType::Mtime),
    ("modification", TimeType::Mtime),
    ("birth", TimeType::Btime),
    ("creation", TimeType::Btime),
];

const INDICATOR_STYLE_ARGS: &[(&str, IndicatorStyle)] = &[
    ("none", IndicatorStyle::None),
    ("slash", IndicatorStyle::Slash),
    ("file-type", IndicatorStyle::FileType),
    ("classify", IndicatorStyle::Classify),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimeStyle {
    FullIso,
    LongIso,
    Iso,
    Locale,
}

const TIME_STYLE_ARGS: &[(&str, TimeStyle)] = &[
    ("full-iso", TimeStyle::FullIso),
    ("long-iso", TimeStyle::LongIso),
    ("iso", TimeStyle::Iso),
    ("locale", TimeStyle::Locale),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    All,
    Escape,
    Ctime,
    Directory,
    Dired,
    FullTime,
    GroupDirectoriesFirst,
    HumanReadable,
    Inode,
    Kibibytes,
    NumericUidGid,
    NoGroup,
    HideControlChars,
    Reverse,
    Size,
    Width,
    AlmostAll,
    IgnoreBackups,
    Classify,
    FileType,
    Si,
    DerefCommandLine,
    DerefCommandLineSymlinkToDir,
    Hide,
    Ignore,
    IndicatorStyle,
    Dereference,
    Literal,
    QuoteName,
    QuotingStyle,
    Recursive,
    Format,
    ShowControlChars,
    Sort,
    Tabsize,
    Time,
    TimeStyle,
    Zero,
    Color,
    Hyperlink,
    BlockSize,
    Context,
    Author,
    Help,
    Version,
    Unsorted,
    NoSort,
    LongG,
    Long,
    Commas,
    LongO,
    Slash,
    SortTime,
    Atime,
    SortVersion,
    Horizontal,
    Columns,
    SortSize,
    SortExtension,
    One,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// `abcdfghiklmnopqrstuvw:xABCDFGHI:LNQRST:UXZ1`
const SHORT_OPTS: &[ShortOpt<Opt>] = &[
    short(b'a', HasArg::No, Opt::All),
    short(b'b', HasArg::No, Opt::Escape),
    short(b'c', HasArg::No, Opt::Ctime),
    short(b'd', HasArg::No, Opt::Directory),
    short(b'f', HasArg::No, Opt::Unsorted),
    short(b'g', HasArg::No, Opt::LongG),
    short(b'h', HasArg::No, Opt::HumanReadable),
    short(b'i', HasArg::No, Opt::Inode),
    short(b'k', HasArg::No, Opt::Kibibytes),
    short(b'l', HasArg::No, Opt::Long),
    short(b'm', HasArg::No, Opt::Commas),
    short(b'n', HasArg::No, Opt::NumericUidGid),
    short(b'o', HasArg::No, Opt::LongO),
    short(b'p', HasArg::No, Opt::Slash),
    short(b'q', HasArg::No, Opt::HideControlChars),
    short(b'r', HasArg::No, Opt::Reverse),
    short(b's', HasArg::No, Opt::Size),
    short(b't', HasArg::No, Opt::SortTime),
    short(b'u', HasArg::No, Opt::Atime),
    short(b'v', HasArg::No, Opt::SortVersion),
    short(b'w', HasArg::Required, Opt::Width),
    short(b'x', HasArg::No, Opt::Horizontal),
    short(b'A', HasArg::No, Opt::AlmostAll),
    short(b'B', HasArg::No, Opt::IgnoreBackups),
    short(b'C', HasArg::No, Opt::Columns),
    short(b'D', HasArg::No, Opt::Dired),
    short(b'F', HasArg::No, Opt::Classify),
    short(b'G', HasArg::No, Opt::NoGroup),
    short(b'H', HasArg::No, Opt::DerefCommandLine),
    short(b'I', HasArg::Required, Opt::Ignore),
    short(b'L', HasArg::No, Opt::Dereference),
    short(b'N', HasArg::No, Opt::Literal),
    short(b'Q', HasArg::No, Opt::QuoteName),
    short(b'R', HasArg::No, Opt::Recursive),
    short(b'S', HasArg::No, Opt::SortSize),
    short(b'T', HasArg::Required, Opt::Tabsize),
    short(b'U', HasArg::No, Opt::NoSort),
    short(b'X', HasArg::No, Opt::SortExtension),
    short(b'Z', HasArg::No, Opt::Context),
    short(b'1', HasArg::No, Opt::One),
];

const LONG_OPTS: &[LongOpt<Opt>] = &[
    long("all", HasArg::No, Opt::All),
    long("escape", HasArg::No, Opt::Escape),
    long("directory", HasArg::No, Opt::Directory),
    long("dired", HasArg::No, Opt::Dired),
    long("full-time", HasArg::No, Opt::FullTime),
    long(
        "group-directories-first",
        HasArg::No,
        Opt::GroupDirectoriesFirst,
    ),
    long("human-readable", HasArg::No, Opt::HumanReadable),
    long("inode", HasArg::No, Opt::Inode),
    long("kibibytes", HasArg::No, Opt::Kibibytes),
    long("numeric-uid-gid", HasArg::No, Opt::NumericUidGid),
    long("no-group", HasArg::No, Opt::NoGroup),
    long("hide-control-chars", HasArg::No, Opt::HideControlChars),
    long("reverse", HasArg::No, Opt::Reverse),
    long("size", HasArg::No, Opt::Size),
    long("width", HasArg::Required, Opt::Width),
    long("almost-all", HasArg::No, Opt::AlmostAll),
    long("ignore-backups", HasArg::No, Opt::IgnoreBackups),
    long("classify", HasArg::Optional, Opt::Classify),
    long("file-type", HasArg::No, Opt::FileType),
    long("si", HasArg::No, Opt::Si),
    long(
        "dereference-command-line",
        HasArg::No,
        Opt::DerefCommandLine,
    ),
    long(
        "dereference-command-line-symlink-to-dir",
        HasArg::No,
        Opt::DerefCommandLineSymlinkToDir,
    ),
    long("hide", HasArg::Required, Opt::Hide),
    long("ignore", HasArg::Required, Opt::Ignore),
    long("indicator-style", HasArg::Required, Opt::IndicatorStyle),
    long("dereference", HasArg::No, Opt::Dereference),
    long("literal", HasArg::No, Opt::Literal),
    long("quote-name", HasArg::No, Opt::QuoteName),
    long("quoting-style", HasArg::Required, Opt::QuotingStyle),
    long("recursive", HasArg::No, Opt::Recursive),
    long("format", HasArg::Required, Opt::Format),
    long("show-control-chars", HasArg::No, Opt::ShowControlChars),
    long("sort", HasArg::Required, Opt::Sort),
    long("tabsize", HasArg::Required, Opt::Tabsize),
    long("time", HasArg::Required, Opt::Time),
    long("time-style", HasArg::Required, Opt::TimeStyle),
    long("zero", HasArg::No, Opt::Zero),
    long("color", HasArg::Optional, Opt::Color),
    long("hyperlink", HasArg::Optional, Opt::Hyperlink),
    long("block-size", HasArg::Required, Opt::BlockSize),
    long("context", HasArg::No, Opt::Context),
    long("author", HasArg::No, Opt::Author),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 解釈に使う環境。
pub struct Env<'a> {
    pub mode: Mode,
    pub posixly_correct: bool,
    pub utf8: bool,
    /// `hard_locale (LC_TIME)`。
    pub time_hard: bool,
    pub getenv: &'a dyn Fn(&str) -> Option<Vec<u8>>,
    /// 標準出力が端末か。
    pub isatty: &'a dyn Fn() -> bool,
    /// 標準出力の端末の幅 (`TIOCGWINSZ`)。
    pub terminal_width: &'a dyn Fn() -> Option<u64>,
}

/// 解釈した設定。
#[derive(Debug)]
pub struct Config {
    pub format: Format,
    pub time_type: TimeType,
    pub sort_type: SortType,
    pub sort_reverse: bool,
    pub print_owner: bool,
    pub print_author: bool,
    pub print_group: bool,
    pub numeric_ids: bool,
    pub print_block_size: bool,
    pub human_output_opts: u32,
    pub output_block_size: u64,
    pub file_human_output_opts: u32,
    pub file_output_block_size: u64,
    pub dired: bool,
    pub indicator_style: IndicatorStyle,
    pub print_with_color: bool,
    pub print_hyperlink: bool,
    pub dereference: Deref,
    pub recursive: bool,
    pub immediate_dirs: bool,
    pub directories_first: bool,
    pub ignore_mode: IgnoreMode,
    pub ignore_patterns: Vec<Glob>,
    pub hide_patterns: Vec<Glob>,
    pub qmark_funny_chars: bool,
    pub quoting_style: QuotingStyle,
    /// `filename_quoting_options` で引用の対象に加えた文字。
    pub filename_these_too: Vec<u8>,
    pub tabsize: u64,
    pub line_length: u64,
    pub print_scontext: bool,
    pub print_inode: bool,
    pub eolbyte: u8,
    pub align_variable_outer_quotes: bool,
    /// 古い (6 か月より前・未来の) 時刻と最近の時刻の書式。
    pub long_time_format: [Vec<u8>; 2],
    /// 月の名前を揃えた書式を使うか (`abformat_init` を呼ぶか。`posix-` の接頭辞を C ロケールで
    /// 無視した場合は呼ばない)。
    pub abformat: bool,
    pub files: Vec<OsString>,
}

/// 解釈の結果。
pub enum Command {
    Run(Box<Config>),
    Help,
    Version,
    /// メッセージ (`ls: ` の後ろ) を表示し、`Try 'ls --help'` を表示して終了コード `code` で終わる。
    Usage {
        message: Vec<u8>,
        code: u8,
    },
    /// メッセージを表示して終了コード 2 で終わる。
    Fatal(Vec<u8>),
}

/// 解釈の結果と、それまでに表示する警告 (`ls: ` の後ろ)。
pub struct Parsed {
    pub warnings: Vec<Vec<u8>>,
    pub command: Command,
}

/// `decode_line_length`。不正なら `None`、大きすぎる値は 0 (無制限)。
fn decode_line_length(spec: &[u8]) -> Option<u64> {
    let r = xstrtoumax_base(spec, 0, Some(""));
    match r.status {
        Status::Ok => Some(if r.value <= isize::MAX as u64 {
            r.value
        } else {
            0
        }),
        Status::Overflow => Some(0),
        _ => None,
    }
}

/// gnulib の `xnumtoumax (s, 0, 0, max, "", ...)`。失敗すれば表示する `errno` の文言。
fn xnumtoumax(s: &[u8], max: u64) -> Result<u64, Option<&'static str>> {
    let r = xstrtoumax_base(s, 0, Some(""));
    match r.status {
        Status::Ok if r.value <= max => Ok(r.value),
        Status::Ok if r.value > (i32::MAX / 2) as u64 => Err(Some(xstrtol::EOVERFLOW_MESSAGE)),
        Status::Ok => Err(Some(xstrtol::ERANGE_MESSAGE)),
        Status::Overflow => Err(Some(xstrtol::EOVERFLOW_MESSAGE)),
        _ => Err(None),
    }
}

fn usage(message: impl Into<Vec<u8>>, code: u8) -> Command {
    Command::Usage {
        message: message.into(),
        code,
    }
}

/// 引数を解釈する。
pub fn parse(args: impl IntoIterator<Item = OsString>, env: &Env) -> Parsed {
    let mut warnings = Vec::new();
    let command = parse_inner(args, env, &mut warnings);
    Parsed { warnings, command }
}

#[expect(
    clippy::too_many_lines,
    reason = "GNU の decode_switches の構造をそのまま移植している"
)]
fn parse_inner(
    args: impl IntoIterator<Item = OsString>,
    env: &Env,
    warnings: &mut Vec<Vec<u8>>,
) -> Command {
    let utf8 = env.utf8;
    let mut tty_cache: Option<bool> = None;
    let mut isatty = || *tty_cache.get_or_insert_with(|| (env.isatty)());
    // `--hide`・`--ignore`・`-B` のパターン (`FNM_PERIOD`)
    let glob = |p: &[u8]| Glob::new(p, true, utf8, env.posixly_correct);

    let mut time_style_option: Option<Vec<u8>> = None;
    let mut kibibytes_specified = false;
    let mut format_opt: Option<Format> = None;
    let mut hide_control_chars_opt: Option<bool> = None;
    let mut quoting_style_opt: Option<QuotingStyle> = None;
    let mut sort_opt: Option<SortType> = None;
    let mut tabsize_opt: Option<u64> = None;
    let mut width_opt: Option<u64> = None;

    let mut c = Config {
        format: Format::OnePerLine,
        time_type: TimeType::Mtime,
        sort_type: SortType::Name,
        sort_reverse: false,
        print_owner: true,
        print_author: false,
        print_group: true,
        numeric_ids: false,
        print_block_size: false,
        human_output_opts: 0,
        output_block_size: 0,
        file_human_output_opts: 0,
        file_output_block_size: 1,
        dired: false,
        indicator_style: IndicatorStyle::None,
        print_with_color: false,
        print_hyperlink: false,
        dereference: Deref::Undefined,
        recursive: false,
        immediate_dirs: false,
        directories_first: false,
        ignore_mode: IgnoreMode::Default,
        ignore_patterns: Vec::new(),
        hide_patterns: Vec::new(),
        qmark_funny_chars: false,
        quoting_style: QuotingStyle::Literal,
        filename_these_too: Vec::new(),
        tabsize: 8,
        line_length: 80,
        print_scontext: false,
        print_inode: false,
        eolbyte: b'\n',
        align_variable_outer_quotes: false,
        long_time_format: [b"%b %e  %Y".to_vec(), b"%b %e %H:%M".to_vec()],
        abformat: false,
        files: Vec::new(),
    };

    let mut parser = Parser::new(args, SHORT_OPTS, LONG_OPTS, env.posixly_correct);
    while let Some(arg) = parser.next() {
        let (opt, value) = match arg {
            Ok(Arg::Operand(f)) => {
                c.files.push(f);
                continue;
            }
            Ok(Arg::Opt(opt, value)) => (opt, value.map(|v| osstr::to_bytes(&v).into_owned())),
            Err(e) => return usage(e.0, 2),
        };
        let optional = value.clone();
        let value = value.unwrap_or_default();
        match opt {
            Opt::All => c.ignore_mode = IgnoreMode::Minimal,
            Opt::Escape => quoting_style_opt = Some(QuotingStyle::Escape),
            Opt::Ctime => c.time_type = TimeType::Ctime,
            Opt::Directory => c.immediate_dirs = true,
            Opt::Unsorted => {
                c.ignore_mode = IgnoreMode::Minimal;
                sort_opt = Some(SortType::None);
                if format_opt == Some(Format::Long) {
                    format_opt = None;
                }
                c.print_with_color = false;
                c.print_hyperlink = false;
                c.print_block_size = false;
            }
            Opt::FileType => c.indicator_style = IndicatorStyle::FileType,
            Opt::LongG => {
                format_opt = Some(Format::Long);
                c.print_owner = false;
            }
            Opt::HumanReadable => {
                c.human_output_opts = human::AUTOSCALE | human::SI | human::BASE_1024;
                c.file_human_output_opts = c.human_output_opts;
                c.output_block_size = 1;
                c.file_output_block_size = 1;
            }
            Opt::Inode => c.print_inode = true,
            Opt::Kibibytes => kibibytes_specified = true,
            Opt::Long => format_opt = Some(Format::Long),
            Opt::Commas => format_opt = Some(Format::WithCommas),
            Opt::NumericUidGid => {
                c.numeric_ids = true;
                format_opt = Some(Format::Long);
            }
            Opt::LongO => {
                format_opt = Some(Format::Long);
                c.print_group = false;
            }
            Opt::Slash => c.indicator_style = IndicatorStyle::Slash,
            Opt::HideControlChars => hide_control_chars_opt = Some(true),
            Opt::Reverse => c.sort_reverse = true,
            Opt::Size => c.print_block_size = true,
            Opt::SortTime => sort_opt = Some(SortType::Time),
            Opt::Atime => c.time_type = TimeType::Atime,
            Opt::SortVersion => sort_opt = Some(SortType::Version),
            Opt::Width => match decode_line_length(&value) {
                Some(w) => width_opt = Some(w),
                None => {
                    let mut m = b"invalid line width: ".to_vec();
                    m.extend_from_slice(locale_quote_bytes(&value, utf8).as_bytes());
                    return Command::Fatal(m);
                }
            },
            Opt::Horizontal => format_opt = Some(Format::Horizontal),
            Opt::AlmostAll => c.ignore_mode = IgnoreMode::DotAndDotDot,
            Opt::IgnoreBackups => {
                c.ignore_patterns.push(glob(b"*~"));
                c.ignore_patterns.push(glob(b".*~"));
            }
            Opt::Columns => format_opt = Some(Format::ManyPerLine),
            Opt::Dired => c.dired = true,
            Opt::Classify => {
                let w = match optional {
                    Some(v) => match xargmatch("--classify", &v, WHEN_ARGS, utf8) {
                        Ok(w) => w,
                        Err(e) => return usage(e.0, 1),
                    },
                    None => When::Always,
                };
                if w == When::Always || (w == When::IfTty && isatty()) {
                    c.indicator_style = IndicatorStyle::Classify;
                }
            }
            Opt::NoGroup => c.print_group = false,
            Opt::DerefCommandLine => c.dereference = Deref::CommandLineArguments,
            Opt::DerefCommandLineSymlinkToDir => c.dereference = Deref::CommandLineSymlinkToDir,
            Opt::Ignore => c.ignore_patterns.push(glob(until_nul(&value))),
            Opt::Dereference => c.dereference = Deref::Always,
            Opt::Literal => quoting_style_opt = Some(QuotingStyle::Literal),
            Opt::QuoteName => quoting_style_opt = Some(QuotingStyle::C),
            Opt::Recursive => c.recursive = true,
            Opt::SortSize => sort_opt = Some(SortType::Size),
            Opt::Tabsize => match xnumtoumax(&value, isize::MAX as u64) {
                Ok(v) => tabsize_opt = Some(v),
                Err(errno) => {
                    let mut m = b"invalid tab size: ".to_vec();
                    m.extend_from_slice(locale_quote_bytes(&value, utf8).as_bytes());
                    if let Some(errno) = errno {
                        m.extend_from_slice(b": ");
                        m.extend_from_slice(errno.as_bytes());
                    }
                    return Command::Fatal(m);
                }
            },
            Opt::NoSort => sort_opt = Some(SortType::None),
            Opt::SortExtension => sort_opt = Some(SortType::Extension),
            Opt::One => {
                if format_opt != Some(Format::Long) {
                    format_opt = Some(Format::OnePerLine);
                }
            }
            Opt::Author => c.print_author = true,
            Opt::Hide => c.hide_patterns.push(glob(until_nul(&value))),
            Opt::Sort => match xargmatch("--sort", &value, SORT_ARGS, utf8) {
                Ok(s) => sort_opt = Some(s),
                Err(e) => return usage(e.0, 1),
            },
            Opt::GroupDirectoriesFirst => c.directories_first = true,
            Opt::Time => match xargmatch("--time", &value, TIME_ARGS, utf8) {
                Ok(t) => c.time_type = t,
                Err(e) => return usage(e.0, 1),
            },
            Opt::Format => match xargmatch("--format", &value, FORMAT_ARGS, utf8) {
                Ok(f) => format_opt = Some(f),
                Err(e) => return usage(e.0, 1),
            },
            Opt::FullTime => {
                format_opt = Some(Format::Long);
                time_style_option = Some(b"full-iso".to_vec());
            }
            Opt::Color => {
                let w = match optional {
                    Some(v) => match xargmatch("--color", &v, WHEN_ARGS, utf8) {
                        Ok(w) => w,
                        Err(e) => return usage(e.0, 1),
                    },
                    None => When::Always,
                };
                c.print_with_color = w == When::Always || (w == When::IfTty && isatty());
            }
            Opt::Hyperlink => {
                let w = match optional {
                    Some(v) => match xargmatch("--hyperlink", &v, WHEN_ARGS, utf8) {
                        Ok(w) => w,
                        Err(e) => return usage(e.0, 1),
                    },
                    None => When::Always,
                };
                c.print_hyperlink = w == When::Always || (w == When::IfTty && isatty());
            }
            Opt::IndicatorStyle => {
                match xargmatch("--indicator-style", &value, INDICATOR_STYLE_ARGS, utf8) {
                    Ok(s) => c.indicator_style = s,
                    Err(e) => return usage(e.0, 1),
                }
            }
            Opt::QuotingStyle => {
                match xargmatch("--quoting-style", &value, QUOTING_STYLE_ARGS, utf8) {
                    Ok(s) => quoting_style_opt = Some(s),
                    Err(e) => return usage(e.0, 1),
                }
            }
            Opt::TimeStyle => time_style_option = Some(value),
            Opt::ShowControlChars => hide_control_chars_opt = Some(false),
            Opt::BlockSize => {
                let r = human::human_options(Some(&value), env.getenv, env.posixly_correct);
                if r.status != Status::Ok {
                    let name = parser
                        .last_option()
                        .unwrap_or(OptionName::Long("block-size"));
                    return Command::Fatal(xstrtol::fatal_message(r.status, name, &value));
                }
                c.human_output_opts = r.opts;
                c.output_block_size = r.block_size;
                c.file_human_output_opts = r.opts;
                c.file_output_block_size = r.block_size;
            }
            Opt::Si => {
                c.human_output_opts = human::AUTOSCALE | human::SI;
                c.file_human_output_opts = c.human_output_opts;
                c.output_block_size = 1;
                c.file_output_block_size = 1;
            }
            Opt::Context => c.print_scontext = true,
            Opt::Zero => {
                c.eolbyte = 0;
                hide_control_chars_opt = Some(false);
                if format_opt != Some(Format::Long) {
                    format_opt = Some(Format::OnePerLine);
                }
                c.print_with_color = false;
                quoting_style_opt = Some(QuotingStyle::Literal);
            }
            Opt::Help => return Command::Help,
            Opt::Version => return Command::Version,
        }
    }

    if c.output_block_size == 0 {
        let ls_block_size = (env.getenv)("LS_BLOCK_SIZE");
        let r = human::human_options(ls_block_size.as_deref(), env.getenv, env.posixly_correct);
        c.human_output_opts = r.opts;
        c.output_block_size = r.block_size;
        if ls_block_size.is_some() || (env.getenv)("BLOCK_SIZE").is_some() {
            c.file_human_output_opts = c.human_output_opts;
            c.file_output_block_size = c.output_block_size;
        }
        if kibibytes_specified {
            c.human_output_opts = 0;
            c.output_block_size = 1024;
        }
    }

    c.format = match format_opt {
        Some(f) => f,
        None => match env.mode {
            Mode::Ls => {
                if isatty() {
                    Format::ManyPerLine
                } else {
                    Format::OnePerLine
                }
            }
            Mode::Dir => Format::ManyPerLine,
            Mode::Vdir => Format::Long,
        },
    };

    let columnar = matches!(
        c.format,
        Format::ManyPerLine | Format::Horizontal | Format::WithCommas
    );
    let mut linelen = width_opt;
    if columnar || c.print_with_color {
        if linelen.is_none() && isatty() {
            linelen = (env.terminal_width)().map(|w| if w <= isize::MAX as u64 { w } else { 0 });
        }
        if linelen.is_none() {
            if let Some(p) = (env.getenv)("COLUMNS") {
                if !p.is_empty() {
                    linelen = decode_line_length(&p);
                    if linelen.is_none() {
                        let mut m =
                            b"ignoring invalid width in environment variable COLUMNS: ".to_vec();
                        m.extend_from_slice(locale_quote_bytes(&p, utf8).as_bytes());
                        warnings.push(m);
                    }
                }
            }
        }
    }
    c.line_length = linelen.unwrap_or(80);

    if columnar {
        match tabsize_opt {
            Some(t) => c.tabsize = t,
            None => {
                c.tabsize = 8;
                if let Some(p) = (env.getenv)("TABSIZE") {
                    let r = xstrtoumax_base(&p, 0, Some(""));
                    if r.status == Status::Ok && r.value <= usize::MAX as u64 {
                        c.tabsize = r.value;
                    } else {
                        let mut m =
                            b"ignoring invalid tab size in environment variable TABSIZE: ".to_vec();
                        m.extend_from_slice(locale_quote_bytes(&p, utf8).as_bytes());
                        warnings.push(m);
                    }
                }
            }
        }
    }

    c.qmark_funny_chars = match hide_control_chars_opt {
        Some(h) => h,
        None => env.mode == Mode::Ls && isatty(),
    };

    let mut qs = quoting_style_opt;
    if qs.is_none() {
        if let Some(q) = (env.getenv)("QUOTING_STYLE") {
            match argmatch(until_nul(&q), QUOTING_STYLE_ARGS) {
                Ok(s) => qs = Some(s),
                Err(_) => {
                    let mut m =
                        b"ignoring invalid value of environment variable QUOTING_STYLE: ".to_vec();
                    m.extend_from_slice(locale_quote_bytes(&q, utf8).as_bytes());
                    warnings.push(m);
                }
            }
        }
    }
    if qs.is_none() {
        qs = match env.mode {
            Mode::Ls => isatty().then_some(QuotingStyle::ShellEscape),
            _ => Some(QuotingStyle::Escape),
        };
    }
    // 指定が無ければ既定の方式 (gnulib の既定は literal)
    let qs = qs.unwrap_or(QuotingStyle::Literal);
    c.quoting_style = qs;
    c.align_variable_outer_quotes = (c.format == Format::Long
        || (matches!(c.format, Format::ManyPerLine | Format::Horizontal) && c.line_length != 0))
        && matches!(
            qs,
            QuotingStyle::Shell | QuotingStyle::ShellEscape | QuotingStyle::CMaybe
        );
    if qs == QuotingStyle::Escape {
        c.filename_these_too.push(b' ');
    }
    if c.indicator_style >= IndicatorStyle::FileType {
        let all = b"*=>@|";
        let skip = c.indicator_style as usize - IndicatorStyle::FileType as usize;
        c.filename_these_too.extend_from_slice(&all[skip..]);
    }

    c.dired &= c.format == Format::Long && !c.print_hyperlink;
    if c.eolbyte == 0 && c.dired {
        return Command::Fatal(b"--dired and --zero are incompatible".to_vec());
    }

    c.sort_type = match sort_opt {
        Some(s) => s,
        None if c.format != Format::Long
            && matches!(
                c.time_type,
                TimeType::Ctime | TimeType::Atime | TimeType::Btime
            ) =>
        {
            SortType::Time
        }
        None => SortType::Name,
    };

    if c.format == Format::Long {
        let style = time_style_option
            .or_else(|| (env.getenv)("TIME_STYLE"))
            .unwrap_or_else(|| b"locale".to_vec());
        let mut style: &[u8] = until_nul(&style);
        let mut keep_default = false;
        while let Some(rest) = style.strip_prefix(b"posix-") {
            if !env.time_hard {
                keep_default = true;
                break;
            }
            style = rest;
        }
        if !keep_default {
            c.abformat = true;
            if let Some(fmt) = style.strip_prefix(b"+") {
                match fmt.iter().position(|&b| b == b'\n') {
                    None => c.long_time_format = [fmt.to_vec(), fmt.to_vec()],
                    Some(nl) => {
                        if fmt[nl + 1..].contains(&b'\n') {
                            let mut m = b"invalid time style format ".to_vec();
                            m.extend_from_slice(locale_quote_bytes(fmt, utf8).as_bytes());
                            return Command::Fatal(m);
                        }
                        c.long_time_format = [fmt[..nl].to_vec(), fmt[nl + 1..].to_vec()];
                    }
                }
            } else {
                match argmatch(style, TIME_STYLE_ARGS) {
                    Ok(TimeStyle::FullIso) => {
                        let f = b"%Y-%m-%d %H:%M:%S.%N %z".to_vec();
                        c.long_time_format = [f.clone(), f];
                    }
                    Ok(TimeStyle::LongIso) => {
                        let f = b"%Y-%m-%d %H:%M".to_vec();
                        c.long_time_format = [f.clone(), f];
                    }
                    Ok(TimeStyle::Iso) => {
                        c.long_time_format = [b"%Y-%m-%d ".to_vec(), b"%m-%d %H:%M".to_vec()];
                    }
                    // 翻訳は無いため既定の書式のまま
                    Ok(TimeStyle::Locale) => {}
                    Err(e) => {
                        let mut m = invalid_message("time style", style, e, utf8).into_bytes();
                        m.extend_from_slice(b"\nValid arguments are:\n");
                        for (name, _) in TIME_STYLE_ARGS {
                            m.extend_from_slice(format!("  - [posix-]{name}\n").as_bytes());
                        }
                        m.extend_from_slice(
                            b"  - +FORMAT (e.g., +%H:%M) for a 'date'-style format",
                        );
                        return usage(m, 2);
                    }
                }
            }
        }
    }

    Command::Run(Box::new(c))
}

/// C の文字列として NUL より前。
fn until_nul(s: &[u8]) -> &[u8] {
    match s.iter().position(|&b| b == 0) {
        Some(n) => &s[..n],
        None => s,
    }
}
