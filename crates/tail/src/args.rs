//! コマンドライン引数の解析 (GNU tail 9.4 の `parse_obsolete_option` / `parse_options` 互換)。
//!
//! 通常のオプションは `fsh_common::getopt` で解析する。`--follow` は省略可能な引数
//! (`--follow[=HOW]`) を取るが、共通の解析器は省略可能な引数に対応していないため、
//! 引数無しのオプションとして登録し、`--follow=HOW` で出る「引数を取らない」エラーを
//! 捕まえて引数付きとして扱う ([`parse`] 参照)。

use std::cell::RefCell;
use std::ffi::OsString;
use std::rc::Rc;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;
use fsh_common::xstrtol::{self, Status, SIZE_SUFFIXES};

/// 既定の行数。
pub const DEFAULT_N_LINES: u64 = 10;

/// 既定の `--max-unchanged-stats`。
pub const DEFAULT_MAX_UNCHANGED_STATS: u64 = 5;

/// 追従の方法。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FollowMode {
    /// ファイル名を追う (`--follow=name`, `-F`)。
    Name,
    /// 開いたファイル記述子を追う (`-f`, `--follow=descriptor`)。
    Descriptor,
}

/// ファイル名のヘッダを出力するか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderMode {
    /// ファイルが複数のときだけ。
    MultipleFiles,
    /// 常に (`-v`)。
    Always,
    /// 出さない (`-q`)。
    Never,
}

/// 解析済みのオプション。
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// 行単位 (`-n`) なら真、バイト単位 (`-c`) なら偽。
    pub count_lines: bool,
    /// 先頭から数える (`+NUM`)。
    pub from_start: bool,
    /// 追従する (`-f`, `-F`, `--follow`)。
    pub forever: bool,
    /// 行数またはバイト数 (`+NUM` の場合は 1 を引く前の値)。
    pub n_units: u64,
    pub follow_mode: FollowMode,
    /// 開けないファイルを開き直し続ける (`--retry`, `-F`)。
    pub reopen_inaccessible_files: bool,
    pub max_unchanged_stats: u64,
    /// 監視するプロセス (`--pid`)。0 なら無し。
    pub pid: u32,
    /// 追従時の待ち時間 (秒)。
    pub sleep_interval: f64,
    pub header_mode: HeaderMode,
    /// 行の区切り (`-z` なら NUL)。
    pub line_end: u8,
    /// 入力を常にパイプとして扱う (`---presume-input-pipe`、試験用)。
    pub presume_input_pipe: bool,
    /// inotify を使わない (`---disable-inotify`、試験用)。
    pub disable_inotify: bool,
    pub files: Vec<OsString>,
    /// 解析後に表示する警告 (`warning: --retry ignored; ...` 等)。
    pub warnings: Vec<String>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            count_lines: true,
            from_start: false,
            forever: false,
            n_units: DEFAULT_N_LINES,
            follow_mode: FollowMode::Descriptor,
            reopen_inaccessible_files: false,
            max_unchanged_stats: DEFAULT_MAX_UNCHANGED_STATS,
            pid: 0,
            sleep_interval: 1.0,
            header_mode: HeaderMode::MultipleFiles,
            line_end: b'\n',
            presume_input_pipe: false,
            disable_inotify: false,
            files: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

/// 引数解析の結果。
#[derive(Debug, PartialEq)]
pub enum Command {
    Run(Options),
    Help,
    Version,
}

/// 引数のエラー。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// `tail: MSG` の後に `Try 'tail --help' ...` を表示する。
    Usage(UsageError),
    /// `tail: MSG` だけを表示する (数値の誤り等)。
    Fatal(String),
}

