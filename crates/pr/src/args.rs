//! コマンドライン引数の解析 (GNU coreutils 9.4 の pr.c の `main` と同じ解釈)。
//!
//! GNU の短いオプションの並びは `"-0123456789D:FJN:S::TW:abcde::fh:i::l:mn::o:rs::tvw:"`
//! で、先頭の `-` によりオペランドはオプションと同じ順に返る (`POSIXLY_CORRECT` の影響を
//! 受けない)。オペランドのうち `+FIRST[:LAST]` の形のものはページの範囲として扱う
//! (`--` より後ろは除く)。旧形式の段数 (`-3`) は数字ごとのオプションとして読み、連続した
//! 数字をつなげる。
//!
//! オプションを読んだ後の旧形式の `-s`・`-w` の読み替え (POSIX と GNU で意味が変わる組み合わせ)
//! も、GNU の `main` と同じ順に行う。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;
use fsh_common::xstrtol::{self, Status, EOVERFLOW_MESSAGE, ERANGE_MESSAGE};

/// 解析済みのオプション (GNU の大域変数に対応する)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// 印刷を始めるページ (`+FIRST`、`--pages`)。
    pub first_page_number: u64,
    /// 印刷を終えるページ (`+FIRST:LAST`)。
    pub last_page_number: u64,
    /// 段数 (`-COLUMN`、`--columns`)。
    pub columns: i32,
    pub explicit_columns: bool,
    /// `-a`
    pub print_across_flag: bool,
    pub storing_columns: bool,
    /// `-b` (説明に無い互換用のオプション)
    pub balance_columns: bool,
    /// `-c`
    pub use_cntrl_prefix: bool,
    /// `-d`
    pub double_space: bool,
    /// `-D` (指定が無ければ既定の書式。空の書式も指定として扱う)
    pub date_format: Vec<u8>,
    /// `-e`
    pub untabify_input: bool,
    pub input_tab_char: u8,
    pub chars_per_input_tab: i32,
    /// `-f`、`-F`
    pub use_form_feed: bool,
    /// `-h`
    pub custom_header: Option<Vec<u8>>,
    /// `-i`
    pub tabify_output: bool,
    pub output_tab_char: u8,
    pub chars_per_output_tab: i32,
    /// `-J`
    pub join_lines: bool,
    /// `-l`
    pub lines_per_page: i32,
    /// `-m`
    pub parallel_files: bool,
    /// `-n`
    pub numbered_lines: bool,
    pub number_separator: u8,
    pub chars_per_number: i32,
    /// `-N` を指定していなければ真 (読み飛ばしたページの行も数える)。
    pub skip_count: bool,
    pub start_line_num: i32,
    /// `-o`
    pub chars_per_margin: i32,
    /// `-r`
    pub ignore_failed_opens: bool,
    /// `-S` (または旧形式の `-s` の読み替え)
    pub use_col_separator: bool,
    pub col_sep_string: Vec<u8>,
    /// `-t`・`-T` で偽
    pub extremities: bool,
    /// `-t` で真、`-T` で偽
    pub keep_ff: bool,
    /// `-v`
    pub use_esc_sequence: bool,
    /// `-w`・`-W`
    pub chars_per_line: i32,
    pub truncate_lines: bool,
    /// ファイル (空なら標準入力)。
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
pub enum ArgError {
    /// 使い方の誤り (`Try 'pr --help' ...` を続けて表示する)。
    Usage(UsageError),
    /// メッセージだけを表示して終了する誤り (バイト列のまま表示する)。
    Fatal(Vec<u8>),
}