impl From<UsageError> for ParseError {
    fn from(e: UsageError) -> Self {
        ParseError::Usage(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Bytes,
    Lines,
    Follow,
    FollowName,
    Quiet,
    Sleep,
    Verbose,
    Zero,
    Digit(u8),
    Retry,
    MaxUnchangedStats,
    DisableInotify,
    Pid,
    PresumeInputPipe,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"c:n:fFqs:vz0123456789"`。
const SHORT_OPTS: [ShortOpt<Opt>; 18] = [
    short(b'c', HasArg::Required, Opt::Bytes),
    short(b'n', HasArg::Required, Opt::Lines),
    short(b'f', HasArg::No, Opt::Follow),
    short(b'F', HasArg::No, Opt::FollowName),
    short(b'q', HasArg::No, Opt::Quiet),
    short(b's', HasArg::Required, Opt::Sleep),
    short(b'v', HasArg::No, Opt::Verbose),
    short(b'z', HasArg::No, Opt::Zero),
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
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
/// `--follow` は省略可能な引数を取る ([`parse`] 参照)。
const LONG_OPTS: [LongOpt<Opt>; 15] = [
    long("bytes", HasArg::Required, Opt::Bytes),
    long("follow", HasArg::No, Opt::Follow),
    long("lines", HasArg::Required, Opt::Lines),
    long(
        "max-unchanged-stats",
        HasArg::Required,
        Opt::MaxUnchangedStats,
    ),
    long("-disable-inotify", HasArg::No, Opt::DisableInotify),
    long("pid", HasArg::Required, Opt::Pid),
    long("-presume-input-pipe", HasArg::No, Opt::PresumeInputPipe),
    long("quiet", HasArg::No, Opt::Quiet),
    long("retry", HasArg::No, Opt::Retry),
    long("silent", HasArg::No, Opt::Quiet),
    long("sleep-interval", HasArg::Required, Opt::Sleep),
    long("verbose", HasArg::No, Opt::Verbose),
    long("zero-terminated", HasArg::No, Opt::Zero),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 共通の解析器が `--follow=HOW` に対して返すエラー。
const FOLLOW_WITH_ARG: &str = "option '--follow' doesn't allow an argument";

/// `PID_T_MAX`。
const PID_T_MAX: u64 = i32::MAX as u64;

/// 環境変数 `_POSIX2_VERSION` から POSIX のバージョンを得る (gnulib の `posix2_version`)。
///
/// 未設定・空・数値として不正なら glibc の既定値 200809 にする。
pub fn posix2_version_from(value: Option<&[u8]>) -> i32 {
    const DEFAULT: i64 = 200809;
    let mut v = DEFAULT;
    if let Some(s) = value.filter(|s| !s.is_empty()) {
        if let Some(i) = strtol_whole(s) {
            v = i;
        }
    }
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// `strtol (s, &e, 10)` で `*e == '\0'` となる場合の値 (あふれは飽和させる)。
fn strtol_whole(s: &[u8]) -> Option<i64> {
    let mut i = 0;
    while i < s.len() && matches!(s[i], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        i += 1;
    }
    let negative = match s.get(i) {
        Some(b'-') => {
            i += 1;
            true
        }
        Some(b'+') => {
            i += 1;
            false
        }
        _ => false,
    };
    let digits = &s[i..];
    if digits.is_empty() {
        // 変換できない場合 e は先頭を指すので、空文字列でなければ不正
        return None;
    }
    let mut v: i64 = 0;
    for &c in digits {
        if !c.is_ascii_digit() {
            return None;
        }
        let d = i64::from(c - b'0');
        v = v
            .saturating_mul(10)
            .saturating_add(if negative { -d } else { d });
    }
    Some(v)
}

/// 旧形式の解析結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Obsolete {
    n_units: u64,
    from_start: bool,
    count_lines: bool,
    forever: bool,
}

/// GNU の `parse_obsolete_option`。`args` はプログラム名を除いた引数。
///
/// 旧形式 (`-5`, `+5c`, `-5f` 等) でなければ `Ok(None)`。
fn parse_obsolete(
    args: &[OsString],
    posix_ver: i32,
    utf8: bool,
) -> Result<Option<Obsolete>, ParseError> {
    let argc = args.len() + 1;
    let bytes: Vec<_> = args.iter().take(3).map(|a| osstr::to_bytes(a)).collect();
    let arg2_is_option = |b: &[u8]| b.len() > 1 && b[0] == b'-';
    if !(argc == 2
        || (argc == 3 && !arg2_is_option(&bytes[1]))
        || ((3..=4).contains(&argc) && bytes[1].as_ref() == b"--"))
    {
        return Ok(None);
    }

    let obsolete_usage = posix_ver < 200112;
    let traditional_usage = obsolete_usage || 200809 <= posix_ver;
    let arg1: &[u8] = &bytes[0];
    let at = |i: usize| arg1.get(i).copied().unwrap_or(0);

    let from_start = match at(0) {
        b'+' => {
            // 標準の形式では先頭の "+" はファイル名
            if !traditional_usage {
                return Ok(None);
            }
            true
        }
        b'-' => {
            // 標準の形式では "-" は標準入力、"-c" は引数が必要。
            // 複数桁の旧形式は POSIX 2001 以降でも GNU の拡張として受け付ける
            if !obsolete_usage && at(1 + usize::from(at(1) == b'c')) == 0 {
                return Ok(None);
            }
            false
        }
        _ => return Ok(None),
    };

    let mut p = 1;
    let n_start = p;
    while at(p).is_ascii_digit() {
        p += 1;
    }
    let n_end = p;

    let mut default_count = DEFAULT_N_LINES;
    let mut count_lines = true;
    match at(p) {
        b'b' => {
            default_count *= 512;
            count_lines = false;
            p += 1;
        }
        b'c' => {
            count_lines = false;
            p += 1;
        }
        b'l' => p += 1,
        _ => {}
    }
    let mut forever = false;
    if at(p) == b'f' {
        forever = true;
        p += 1;
    }
    if at(p) != 0 {
        return Ok(None);
    }

    let n_units = if n_start == n_end {
        default_count
    } else {
        let parsed = xstrtol::xstrtoumax(&arg1[n_start..], Some("b"));
        if parsed.status.without_invalid_suffix() != Status::Ok {
            return Err(ParseError::Fatal(xstrtol::obsolete_error_message(
                arg1, &parsed, utf8,
            )));
        }
        parsed.value
    };
    Ok(Some(Obsolete {
        n_units,
        from_start,
        count_lines,
        forever,
    }))
}

/// 直前に取り出した引数を記録するイテレータ (`--follow=HOW` の値を取り出すため)。
struct Recording<I> {
    inner: I,
    last: Rc<RefCell<Option<OsString>>>,
}

impl<I: Iterator<Item = OsString>> Iterator for Recording<I> {
    type Item = OsString;

    fn next(&mut self) -> Option<OsString> {
        let item = self.inner.next();
        self.last.borrow_mut().clone_from(&item);
        item
    }
}

/// 引数 (プログラム名を除く) を解析する。
///
/// - `posixly_correct`: 環境変数 `POSIXLY_CORRECT` が設定されているか。
/// - `posix_ver`: [`posix2_version_from`] の値 (旧形式の解釈に影響する)。
/// - `utf8`: エラーメッセージの引用符の種類。
pub fn parse(
    args: Vec<OsString>,
    posixly_correct: bool,
    posix_ver: i32,
    utf8: bool,
) -> Result<Command, ParseError> {
    let mut opts = Options::default();
    let obsolete = parse_obsolete(&args, posix_ver, utf8)?;
    let skip = usize::from(obsolete.is_some());
    if let Some(o) = obsolete {
        opts.n_units = o.n_units;
        opts.from_start = o.from_start;
        opts.count_lines = o.count_lines;
        opts.forever = o.forever;
    }

    let last = Rc::new(RefCell::new(None));
    let iter = Recording {
        inner: args.into_iter().skip(skip),
        last: Rc::clone(&last),
    };
    for arg in Parser::new(iter, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let (opt, value) = match arg {
            Ok(Arg::Operand(file)) => {
                opts.files.push(file);
                continue;
            }
            Ok(Arg::Opt(opt, value)) => (opt, value),
            // `--follow=HOW` (省略形を含む): 直前の引数の `=` 以降を値とする
            Err(UsageError(msg)) if msg == FOLLOW_WITH_ARG => {
                let arg = last.borrow().clone().unwrap_or_default();
                let bytes = osstr::to_bytes(&arg);
                let eq = bytes.iter().position(|&b| b == b'=').unwrap_or(bytes.len());
                let value = osstr::from_bytes(bytes.get(eq + 1..).unwrap_or_default());
                (Opt::Follow, Some(value))
            }
            Err(e) => return Err(e.into()),
        };
        let value_bytes = value.as_deref().map(osstr::to_bytes);
        let value_bytes = value_bytes.as_deref().unwrap_or_default();
        match opt {
            Opt::FollowName => {
                opts.forever = true;
                opts.follow_mode = FollowMode::Name;
                opts.reopen_inaccessible_files = true;
            }
            Opt::Bytes | Opt::Lines => {
                opts.count_lines = opt == Opt::Lines;
                let mut arg = value_bytes;
                match arg.first() {
                    Some(b'+') => opts.from_start = true,
                    Some(b'-') => arg = &arg[1..],
                    _ => {}
                }
                let desc = if opts.count_lines {
                    "invalid number of lines"
                } else {
                    "invalid number of bytes"
                };
                opts.n_units = xstrtol::xdectoumax(arg, 0, u64::MAX, SIZE_SUFFIXES)
                    .map_err(|e| ParseError::Fatal(xstrtol::error_message(desc, arg, e, utf8)))?;
            }
            Opt::Follow => {
                opts.forever = true;
                opts.follow_mode = match value {
                    None => FollowMode::Descriptor,
                    Some(_) => argmatch_follow(value_bytes, utf8)?,
                };
            }
            Opt::Retry => opts.reopen_inaccessible_files = true,
            Opt::MaxUnchangedStats => {
                opts.max_unchanged_stats = xstrtol::xdectoumax(value_bytes, 0, u64::MAX, "")
                    .map_err(|e| {
                        ParseError::Fatal(xstrtol::error_message(
                            "invalid maximum number of unchanged stats between opens",
                            value_bytes,
                            e,
                            utf8,
                        ))
                    })?;
            }
            Opt::DisableInotify => opts.disable_inotify = true,
            Opt::Pid => {
                let pid = xstrtol::xdectoumax(value_bytes, 0, PID_T_MAX, "").map_err(|e| {
                    ParseError::Fatal(xstrtol::error_message("invalid PID", value_bytes, e, utf8))
                })?;
                opts.pid = pid as u32;
            }
            Opt::PresumeInputPipe => opts.presume_input_pipe = true,
            Opt::Quiet => opts.header_mode = HeaderMode::Never,
            Opt::Sleep => match parse_seconds(value_bytes) {
                Some(s) if s >= 0.0 => opts.sleep_interval = s,
                _ => {
                    return Err(ParseError::Fatal(format!(
                        "invalid number of seconds: {}",
                        locale_quote_bytes(value_bytes, utf8)
                    )));
                }
            },
            Opt::Verbose => opts.header_mode = HeaderMode::Always,
            Opt::Zero => opts.line_end = 0,
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
            Opt::Digit(c) => {
                return Err(ParseError::Fatal(format!(
                    "option used in invalid context -- {}",
                    char::from(c)
                )));
            }
        }
    }

    if opts.reopen_inaccessible_files {
        if !opts.forever {
            opts.reopen_inaccessible_files = false;
            opts.warnings
                .push("warning: --retry ignored; --retry is useful only when following".to_owned());
        } else if opts.follow_mode == FollowMode::Descriptor {
            opts.warnings
                .push("warning: --retry only effective for the initial open".to_owned());
        }
    }
    if opts.pid != 0 && !opts.forever {
        opts.warnings
            .push("warning: PID ignored; --pid=PID is useful only when following".to_owned());
    }
    Ok(Command::Run(opts))
}

/// `XARGMATCH ("--follow", arg, ...)`。一意な前方一致を受け付ける。
fn argmatch_follow(arg: &[u8], utf8: bool) -> Result<FollowMode, ParseError> {
    const CHOICES: [(&str, FollowMode); 2] = [
        ("descriptor", FollowMode::Descriptor),
        ("name", FollowMode::Name),
    ];
    if let Some(&(_, mode)) = CHOICES.iter().find(|(s, _)| s.as_bytes() == arg) {
        return Ok(mode);
    }
    let matches: Vec<_> = CHOICES
        .iter()
        .filter(|(s, _)| s.as_bytes().starts_with(arg))
        .collect();
    if let [(_, mode)] = matches.as_slice() {
        return Ok(*mode);
    }
    let kind = if matches.is_empty() {
        "invalid"
    } else {
        "ambiguous"
    };
    let q = |s: &[u8]| locale_quote_bytes(s, utf8);
    let mut msg = format!(
        "{kind} argument {} for {}\nValid arguments are:",
        q(arg),
        q(b"--follow")
    );
    for (s, _) in CHOICES {
        msg.push_str(&format!("\n  - {}", q(s.as_bytes())));
    }
    Err(ParseError::Usage(UsageError(msg)))
}

/// `xstrtod (s, nullptr, &d, cl_strtod)` 相当 (C / UTF-8 ロケールの小数点は `.`)。
///
/// 文字列全体が数値として解釈でき、あふれていなければ値を返す (アンダーフローは許す)。
pub fn parse_seconds(s: &[u8]) -> Option<f64> {
    // C 文字列と同じく NUL 以降は無視する
    let s = &s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())];
    let mut i = 0;
    while i < s.len() && matches!(s[i], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        i += 1;
    }
    let body = &s[i..];
    let (negative, rest) = match body.first() {
        Some(b'-') => (true, &body[1..]),
        Some(b'+') => (false, &body[1..]),
        _ => (false, body),
    };
    let lower: Vec<u8> = rest.iter().map(u8::to_ascii_lowercase).collect();
    let value = if lower == b"inf" || lower == b"infinity" {
        f64::INFINITY
    } else if lower == b"nan"
        || (lower.starts_with(b"nan(")
            && lower.ends_with(b")")
            && lower[4..lower.len() - 1]
                .iter()
                .all(|c| c.is_ascii_alphanumeric() || *c == b'_'))
    {
        f64::NAN
    } else if lower.starts_with(b"0x") {
        parse_hex_float(&lower[2..])?
    } else {
        parse_dec_float(rest)?
    };
    Some(if negative { -value } else { value })
}

/// 10 進の浮動小数点数 (符号無し) を解析する。あふれたら `None`。
fn parse_dec_float(s: &[u8]) -> Option<f64> {
    let mut i = 0;
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < s.len() && s[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - start
    };
    let mut n = digits(&mut i);
    if i < s.len() && s[i] == b'.' {
        i += 1;
        n += digits(&mut i);
    }
    if n == 0 {
        return None;
    }
    if i < s.len() && (s[i] == b'e' || s[i] == b'E') {
        i += 1;
        if i < s.len() && (s[i] == b'+' || s[i] == b'-') {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return None;
        }
    }
    if i != s.len() {
        return None;
    }
    let v: f64 = std::str::from_utf8(s).ok()?.parse().ok()?;
    v.is_finite().then_some(v)
}

/// 16 進の浮動小数点数 (`0x` の後ろ、小文字化済み) を解析する。あふれたら `None`。
fn parse_hex_float(s: &[u8]) -> Option<f64> {
    let mut i = 0;
    let mut mantissa = 0f64;
    let mut exp: i64 = 0;
    let mut n = 0;
    while i < s.len() && s[i].is_ascii_hexdigit() {
        mantissa = mantissa * 16.0 + f64::from((s[i] as char).to_digit(16)?);
        i += 1;
        n += 1;
    }
    if i < s.len() && s[i] == b'.' {
        i += 1;
        while i < s.len() && s[i].is_ascii_hexdigit() {
            mantissa = mantissa * 16.0 + f64::from((s[i] as char).to_digit(16)?);
            exp -= 4;
            i += 1;
            n += 1;
        }
    }
    if n == 0 {
        return None;
    }
    if i < s.len() && s[i] == b'p' {
        i += 1;
        let negative = match s.get(i) {
            Some(b'-') => {
                i += 1;
                true
            }
            Some(b'+') => {
                i += 1;
                false
            }
            _ => false,
        };
        let start = i;
        let mut e: i64 = 0;
        while i < s.len() && s[i].is_ascii_digit() {
            e = e.saturating_mul(10).saturating_add(i64::from(s[i] - b'0'));
            i += 1;
        }
        if i == start {
            return None;
        }
        exp = exp.saturating_add(if negative { -e } else { e });
    }
    if i != s.len() {
        return None;
    }
    let v = mantissa * 2f64.powi(exp.clamp(-2000, 2000) as i32);
    v.is_finite().then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_with(args: &[&str], posixly_correct: bool, ver: i32) -> Result<Command, ParseError> {
        parse(
            args.iter().map(OsString::from).collect(),
            posixly_correct,
            ver,
            false,
        )
    }

    fn run(args: &[&str]) -> Result<Command, ParseError> {
        run_with(args, false, 200809)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn fatal(args: &[&str]) -> String {
        match run(args) {
            Err(ParseError::Fatal(msg)) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn usage(args: &[&str]) -> String {
        match run(args) {
            Err(ParseError::Usage(UsageError(msg))) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn defaults() {
        let o = opts(&[]);
        assert!(o.count_lines && !o.from_start && !o.forever);
        assert_eq!(o.n_units, 10);
        assert_eq!(o.line_end, b'\n');
        assert!(o.files.is_empty());
    }

    #[test]
    fn lines_and_bytes() {
        let o = opts(&["-n", "5", "a"]);
        assert_eq!((o.n_units, o.count_lines, o.from_start), (5, true, false));
        let o = opts(&["-c+3k"]);
        assert_eq!(
            (o.n_units, o.count_lines, o.from_start),
            (3072, false, true)
        );
        let o = opts(&["--lines=-7", "--bytes", "2", "-n", "1KiB"]);
        assert_eq!((o.n_units, o.count_lines), (1024, true));
        assert_eq!(fatal(&["-n", "x"]), "invalid number of lines: 'x'");
        // 先頭の '-' は取り除いてから表示する
        assert_eq!(fatal(&["-n", "-x"]), "invalid number of lines: 'x'");
        assert_eq!(fatal(&["-c", "+1y"]), "invalid number of bytes: '+1y'");
        assert_eq!(
            fatal(&["-c", "1Q"]),
            "invalid number of bytes: '1Q': Value too large for defined data type"
        );
    }

    #[test]
    fn obsolete_forms() {
        let o = opts(&["-5"]);
        assert_eq!((o.n_units, o.count_lines, o.from_start), (5, true, false));
        let o = opts(&["+5", "file"]);
        assert_eq!((o.n_units, o.from_start), (5, true));
        assert_eq!(o.files, ["file"]);
        let o = opts(&["-5cf", "--", "x"]);
        assert_eq!((o.n_units, o.count_lines, o.forever), (5, false, true));
        assert_eq!(o.files, ["x"]);
        // 'b' は 512 倍、数字が無ければ既定値 (b なら 5120 バイト)
        assert_eq!(opts(&["-2b"]).n_units, 1024);
        let o = opts(&["-b"]);
        assert_eq!((o.n_units, o.count_lines), (5120, false));
        assert_eq!(opts(&["-l"]).n_units, 10);
        assert_eq!(opts(&["-f"]).n_units, 10);
        assert!(opts(&["-f"]).forever);
        // 旧形式にならない場合
        assert_eq!(opts(&["+5x"]).files, ["+5x"]);
        assert_eq!(
            fatal(&["-5", "a", "b"]),
            "option used in invalid context -- 5"
        );
        assert_eq!(
            fatal(&["-n", "3", "-5"]),
            "option used in invalid context -- 5"
        );
        assert_eq!(
            fatal(&["-99999999999999999999"]),
            "invalid number: '-99999999999999999999': Numerical result out of range"
        );
    }

    #[test]
    fn obsolete_depends_on_posix_version() {
        // POSIX 2001: "+5" はファイル名、"-5" は GNU の拡張として受け付ける
        match run_with(&["+5"], false, 200112) {
            Ok(Command::Run(o)) => assert_eq!(o.files, ["+5"]),
            other => panic!("{other:?}"),
        }
        match run_with(&["-5"], false, 200112) {
            Ok(Command::Run(o)) => assert_eq!(o.n_units, 5),
            other => panic!("{other:?}"),
        }
        // POSIX 1992: "-c" 単独も旧形式 (10 バイト)
        match run_with(&["-c"], false, 199209) {
            Ok(Command::Run(o)) => assert_eq!((o.n_units, o.count_lines), (10, false)),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            run_with(&["-c"], false, 200809),
            Err(ParseError::Usage(_))
        ));
    }

    #[test]
    fn posix2_version_env() {
        assert_eq!(posix2_version_from(None), 200809);
        assert_eq!(posix2_version_from(Some(b"")), 200809);
        assert_eq!(posix2_version_from(Some(b"199209")), 199209);
        assert_eq!(posix2_version_from(Some(b" 200112")), 200112);
        assert_eq!(posix2_version_from(Some(b"2001x")), 200809);
        assert_eq!(posix2_version_from(Some(b"-5")), -5);
        assert_eq!(
            posix2_version_from(Some(b"99999999999999999999999")),
            i32::MAX
        );
    }

    #[test]
    fn follow_options() {
        let o = opts(&["-f"]);
        assert!(o.forever && o.follow_mode == FollowMode::Descriptor);
        let o = opts(&["--follow=name", "--retry"]);
        assert!(o.forever && o.follow_mode == FollowMode::Name && o.reopen_inaccessible_files);
        assert!(o.warnings.is_empty());
        let o = opts(&["--fo=n"]);
        assert_eq!(o.follow_mode, FollowMode::Name);
        let o = opts(&["-F", "--follow"]);
        assert_eq!(o.follow_mode, FollowMode::Descriptor);
        assert_eq!(
            o.warnings,
            ["warning: --retry only effective for the initial open"]
        );
        assert_eq!(
            usage(&["--follow=x"]),
            "invalid argument 'x' for '--follow'\nValid arguments are:\n  - 'descriptor'\n  - 'name'"
        );
        assert!(usage(&["--follow="]).starts_with("ambiguous argument '' for '--follow'"));
        let o = opts(&["--retry", "--pid=5"]);
        assert!(!o.reopen_inaccessible_files);
        assert_eq!(
            o.warnings,
            [
                "warning: --retry ignored; --retry is useful only when following",
                "warning: PID ignored; --pid=PID is useful only when following"
            ]
        );
        assert_eq!(
            fatal(&["--pid=99999999999"]),
            "invalid PID: '99999999999': Value too large for defined data type"
        );
        assert_eq!(fatal(&["--pid=-1"]), "invalid PID: '-1'");
        assert_eq!(opts(&["-f", "--pid", "123"]).pid, 123);
        assert_eq!(opts(&["--max-unchanged-stats=7"]).max_unchanged_stats, 7);
        assert_eq!(
            fatal(&["--max-unchanged-stats=1k"]),
            "invalid maximum number of unchanged stats between opens: '1k'"
        );
    }

    #[test]
    fn misc_options() {
        let o = opts(&["-qz", "-v", "---presume-input-pipe", "---dis", "-s", "0.5"]);
        assert_eq!(o.header_mode, HeaderMode::Always);
        assert_eq!(o.line_end, 0);
        assert!(o.presume_input_pipe && o.disable_inotify);
        assert_eq!(o.sleep_interval, 0.5);
        assert_eq!(opts(&["--sil"]).header_mode, HeaderMode::Never);
        assert_eq!(fatal(&["-s", "x"]), "invalid number of seconds: 'x'");
        assert_eq!(fatal(&["-s", "-1"]), "invalid number of seconds: '-1'");
        assert_eq!(run(&["--he"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
        assert_eq!(
            usage(&["--s"]),
            "option '--s' is ambiguous; possibilities: '--silent' '--sleep-interval'"
        );
        assert_eq!(usage(&["-x"]), "invalid option -- 'x'");
    }

    #[test]
    fn posixly_correct_stops_at_operand() {
        match run_with(&["a", "-n", "1"], true, 200809) {
            Ok(Command::Run(o)) => assert_eq!(o.files, ["a", "-n", "1"]),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn seconds() {
        assert_eq!(parse_seconds(b"1"), Some(1.0));
        assert_eq!(parse_seconds(b" .5"), Some(0.5));
        assert_eq!(parse_seconds(b"5."), Some(5.0));
        assert_eq!(parse_seconds(b"+1e1"), Some(10.0));
        assert_eq!(parse_seconds(b"0x1p3"), Some(8.0));
        assert_eq!(parse_seconds(b"0x.8"), Some(0.5));
        assert_eq!(parse_seconds(b"INF"), Some(f64::INFINITY));
        assert!(parse_seconds(b"nan").unwrap().is_nan());
        assert_eq!(parse_seconds(b"-0"), Some(-0.0));
        assert_eq!(parse_seconds(b"1e-400"), Some(0.0));
        for bad in [
            &b""[..],
            b"x",
            b"1 ",
            b"1e",
            b"0x",
            b"1e999",
            b".",
            b"1.2.3",
        ] {
            assert_eq!(
                parse_seconds(bad),
                None,
                "{:?}",
                String::from_utf8_lossy(bad)
            );
        }
    }
}