impl From<UsageError> for ArgError {
    fn from(e: UsageError) -> Self {
        ArgError::Usage(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Digit(u8),
    Pages,
    Columns,
    Across,
    Balance,
    ShowControl,
    DoubleSpace,
    DateFormat,
    ExpandTabs,
    FormFeed,
    Header,
    OutputTabs,
    JoinLines,
    Length,
    Merge,
    NumberLines,
    FirstLineNumber,
    Indent,
    NoFileWarnings,
    Separator,
    SepString,
    OmitHeader,
    OmitPagination,
    ShowNonprinting,
    Width,
    PageWidth,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

const SHORT_OPTS: [ShortOpt<Opt>; 34] = [
    short(b'0', HasArg::No, Opt::Digit(b'0')),
    short(b'1', HasArg::No, Opt::Digit(b'1')),
    short(b'2', HasArg::No, Opt::Digit(b'2')),
    short(b'3', HasArg::No, Opt::Digit(b'3')),
    short(b'4', HasArg::No, Opt::Digit(b'4')),
    short(b'5', HasArg::No, Opt::Digit(b'5')),
    short(b'6', HasArg::No, Opt::Digit(b'6')),
    short(b'7', HasArg::No, Opt::Digit(b'7')),
    short(b'8', HasArg::No, Opt::Digit(b'8')),
    short(b'9', HasArg::No, Opt::Digit(b'9')),
    short(b'D', HasArg::Required, Opt::DateFormat),
    short(b'F', HasArg::No, Opt::FormFeed),
    short(b'J', HasArg::No, Opt::JoinLines),
    short(b'N', HasArg::Required, Opt::FirstLineNumber),
    short(b'S', HasArg::Optional, Opt::SepString),
    short(b'T', HasArg::No, Opt::OmitPagination),
    short(b'W', HasArg::Required, Opt::PageWidth),
    short(b'a', HasArg::No, Opt::Across),
    short(b'b', HasArg::No, Opt::Balance),
    short(b'c', HasArg::No, Opt::ShowControl),
    short(b'd', HasArg::No, Opt::DoubleSpace),
    short(b'e', HasArg::Optional, Opt::ExpandTabs),
    short(b'f', HasArg::No, Opt::FormFeed),
    short(b'h', HasArg::Required, Opt::Header),
    short(b'i', HasArg::Optional, Opt::OutputTabs),
    short(b'l', HasArg::Required, Opt::Length),
    short(b'm', HasArg::No, Opt::Merge),
    short(b'n', HasArg::Optional, Opt::NumberLines),
    short(b'o', HasArg::Required, Opt::Indent),
    short(b'r', HasArg::No, Opt::NoFileWarnings),
    short(b's', HasArg::Optional, Opt::Separator),
    short(b't', HasArg::No, Opt::OmitHeader),
    short(b'v', HasArg::No, Opt::ShowNonprinting),
    short(b'w', HasArg::Required, Opt::Width),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 26] = [
    long("pages", HasArg::Required, Opt::Pages),
    long("columns", HasArg::Required, Opt::Columns),
    long("across", HasArg::No, Opt::Across),
    long("show-control-chars", HasArg::No, Opt::ShowControl),
    long("double-space", HasArg::No, Opt::DoubleSpace),
    long("date-format", HasArg::Required, Opt::DateFormat),
    long("expand-tabs", HasArg::Optional, Opt::ExpandTabs),
    long("form-feed", HasArg::No, Opt::FormFeed),
    long("header", HasArg::Required, Opt::Header),
    long("output-tabs", HasArg::Optional, Opt::OutputTabs),
    long("join-lines", HasArg::No, Opt::JoinLines),
    long("length", HasArg::Required, Opt::Length),
    long("merge", HasArg::No, Opt::Merge),
    long("number-lines", HasArg::Optional, Opt::NumberLines),
    long("first-line-number", HasArg::Required, Opt::FirstLineNumber),
    long("indent", HasArg::Required, Opt::Indent),
    long("no-file-warnings", HasArg::No, Opt::NoFileWarnings),
    long("separator", HasArg::Optional, Opt::Separator),
    long("sep-string", HasArg::Optional, Opt::SepString),
    long("omit-header", HasArg::No, Opt::OmitHeader),
    long("omit-pagination", HasArg::No, Opt::OmitPagination),
    long("show-nonprinting", HasArg::No, Opt::ShowNonprinting),
    long("width", HasArg::Required, Opt::Width),
    long("page-width", HasArg::Required, Opt::PageWidth),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

impl Default for Options {
    fn default() -> Self {
        Options {
            first_page_number: 0,
            last_page_number: u64::MAX,
            columns: 1,
            explicit_columns: false,
            print_across_flag: false,
            storing_columns: true,
            balance_columns: false,
            use_cntrl_prefix: false,
            double_space: false,
            date_format: Vec::new(),
            untabify_input: false,
            input_tab_char: b'\t',
            chars_per_input_tab: 8,
            use_form_feed: false,
            custom_header: None,
            tabify_output: false,
            output_tab_char: b'\t',
            chars_per_output_tab: 8,
            join_lines: false,
            lines_per_page: 66,
            parallel_files: false,
            numbered_lines: false,
            number_separator: b'\t',
            chars_per_number: 5,
            skip_count: true,
            start_line_num: 1,
            chars_per_margin: 0,
            ignore_failed_opens: false,
            use_col_separator: false,
            col_sep_string: Vec::new(),
            extremities: true,
            keep_ff: false,
            use_esc_sequence: false,
            chars_per_line: 72,
            truncate_lines: false,
            files: Vec::new(),
        }
    }
}

/// 環境に依存する設定。
#[derive(Clone, Copy, Debug, Default)]
pub struct Env {
    /// `POSIXLY_CORRECT` が設定されているか (既定の日付の書式が変わる)。
    pub posixly_correct: bool,
    /// `LC_TIME` が C/POSIX 以外のロケールか (gnulib の `hard_locale (LC_TIME)`)。
    pub hard_time_locale: bool,
    /// 引用符を ‘…’ にするか (UTF-8 ロケール)。
    pub utf8: bool,
}

/// 引数 (プログラム名を除く) を解析する。
pub fn parse<I>(args: I, env: Env) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let utf8 = env.utf8;
    let mut o = Options::default();
    let mut old_options = false;
    let mut old_w = false;
    let mut old_s = false;
    // 旧形式の段数 (`-12`) の数字。連続した数字だけをつなげる
    let mut column_count_string: Option<Vec<u8>> = None;
    let mut in_digits = false;
    // `-D` の書式 (空の書式も既定の書式にしない)
    let mut date_format: Option<Vec<u8>> = None;

    // 先頭が `-` の短いオプションの並びなので、`POSIXLY_CORRECT` でもオプションの後ろの
    // オプションを読む
    let mut parser = Parser::new(args, &SHORT_OPTS, &LONG_OPTS, false);
    while let Some(arg) = parser.next() {
        let (opt, value) = match arg? {
            Arg::Operand(name) => {
                if parser.after_double_dash() {
                    o.files.push(name);
                    continue;
                }
                in_digits = false;
                let bytes = osstr::to_bytes(&name);
                // `--pages` (と先に指定した `+FIRST`) が優先する
                let is_pages = o.first_page_number == 0
                    && bytes.first() == Some(&b'+')
                    && first_last_page(&mut o, PageOpt::Plus, &bytes[1..], utf8)?;
                if !is_pages {
                    o.files.push(name);
                }
                continue;
            }
            Arg::Opt(opt, value) => (opt, value),
        };
        let value = value.map(|v| osstr::to_bytes(&v).into_owned());
        if let Opt::Digit(d) = opt {
            let s = column_count_string.get_or_insert_with(Vec::new);
            if !in_digits {
                s.clear();
            }
            s.push(d);
            in_digits = true;
            continue;
        }
        in_digits = false;
        let value_ref = value.as_deref().unwrap_or_default();
        match opt {
            Opt::Digit(_) => unreachable!(),
            Opt::Pages => {
                if !first_last_page(&mut o, PageOpt::Long, value_ref, utf8)? {
                    let mut msg = b"invalid page range ".to_vec();
                    msg.extend_from_slice(locale_quote_bytes(value_ref, utf8).as_bytes());
                    return Err(ArgError::Fatal(msg));
                }
            }
            Opt::Columns => {
                parse_column_count(&mut o, value_ref, utf8)?;
                column_count_string = None;
            }
            Opt::Across => {
                o.print_across_flag = true;
                o.storing_columns = false;
            }
            Opt::Balance => o.balance_columns = true,
            Opt::ShowControl => o.use_cntrl_prefix = true,
            Opt::DoubleSpace => o.double_space = true,
            Opt::DateFormat => date_format = Some(value_ref.to_vec()),
            Opt::ExpandTabs => {
                if let Some(v) = &value {
                    let (c, n) = getoptarg(v, b'e', utf8)?;
                    o.input_tab_char = c.unwrap_or(o.input_tab_char);
                    o.chars_per_input_tab = n.unwrap_or(o.chars_per_input_tab);
                }
                o.untabify_input = true;
            }
            Opt::FormFeed => o.use_form_feed = true,
            Opt::Header => o.custom_header = Some(value_ref.to_vec()),
            Opt::OutputTabs => {
                if let Some(v) = &value {
                    let (c, n) = getoptarg(v, b'i', utf8)?;
                    o.output_tab_char = c.unwrap_or(o.output_tab_char);
                    o.chars_per_output_tab = n.unwrap_or(o.chars_per_output_tab);
                }
                o.tabify_output = true;
            }
            Opt::JoinLines => o.join_lines = true,
            Opt::Length => {
                o.lines_per_page = getoptnum(
                    value_ref,
                    1,
                    "'-l PAGE_LENGTH' invalid number of lines",
                    utf8,
                )?;
            }
            Opt::Merge => {
                o.parallel_files = true;
                o.storing_columns = false;
            }
            Opt::NumberLines => {
                o.numbered_lines = true;
                if let Some(v) = &value {
                    let (c, n) = getoptarg(v, b'n', utf8)?;
                    o.number_separator = c.unwrap_or(o.number_separator);
                    o.chars_per_number = n.unwrap_or(o.chars_per_number);
                }
            }
            Opt::FirstLineNumber => {
                o.skip_count = false;
                o.start_line_num = getoptnum(
                    value_ref,
                    i32::MIN,
                    "'-N NUMBER' invalid starting line number",
                    utf8,
                )?;
            }
            Opt::Indent => {
                o.chars_per_margin =
                    getoptnum(value_ref, 0, "'-o MARGIN' invalid line offset", utf8)?;
            }
            Opt::NoFileWarnings => o.ignore_failed_opens = true,
            Opt::Separator => {
                old_options = true;
                old_s = true;
                if !o.use_col_separator {
                    if let Some(v) = &value {
                        o.col_sep_string = v.clone();
                    }
                }
            }
            Opt::SepString => {
                old_s = false;
                // -S が -s より優先する
                o.col_sep_string = value.clone().unwrap_or_default();
                o.use_col_separator = true;
            }
            Opt::OmitHeader => {
                o.extremities = false;
                o.keep_ff = true;
            }
            Opt::OmitPagination => {
                o.extremities = false;
                o.keep_ff = false;
            }
            Opt::ShowNonprinting => o.use_esc_sequence = true,
            Opt::Width => {
                old_options = true;
                old_w = true;
                let n = getoptnum(
                    value_ref,
                    1,
                    "'-w PAGE_WIDTH' invalid number of characters",
                    utf8,
                )?;
                if !o.truncate_lines {
                    o.chars_per_line = n;
                }
            }
            Opt::PageWidth => {
                old_w = false; // -W が -w より優先する
                o.truncate_lines = true;
                o.chars_per_line = getoptnum(
                    value_ref,
                    1,
                    "'-W PAGE_WIDTH' invalid number of characters",
                    utf8,
                )?;
            }
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }

    if let Some(s) = column_count_string {
        parse_column_count(&mut o, &s, utf8)?;
    }

    o.date_format = date_format.unwrap_or_else(|| {
        if env.posixly_correct && !env.hard_time_locale {
            b"%b %e %H:%M %Y".to_vec()
        } else {
            b"%Y-%m-%d %H:%M".to_vec()
        }
    });

    if o.first_page_number == 0 {
        o.first_page_number = 1;
    }

    if o.parallel_files && o.explicit_columns {
        return Err(fatal(
            "cannot specify number of columns when printing in parallel",
        ));
    }
    if o.parallel_files && o.print_across_flag {
        return Err(fatal(
            "cannot specify both printing across and printing in parallel",
        ));
    }

    // 旧形式の -s・-w を新しいオプションに読み替える (他の UNIX の pr・POSIX との互換)
    if old_options {
        if old_w {
            if o.parallel_files || o.explicit_columns {
                // -W として扱う
                o.truncate_lines = true;
                if old_s {
                    // HP-UX・SunOS と同じく、-s は区切りなしの -S とする
                    o.use_col_separator = true;
                }
            } else {
                // 段組みが無い -w は -J として扱う
                o.join_lines = true;
            }
        } else if !o.use_col_separator && old_s && (o.parallel_files || o.explicit_columns) {
            if !o.truncate_lines {
                // -w も -W も無い -s は桁揃えをせず -J として扱う
                o.join_lines = true;
                if !o.col_sep_string.is_empty() {
                    o.use_col_separator = true;
                }
            } else {
                o.use_col_separator = true;
            }
        }
    }

    Ok(Command::Run(o))
}

fn fatal(msg: &str) -> ArgError {
    ArgError::Fatal(msg.as_bytes().to_vec())
}

/// ページの範囲を指定した形 (エラーメッセージの表示に使う)。
#[derive(Clone, Copy)]
enum PageOpt {
    /// `+FIRST[:LAST]`
    Plus,
    /// `--pages=FIRST[:LAST]`
    Long,
}

/// gnulib の `xstrtol_fatal` と同じメッセージ。
fn xstrtol_fatal(status: Status, opt: PageOpt, arg: &[u8]) -> ArgError {
    let option: &[u8] = match opt {
        PageOpt::Plus => b"+",
        PageOpt::Long => b"--pages",
    };
    let mut msg = Vec::new();
    match status {
        Status::Overflow => {
            msg.extend_from_slice(option);
            msg.extend_from_slice(b" argument '");
            msg.extend_from_slice(arg);
            msg.extend_from_slice(b"' too large");
        }
        Status::InvalidSuffixChar | Status::InvalidSuffixCharWithOverflow => {
            msg.extend_from_slice(b"invalid suffix in ");
            msg.extend_from_slice(option);
            msg.extend_from_slice(b" argument '");
            msg.extend_from_slice(arg);
            msg.push(b'\'');
        }
        Status::Invalid | Status::Ok => {
            msg.extend_from_slice(b"invalid ");
            msg.extend_from_slice(option);
            msg.extend_from_slice(b" argument '");
            msg.extend_from_slice(arg);
            msg.push(b'\'');
        }
    }
    ArgError::Fatal(msg)
}

/// GNU の `first_last_page`。`pages` が `FIRST[:LAST]` なら設定して `Ok(true)`。
fn first_last_page(
    o: &mut Options,
    opt: PageOpt,
    pages: &[u8],
    _utf8: bool,
) -> Result<bool, ArgError> {
    // C 文字列として扱う
    let pages = match pages.iter().position(|&b| b == 0) {
        Some(n) => &pages[..n],
        None => pages,
    };
    let r = xstrtol::xstrtoumax(pages, Some(""));
    if !matches!(r.status, Status::Ok | Status::InvalidSuffixChar) {
        return Err(xstrtol_fatal(r.status, opt, pages));
    }
    let first = r.value;
    let mut last = u64::MAX;
    let mut p = r.end;
    if p == 0 || first == 0 {
        return Ok(false);
    }
    if pages.get(p) == Some(&b':') {
        let p1 = p + 1;
        let r = xstrtol::xstrtoumax(&pages[p1..], Some(""));
        if r.status != Status::Ok {
            return Err(xstrtol_fatal(r.status, opt, pages));
        }
        if r.end == 0 || r.value < first {
            return Ok(false);
        }
        last = r.value;
        p = p1 + r.end;
    }
    if p < pages.len() {
        return Ok(false);
    }
    o.first_page_number = first;
    o.last_page_number = last;
    Ok(true)
}

fn parse_column_count(o: &mut Options, s: &[u8], utf8: bool) -> Result<(), ArgError> {
    o.columns = getoptnum(s, 1, "invalid number of columns", utf8)?;
    o.explicit_columns = true;
    Ok(())
}

/// [`xstrtol`] の結果の状態。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LongStatus {
    Ok,
    Overflow,
    InvalidSuffix { overflow: bool },
    Invalid,
}

/// 10 進数の符号付き整数を `i64` で解析する (gnulib の `xstrtoimax (s, NULL, 10, &val, "")`)。
///
/// `getoptnum` が使う `xdectoimax` (`intmax_t`) と、`getoptarg` が使う `xstrtol` (`long`。
/// GNU の比較対象の x86-64 Linux では 64 ビット) の両方の結果をこれで再現する。
fn xstrtol(s: &[u8]) -> (LongStatus, i64) {
    let s = match s.iter().position(|&b| b == 0) {
        Some(n) => &s[..n],
        None => s,
    };
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let mut i = 0;
    while matches!(at(i), b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        i += 1;
    }
    let negative = at(i) == b'-';
    if matches!(at(i), b'+' | b'-') {
        i += 1;
    }
    let start = i;
    // 絶対値を u64 で数え、i64 の範囲に飽和させる
    let mut mag: u64 = 0;
    let mut overflow = false;
    while at(i).is_ascii_digit() {
        match mag
            .checked_mul(10)
            .and_then(|v| v.checked_add(u64::from(at(i) - b'0')))
        {
            Some(v) => mag = v,
            None => overflow = true,
        }
        i += 1;
    }
    if i == start {
        return (LongStatus::Invalid, 0);
    }
    let limit = if negative {
        i64::MIN.unsigned_abs()
    } else {
        i64::MAX as u64
    };
    if mag > limit {
        overflow = true;
    }
    let value = if overflow {
        if negative {
            i64::MIN
        } else {
            i64::MAX
        }
    } else if negative {
        0i64.wrapping_sub_unsigned(mag)
    } else {
        mag as i64
    };
    if i < s.len() {
        return (LongStatus::InvalidSuffix { overflow }, value);
    }
    if overflow {
        (LongStatus::Overflow, value)
    } else {
        (LongStatus::Ok, value)
    }
}

/// GNU の `getoptnum` (gnulib の `xdectoimax (s, min, INT_MAX, "", err, 0)`)。
fn getoptnum(s: &[u8], min: i32, err: &str, utf8: bool) -> Result<i32, ArgError> {
    let (status, value) = xstrtol(s);
    let errno = match status {
        LongStatus::Ok => {
            if value < i64::from(min) || value > i64::from(i32::MAX) {
                if value > i64::from(i32::MAX / 2) || value < i64::from(i32::MIN / 2) {
                    Some(EOVERFLOW_MESSAGE)
                } else {
                    Some(ERANGE_MESSAGE)
                }
            } else {
                return Ok(value as i32);
            }
        }
        LongStatus::Overflow => Some(EOVERFLOW_MESSAGE),
        LongStatus::InvalidSuffix { .. } | LongStatus::Invalid => None,
    };
    let msg = xstrtol::error_message_with_errno(err, s, errno, utf8);
    Err(ArgError::Fatal(msg.into_bytes()))
}

/// GNU の `getoptarg`: `-e`・`-i`・`-n` の引数 `[CHAR][NUMBER]` を解析する。
fn getoptarg(
    arg: &[u8],
    switch_char: u8,
    utf8: bool,
) -> Result<(Option<u8>, Option<i32>), ArgError> {
    let sw = char::from(switch_char);
    if arg.is_empty() {
        return Err(ArgError::Usage(UsageError(format!(
            "'-{sw}': Invalid argument: {}",
            locale_quote_bytes(arg, utf8)
        ))));
    }
    let mut rest = arg;
    let mut character = None;
    if !rest[0].is_ascii_digit() {
        character = Some(rest[0]);
        rest = &rest[1..];
    }
    let mut number = None;
    if !rest.is_empty() {
        let (status, value) = xstrtol(rest);
        let status = match status {
            LongStatus::Ok if value <= 0 => LongStatus::Invalid,
            LongStatus::Ok if value > i64::from(i32::MAX) => LongStatus::Overflow,
            s => s,
        };
        if status != LongStatus::Ok {
            let overflow = matches!(
                status,
                LongStatus::Overflow | LongStatus::InvalidSuffix { overflow: true }
            );
            let mut msg = format!(
                "'-{sw}' extra characters or invalid number in the argument: {}",
                locale_quote_bytes(rest, utf8)
            );
            if overflow {
                msg.push_str(": ");
                msg.push_str(EOVERFLOW_MESSAGE);
            }
            return Err(ArgError::Usage(UsageError(msg)));
        }
        number = Some(value as i32);
    }
    Ok((character, number))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, ArgError> {
        parse(args.iter().map(OsString::from), Env::default())
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn fatal_msg(args: &[&str]) -> String {
        match run(args) {
            Err(ArgError::Fatal(m)) => String::from_utf8(m).unwrap(),
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn usage_msg(args: &[&str]) -> String {
        match run(args) {
            Err(ArgError::Usage(UsageError(m))) => m,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn column_digits() {
        assert_eq!(opts(&["-12"]).columns, 12);
        // 数字以外のオプションをはさむと新しい数字列になる
        assert_eq!(opts(&["-12a3"]).columns, 3);
        assert_eq!(opts(&["-3", "--columns=5"]).columns, 5);
        assert_eq!(opts(&["--columns=5", "-3"]).columns, 3);
        assert_eq!(
            fatal_msg(&["-0"]),
            "invalid number of columns: '0': Numerical result out of range"
        );
    }

    #[test]
    fn pages() {
        let o = opts(&["+3:5", "f"]);
        assert_eq!((o.first_page_number, o.last_page_number), (3, 5));
        assert_eq!(o.files, ["f"]);
        // 2 つ目の +N はファイル名
        assert_eq!(opts(&["+3", "+4"]).files, ["+4"]);
        assert_eq!(opts(&["+0"]).files, ["+0"]);
        assert_eq!(opts(&["+5x"]).files, ["+5x"]);
        assert_eq!(opts(&["+5:3"]).files, ["+5:3"]);
        assert_eq!(opts(&["--", "+5"]).files, ["+5"]);
        assert_eq!(fatal_msg(&["+x"]), "invalid + argument 'x'");
        assert_eq!(fatal_msg(&["+1:x"]), "invalid + argument '1:x'");
        assert_eq!(fatal_msg(&["--pages=0"]), "invalid page range '0'");
        assert_eq!(fatal_msg(&["--pages=x"]), "invalid --pages argument 'x'");
        assert_eq!(
            fatal_msg(&["+99999999999999999999"]),
            "+ argument '99999999999999999999' too large"
        );
    }

    #[test]
    fn optional_args() {
        let o = opts(&["-e:3", "-i", "-n.2"]);
        assert_eq!((o.input_tab_char, o.chars_per_input_tab), (b':', 3));
        assert!(o.tabify_output);
        assert_eq!((o.number_separator, o.chars_per_number), (b'.', 2));
        assert_eq!(
            usage_msg(&["--number-lines="]),
            "'-n': Invalid argument: ''"
        );
        assert_eq!(
            usage_msg(&["-e0"]),
            "'-e' extra characters or invalid number in the argument: '0'"
        );
        assert_eq!(
            usage_msg(&["-ix9999999999"]),
            "'-i' extra characters or invalid number in the argument: '9999999999': \
             Value too large for defined data type"
        );
    }

    #[test]
    fn old_options() {
        let o = opts(&["-w", "50"]);
        assert!(o.join_lines);
        assert_eq!(o.chars_per_line, 50);
        let o = opts(&["-2", "-s"]);
        assert!(o.join_lines && !o.use_col_separator);
        let o = opts(&["-2", "-s:"]);
        assert!(o.join_lines && o.use_col_separator);
        let o = opts(&["-2", "-s", "-w", "40"]);
        assert!(o.truncate_lines && o.use_col_separator && !o.join_lines);
        let o = opts(&["-W", "40", "-w", "50"]);
        assert_eq!(o.chars_per_line, 40);
        assert_eq!(
            fatal_msg(&["-m", "-2"]),
            "cannot specify number of columns when printing in parallel"
        );
        assert_eq!(
            fatal_msg(&["-l", "x"]),
            "'-l PAGE_LENGTH' invalid number of lines: 'x'"
        );
        assert_eq!(opts(&["-N", "-5"]).start_line_num, -5);
    }

    #[test]
    fn date_format_default() {
        assert_eq!(opts(&[]).date_format, b"%Y-%m-%d %H:%M");
        let o = match parse(
            std::iter::empty(),
            Env {
                posixly_correct: true,
                ..Env::default()
            },
        ) {
            Ok(Command::Run(o)) => o,
            _ => unreachable!(),
        };
        assert_eq!(o.date_format, b"%b %e %H:%M %Y");
    }
}
