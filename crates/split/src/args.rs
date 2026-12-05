//! コマンドライン引数の解析 (GNU coreutils 9.4 の split.c と同じ解釈)。
//!
//! - 数字のオプション (`-5`、`-1x2` 等。旧形式の行数) は GNU と同じく、同じ要素の中で続く数字を
//!   つなげて 1 つの数として読む。別の要素に現れた数字は前の数を捨てて読み直す
//!   (GNU の `this_optind` の比較。`split FILE -12` のように前にオペランドがあると、
//!   `1` と `2` が別の要素とみなされる GNU の挙動も再現する)。
//! - 数値は gnulib の `xstrtoimax` (符号付き) と同じ規則で解析する ([`xstrtoimax`])。

use std::cell::Cell;
use std::ffi::OsString;
use std::rc::Rc;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;
use fsh_common::xstrtol::{self, NumError, Status};

/// `-b` / `-C` / `---io-blksize` の倍率の接尾辞 (GNU の `"bEGKkMmPQRTYZ0"`)。
const MULTIPLIERS: &str = "bEGKkMmPQRTYZ0";

/// 接尾辞の既定の長さ。
const DEFAULT_SUFFIX_LENGTH: u64 = 2;

/// 英字の接尾辞。
pub const ALPHA: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
/// `-d` の接尾辞。
pub const DIGITS: &[u8] = b"0123456789";
/// `-x` の接尾辞。
pub const HEX: &[u8] = b"0123456789abcdef";

/// 分割の方式 (GNU の `enum Split_type`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitType {
    /// `-b SIZE`。
    Bytes,
    /// `-C SIZE`。
    ByteLines,
    /// `-l N` (既定)。
    Lines,
    /// 旧形式の `-N`。
    Digits,
    /// `-n N` / `-n K/N`。
    ChunkBytes,
    /// `-n l/N` / `-n l/K/N`。
    ChunkLines,
    /// `-n r/N` / `-n r/K/N`。
    RoundRobin,
}

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub split_type: SplitType,
    /// 行数・バイト数・分割数 (`intmax_t`)。
    pub n_units: i64,
    /// `-n K/N` の K (0 なら全分割をファイルに書く)。
    pub k_units: i64,
    /// 接尾辞の長さ。
    pub suffix_length: u64,
    /// 接尾辞が足りなくなったら長さを伸ばすか。
    pub suffix_auto: bool,
    /// 接尾辞に使う文字。
    pub suffix_alphabet: &'static [u8],
    /// `--numeric-suffixes=FROM` / `--hex-suffixes=FROM` の開始値 (先頭の 0 を除いたもの)。
    pub numeric_suffix_start: Option<Vec<u8>>,
    /// `--additional-suffix`。
    pub additional_suffix: Option<Vec<u8>>,
    /// `--filter`。
    pub filter: Option<OsString>,
    pub verbose: bool,
    pub elide_empty_files: bool,
    pub unbuffered: bool,
    /// レコードの区切り。
    pub eolchar: u8,
    /// `---io-blksize` (GNU のテスト用)。
    pub io_blksize: Option<usize>,
    /// 入力ファイル (`-` は標準入力)。
    pub infile: OsString,
    /// 出力ファイル名の前置。
    pub outbase: OsString,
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
pub enum ArgError {
    /// 使い方の誤り (`Try 'split --help' ...` を続けて表示する)。
    Usage(UsageError),
    /// 数値の誤り等 (メッセージだけを表示する)。
    Fatal(String),
}

impl From<UsageError> for ArgError {
    fn from(e: UsageError) -> Self {
        ArgError::Usage(e)
    }
}

fn usage(msg: impl Into<String>) -> ArgError {
    ArgError::Usage(UsageError(msg.into()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    SuffixLength,
    AdditionalSuffix,
    Bytes,
    Lines,
    LineBytes,
    Number,
    Unbuffered,
    Separator,
    Digit(u8),
    Numeric,
    Hex,
    ElideEmpty,
    Filter,
    IoBlksize,
    Verbose,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"0123456789C:a:b:del:n:t:ux"`。
const SHORT_OPTS: [ShortOpt<Opt>; 20] = [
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
    short(b'C', HasArg::Required, Opt::LineBytes),
    short(b'a', HasArg::Required, Opt::SuffixLength),
    short(b'b', HasArg::Required, Opt::Bytes),
    short(b'd', HasArg::No, Opt::Numeric),
    short(b'e', HasArg::No, Opt::ElideEmpty),
    short(b'l', HasArg::Required, Opt::Lines),
    short(b'n', HasArg::Required, Opt::Number),
    short(b't', HasArg::Required, Opt::Separator),
    short(b'u', HasArg::No, Opt::Unbuffered),
    short(b'x', HasArg::No, Opt::Hex),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 16] = [
    long("bytes", HasArg::Required, Opt::Bytes),
    long("lines", HasArg::Required, Opt::Lines),
    long("line-bytes", HasArg::Required, Opt::LineBytes),
    long("number", HasArg::Required, Opt::Number),
    long("elide-empty-files", HasArg::No, Opt::ElideEmpty),
    long("unbuffered", HasArg::No, Opt::Unbuffered),
    long("suffix-length", HasArg::Required, Opt::SuffixLength),
    long("additional-suffix", HasArg::Required, Opt::AdditionalSuffix),
    long("numeric-suffixes", HasArg::Optional, Opt::Numeric),
    long("hex-suffixes", HasArg::Optional, Opt::Hex),
    long("filter", HasArg::Required, Opt::Filter),
    long("verbose", HasArg::No, Opt::Verbose),
    long("separator", HasArg::Required, Opt::Separator),
    // `---io-blksize` (GNU のテスト用。ヘルプには載せない)
    long("-io-blksize", HasArg::Required, Opt::IoBlksize),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数を持たない短いオプションか (連結された要素の途中で止まりうるもの)。
fn is_short_no_arg(opt: Opt) -> bool {
    matches!(
        opt,
        Opt::Digit(_) | Opt::Numeric | Opt::Hex | Opt::ElideEmpty | Opt::Unbuffered
    )
}

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱う。
/// `utf8` はエラーメッセージの引用符 ('…' / ‘…’) を決める。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let all: Vec<OsString> = args.into_iter().collect();
    // 取り出した要素の数 (GNU の optind の再現に使う)
    let pulled = Rc::new(Cell::new(0usize));
    let counter = Rc::clone(&pulled);
    let iter = all
        .clone()
        .into_iter()
        .inspect(move |_| counter.set(counter.get() + 1));

    let mut split_type: Option<SplitType> = None;
    let mut n_units: i64 = 0;
    let mut k_units: i64 = 0;
    let mut suffix_length: u64 = 0;
    let mut suffix_alphabet: &'static [u8] = ALPHA;
    let mut numeric_suffix_start: Option<Vec<u8>> = None;
    let mut additional_suffix = None;
    let mut filter = None;
    let mut verbose = false;
    let mut elide_empty_files = false;
    let mut unbuffered = false;
    let mut eolchar: Option<u8> = None;
    let mut io_blksize = None;
    let mut operands: Vec<OsString> = Vec::new();

    // GNU の optind (前回の getopt_long の後の値) と、数字を最後に読んだ要素の optind
    let mut optind = 1usize;
    let mut digits_optind = 0usize;
    // 連結された短いオプションの要素 (取り出した順の番号) と次の文字の位置
    let mut cluster_elem = 0usize;
    let mut cluster_pos = 0usize;

    let fail_only_one_way = || usage("cannot split in more than one way");

    for arg in Parser::new(iter, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let (opt, value) = match arg? {
            Arg::Operand(s) => {
                operands.push(s);
                continue;
            }
            Arg::Opt(opt, value) => (opt, value),
        };
        let this_optind = optind;
        let k = pulled.get();
        let elem = osstr::to_bytes(&all[k - 1]);
        if is_short_no_arg(opt) && !elem.starts_with(b"--") {
            if cluster_elem != k {
                cluster_elem = k;
                cluster_pos = 1;
            }
            let pos = cluster_pos;
            cluster_pos += 1;
            optind = if pos + 1 < elem.len() { k } else { k + 1 };
        } else {
            cluster_elem = 0;
            optind = k + 1;
        }
        let value = value.map(|v| osstr::to_bytes(&v).into_owned());
        let value_ref = value.as_deref().unwrap_or_default();

        match opt {
            Opt::SuffixLength => {
                let max = isize::MAX as u64;
                suffix_length = match xstrtoimax(value_ref, Some("")) {
                    r if r.status == Status::Ok => {
                        if r.value < 0 || r.value as u64 > max {
                            let err = if r.value > i64::from(i32::MAX / 2)
                                || r.value < i64::from(i32::MIN / 2)
                            {
                                NumError::Overflow
                            } else {
                                NumError::OutOfRange
                            };
                            return Err(num_error("invalid suffix length", value_ref, err, utf8));
                        }
                        r.value as u64
                    }
                    r if r.status == Status::Overflow => {
                        return Err(num_error(
                            "invalid suffix length",
                            value_ref,
                            NumError::Overflow,
                            utf8,
                        ));
                    }
                    _ => {
                        return Err(num_error(
                            "invalid suffix length",
                            value_ref,
                            NumError::Invalid,
                            utf8,
                        ));
                    }
                };
            }
            Opt::AdditionalSuffix => {
                if value_ref.iter().any(|&c| is_slash(c)) {
                    return Err(usage(format!(
                        "invalid suffix {}, contains directory separator",
                        locale_quote_bytes(value_ref, utf8)
                    )));
                }
                additional_suffix = value;
            }
            Opt::Bytes | Opt::Lines | Opt::LineBytes => {
                if split_type.is_some() {
                    return Err(fail_only_one_way());
                }
                let (ty, mult, msg) = match opt {
                    Opt::Bytes => (SplitType::Bytes, MULTIPLIERS, "invalid number of bytes"),
                    Opt::Lines => (SplitType::Lines, "", "invalid number of lines"),
                    _ => (SplitType::ByteLines, MULTIPLIERS, "invalid number of lines"),
                };
                split_type = Some(ty);
                n_units = parse_n_units(value_ref, mult, msg, utf8)?;
            }
            Opt::Number => {
                if split_type.is_some() {
                    return Err(fail_only_one_way());
                }
                let mut s = value_ref;
                while let [c, rest @ ..] = s {
                    if !is_c_space(*c) {
                        break;
                    }
                    s = rest;
                }
                let ty = if let Some(rest) = s.strip_prefix(b"r/") {
                    s = rest;
                    SplitType::RoundRobin
                } else if let Some(rest) = s.strip_prefix(b"l/") {
                    s = rest;
                    SplitType::ChunkLines
                } else {
                    SplitType::ChunkBytes
                };
                split_type = Some(ty);
                (k_units, n_units) = parse_chunk(s, utf8)?;
            }
            Opt::Unbuffered => unbuffered = true,
            Opt::Separator => {
                let mut neweol = value_ref.first().copied().unwrap_or(0);
                if neweol == 0 {
                    return Err(ArgError::Fatal("empty record separator".into()));
                }
                if value_ref.len() > 1 && value_ref[1] != 0 {
                    if value_ref.starts_with(b"\\0") && (value_ref.len() == 2 || value_ref[2] == 0)
                    {
                        neweol = 0;
                    } else {
                        return Err(ArgError::Fatal(format!(
                            "multi-character separator {}",
                            locale_quote_bytes(c_str(value_ref), utf8)
                        )));
                    }
                }
                if eolchar.is_some_and(|e| e != neweol) {
                    return Err(ArgError::Fatal(
                        "multiple separator characters specified".into(),
                    ));
                }
                eolchar = Some(neweol);
            }
            Opt::Digit(c) => {
                match split_type {
                    None => {
                        split_type = Some(SplitType::Digits);
                        n_units = 0;
                    }
                    Some(SplitType::Digits) => {}
                    Some(_) => return Err(fail_only_one_way()),
                }
                if digits_optind != 0 && digits_optind != this_optind {
                    // 別の要素の数字: 前の数を捨てる
                    n_units = 0;
                }
                digits_optind = this_optind;
                n_units = n_units
                    .checked_mul(10)
                    .and_then(|n| n.checked_add(i64::from(c - b'0')))
                    .unwrap_or(i64::MAX);
            }
            Opt::Numeric | Opt::Hex => {
                let (alphabet, what) = if opt == Opt::Numeric {
                    (DIGITS, "numerical")
                } else {
                    (HEX, "hexadecimal")
                };
                suffix_alphabet = alphabet;
                if let Some(v) = &value {
                    let v = c_str(v);
                    if !v.iter().all(|c| alphabet.contains(c)) {
                        return Err(usage(format!(
                            "{}: invalid start value for {what} suffix",
                            locale_quote_bytes(v, utf8)
                        )));
                    }
                    // 先頭の 0 を除く (最後の 1 文字は残す)
                    let mut v = v;
                    while v.len() > 1 && v[0] == b'0' {
                        v = &v[1..];
                    }
                    numeric_suffix_start = Some(v.to_vec());
                }
            }
            Opt::ElideEmpty => elide_empty_files = true,
            Opt::Filter => filter = value.map(|v| osstr::from_bytes(&v)),
            Opt::IoBlksize => {
                // MIN (SYS_BUFSIZE_MAX, MIN (IDX_MAX, SIZE_MAX) - 1)
                let sys_bufsize_max = (i32::MAX as u64 >> 20) << 20;
                let max = sys_bufsize_max.min(isize::MAX as u64 - 1);
                match xstrtol::xdectoumax(value_ref, 1, max, MULTIPLIERS) {
                    Ok(n) => io_blksize = Some(n as usize),
                    Err(e) => {
                        return Err(num_error("invalid IO block size", value_ref, e, utf8));
                    }
                }
            }
            Opt::Verbose => verbose = true,
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }

    if k_units != 0 && filter.is_some() {
        return Err(usage(
            "--filter does not process a chunk extracted to stdout",
        ));
    }

    let split_type = match split_type {
        Some(t) => t,
        None => {
            n_units = 1000;
            SplitType::Lines
        }
    };

    if n_units == 0 {
        return Err(usage(format!(
            "invalid number of lines: {}",
            locale_quote_bytes(b"0", utf8)
        )));
    }

    let eolchar = eolchar.unwrap_or(b'\n');

    let (suffix_length, suffix_auto) = set_suffix_length(
        n_units,
        split_type,
        suffix_length,
        suffix_alphabet,
        numeric_suffix_start.as_deref(),
    )?;

    let mut operands = operands.into_iter();
    let infile = operands.next().unwrap_or_else(|| "-".into());
    let outbase = operands.next().unwrap_or_else(|| "x".into());
    if let Some(extra) = operands.next() {
        return Err(usage(format!(
            "extra operand {}",
            locale_quote_bytes(&osstr::to_bytes(&extra), utf8)
        )));
    }

    if numeric_suffix_start
        .as_ref()
        .is_some_and(|s| s.len() as u64 > suffix_length)
    {
        return Err(usage(
            "numerical suffix start value is too large for the suffix length",
        ));
    }

    Ok(Command::Run(Box::new(Options {
        split_type,
        n_units,
        k_units,
        suffix_length,
        suffix_auto,
        suffix_alphabet,
        numeric_suffix_start,
        additional_suffix,
        filter,
        verbose,
        elide_empty_files,
        unbuffered,
        eolchar,
        io_blksize,
        infile,
        outbase,
    })))
}

/// GNU の `set_suffix_length`。接尾辞の長さと、自動で伸ばすかを返す。
fn set_suffix_length(
    n_units: i64,
    split_type: SplitType,
    user_length: u64,
    alphabet: &[u8],
    numeric_start: Option<&[u8]>,
) -> Result<(u64, bool), ArgError> {
    // 開始値を指定した場合は連番が続かないため、自動では伸ばさない
    let mut suffix_auto = numeric_start.is_none();
    let mut needed: u64 = 0;

    if matches!(
        split_type,
        SplitType::ChunkBytes | SplitType::ChunkLines | SplitType::RoundRobin
    ) {
        let mut n_units_end = n_units - 1;
        if let Some(start) = numeric_start {
            let r = xstrtoimax(start, Some(""));
            if r.status == Status::Ok && r.value < n_units {
                n_units_end = n_units_end.checked_add(r.value).unwrap_or(i64::MAX);
            }
        }
        let len = alphabet.len() as i64;
        loop {
            needed += 1;
            n_units_end /= len;
            if n_units_end == 0 {
                break;
            }
        }
        suffix_auto = false;
    }

    if user_length != 0 {
        if user_length < needed {
            return Err(ArgError::Fatal(format!(
                "the suffix length needs to be at least {needed}"
            )));
        }
        return Ok((user_length, false));
    }
    Ok((DEFAULT_SUFFIX_LENGTH.max(needed), suffix_auto))
}

/// GNU の `parse_n_units`。1 以上でなければエラー。あふれた値は `i64::MAX` (`i64::MIN`) になる。
fn parse_n_units(arg: &[u8], multipliers: &str, msg: &str, utf8: bool) -> Result<i64, ArgError> {
    let r = xstrtoimax(arg, Some(multipliers));
    if matches!(r.status, Status::Ok | Status::Overflow) && r.value >= 1 {
        Ok(r.value)
    } else {
        Err(strtoint_die(msg, arg, &r, utf8))
    }
}

/// GNU の `strtoint_die`。`errno` は直前の `strtoimax` の `ERANGE` だけが残る。
fn strtoint_die(msg: &str, arg: &[u8], r: &Imax, utf8: bool) -> ArgError {
    ArgError::Fatal(xstrtol::error_message_with_errno(
        msg,
        c_str(arg),
        r.digits_overflow.then_some(xstrtol::ERANGE_MESSAGE),
        utf8,
    ))
}

/// GNU の `parse_chunk`。`(K, N)` を返す。
fn parse_chunk(arg: &[u8], utf8: bool) -> Result<(i64, i64), ArgError> {
    let r = xstrtoimax(arg, Some(""));
    if r.status == Status::InvalidSuffixChar && arg.get(r.end) == Some(&b'/') {
        let k = r.value;
        let n = parse_n_units(&arg[r.end + 1..], "", "invalid number of chunks", utf8)?;
        if !(0 < k && k <= n) {
            return Err(ArgError::Fatal(format!(
                "invalid chunk number: {}",
                locale_quote_bytes(&arg[..r.end], utf8)
            )));
        }
        Ok((k, n))
    } else if matches!(r.status, Status::Ok | Status::Overflow) && r.value > 0 {
        Ok((0, r.value))
    } else {
        Err(strtoint_die("invalid number of chunks", arg, &r, utf8))
    }
}

fn num_error(desc: &str, arg: &[u8], err: NumError, utf8: bool) -> ArgError {
    ArgError::Fatal(xstrtol::error_message(desc, c_str(arg), err, utf8))
}

/// [`xstrtoimax`] の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Imax {
    /// 値。あふれた場合は `i64::MAX` か `i64::MIN`。
    pub value: i64,
    pub status: Status,
    /// 解析を終えた位置 (不正な接尾辞の位置)。[`Status::Invalid`] なら 0。
    pub end: usize,
    /// 数字列そのものが `i64` に収まらなかったか (`strtoimax` の `ERANGE`)。
    pub digits_overflow: bool,
}

/// gnulib の `xstrtoimax(s, &end, 10, &val, valid_suffixes)` (符号付き)。
///
/// 先頭の空白と `+` / `-` を 1 個だけ許す。数字列があふれた場合は `i64::MAX` / `i64::MIN` に
/// 飽和して [`Status::Overflow`] になる (倍率であふれた場合も同じ)。
pub fn xstrtoimax(s: &[u8], valid_suffixes: Option<&str>) -> Imax {
    let s = c_str(s);
    let invalid = Imax {
        value: 0,
        status: Status::Invalid,
        end: 0,
        digits_overflow: false,
    };
    let mut i = 0;
    while i < s.len() && is_c_space(s[i]) {
        i += 1;
    }
    let negative = s.get(i) == Some(&b'-');
    if matches!(s.get(i), Some(b'-' | b'+')) {
        i += 1;
    }
    if !s.get(i).is_some_and(u8::is_ascii_digit) {
        // 数字が無くても先頭文字が有効な接尾辞なら 1 とみなす (符号なし版と同じ処理になる)
        return match valid_suffixes {
            Some(v) if !s.is_empty() && v.as_bytes().contains(&s[0]) => {
                let r = xstrtol::xstrtoumax(s, Some(v));
                let overflow = r.status.has_overflow() || r.value > i64::MAX as u64;
                Imax {
                    value: if overflow { i64::MAX } else { r.value as i64 },
                    status: with_overflow(r.status, overflow),
                    end: r.end,
                    digits_overflow: false,
                }
            }
            _ => invalid,
        };
    }
    let digits = xstrtol::strtoumax(&s[i..], 10);
    let limit = if negative {
        1u64 << 63
    } else {
        i64::MAX as u64
    };
    let digits_overflow = digits.overflow || digits.value > limit;
    let r = xstrtol::xstrtoumax(&s[i..], valid_suffixes);
    let overflow = digits_overflow || r.status.has_overflow() || r.value > limit;
    let value = match (overflow, negative) {
        (true, false) => i64::MAX,
        (true, true) => i64::MIN,
        (false, false) => r.value as i64,
        (false, true) => (r.value as i64).wrapping_neg(),
    };
    Imax {
        value,
        status: with_overflow(r.status, overflow),
        end: i + r.end,
        digits_overflow,
    }
}

fn with_overflow(status: Status, overflow: bool) -> Status {
    match (status, overflow) {
        (Status::Ok | Status::Overflow, true) => Status::Overflow,
        (Status::InvalidSuffixChar | Status::InvalidSuffixCharWithOverflow, true) => {
            Status::InvalidSuffixCharWithOverflow
        }
        (s, _) => s,
    }
}

/// C 文字列として見た `s` (最初の NUL まで)。
fn c_str(s: &[u8]) -> &[u8] {
    match s.iter().position(|&c| c == 0) {
        Some(n) => &s[..n],
        None => s,
    }
}

/// C ロケールの `isspace`。
fn is_c_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// ディレクトリの区切り文字か (GNU の `ISSLASH`)。
fn is_slash(c: u8) -> bool {
    c == b'/' || (cfg!(windows) && c == b'\\')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, ArgError> {
        parse(args.iter().map(OsString::from), false, false)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => *o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn usage_msg(args: &[&str]) -> String {
        match run(args) {
            Err(ArgError::Usage(UsageError(msg))) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn fatal(args: &[&str]) -> String {
        match run(args) {
            Err(ArgError::Fatal(msg)) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn defaults() {
        let o = opts(&[]);
        assert_eq!(o.split_type, SplitType::Lines);
        assert_eq!(o.n_units, 1000);
        assert_eq!((o.suffix_length, o.suffix_auto), (2, true));
        assert_eq!(o.infile, "-");
        assert_eq!(o.outbase, "x");
        assert_eq!(o.eolchar, b'\n');
        let o = opts(&["in", "pre"]);
        assert_eq!(
            (o.infile.as_os_str(), o.outbase.as_os_str()),
            ("in".as_ref(), "pre".as_ref())
        );
    }

    #[test]
    fn sizes() {
        assert_eq!(opts(&["-b", "1K"]).n_units, 1024);
        assert_eq!(opts(&["-b", "1KB"]).n_units, 1000);
        assert_eq!(opts(&["--bytes=1KiB"]).n_units, 1024);
        assert_eq!(opts(&["-b", "99999999999999999999"]).n_units, i64::MAX);
        assert_eq!(opts(&["-b", "1Q"]).n_units, i64::MAX);
        assert_eq!(opts(&["-b", " +5"]).n_units, 5);
        assert_eq!(opts(&["-C", "2k"]).split_type, SplitType::ByteLines);
        assert_eq!(fatal(&["-b", "-5"]), "invalid number of bytes: '-5'");
        assert_eq!(fatal(&["-b", "0"]), "invalid number of bytes: '0'");
        assert_eq!(fatal(&["-l", "1k"]), "invalid number of lines: '1k'");
        assert_eq!(fatal(&["-C", "0"]), "invalid number of lines: '0'");
        assert_eq!(
            fatal(&["-b", "99999999999999999999x"]),
            "invalid number of bytes: '99999999999999999999x': Numerical result out of range"
        );
        assert_eq!(
            fatal(&["-l", "-99999999999999999999"]),
            "invalid number of lines: '-99999999999999999999': Numerical result out of range"
        );
        assert_eq!(
            usage_msg(&["-b", "1", "-l", "1"]),
            "cannot split in more than one way"
        );
    }

    #[test]
    fn chunks() {
        let o = opts(&["-n", "3"]);
        assert_eq!(
            (o.split_type, o.k_units, o.n_units),
            (SplitType::ChunkBytes, 0, 3)
        );
        let o = opts(&["-n", " l/2/5"]);
        assert_eq!(
            (o.split_type, o.k_units, o.n_units),
            (SplitType::ChunkLines, 2, 5)
        );
        let o = opts(&["-n", "r/4"]);
        assert_eq!(
            (o.split_type, o.k_units, o.n_units),
            (SplitType::RoundRobin, 0, 4)
        );
        assert_eq!(fatal(&["-n", "3/2"]), "invalid chunk number: '3'");
        assert_eq!(fatal(&["-n", "0/2"]), "invalid chunk number: '0'");
        assert_eq!(fatal(&["-n", "1/x"]), "invalid number of chunks: 'x'");
        assert_eq!(fatal(&["-n", "2/3/4"]), "invalid number of chunks: '3/4'");
        assert_eq!(fatal(&["-n", "/3"]), "invalid number of chunks: '/3'");
        assert_eq!(fatal(&["-n", "r/0"]), "invalid number of chunks: '0'");
        assert_eq!(
            fatal(&["-n", "99999999999999999999/1"]),
            "invalid number of chunks: '99999999999999999999/1': Numerical result out of range"
        );
        assert_eq!(opts(&["-n", "1/99999999999999999999"]).n_units, i64::MAX);
    }

    #[test]
    fn digits() {
        assert_eq!(opts(&["-12"]).n_units, 12);
        assert_eq!(opts(&["-12", "-3"]).n_units, 3);
        assert_eq!(opts(&["-1x2"]).n_units, 12);
        // 前にオペランドがあると、同じ要素の数字でも別の要素とみなされる (GNU の optind)
        assert_eq!(opts(&["f", "-12"]).n_units, 2);
        assert_eq!(opts(&["-99999999999999999999"]).n_units, i64::MAX);
        assert_eq!(usage_msg(&["-0"]), "invalid number of lines: '0'");
        assert_eq!(
            usage_msg(&["-5", "-b", "1"]),
            "cannot split in more than one way"
        );
        assert_eq!(
            usage_msg(&["-b", "1", "-5"]),
            "cannot split in more than one way"
        );
    }

    #[test]
    fn suffixes() {
        let o = opts(&["-d"]);
        assert_eq!(o.suffix_alphabet, DIGITS);
        let o = opts(&["--numeric-suffixes=007"]);
        assert_eq!(o.numeric_suffix_start.as_deref(), Some(&b"7"[..]));
        assert!(!o.suffix_auto);
        assert_eq!(
            opts(&["--hex-suffixes=00"]).numeric_suffix_start.as_deref(),
            Some(&b"0"[..])
        );
        assert_eq!(
            usage_msg(&["--numeric-suffixes=1a"]),
            "'1a': invalid start value for numerical suffix"
        );
        assert_eq!(
            usage_msg(&["--hex-suffixes=g"]),
            "'g': invalid start value for hexadecimal suffix"
        );
        assert_eq!(
            usage_msg(&["-a", "1", "--numeric-suffixes=123"]),
            "numerical suffix start value is too large for the suffix length"
        );
        assert_eq!(
            fatal(&["-a", "1", "-n", "30"]),
            "the suffix length needs to be at least 2"
        );
        assert_eq!(opts(&["-n", "30"]).suffix_length, 2);
        assert_eq!(opts(&["-n", "1000"]).suffix_length, 3);
        assert_eq!(opts(&["-d", "-n", "1000"]).suffix_length, 3);
        assert_eq!(opts(&["-d", "-n", "1001"]).suffix_length, 4);
        assert_eq!(fatal(&["-a", "x"]), "invalid suffix length: 'x'");
        assert_eq!(
            fatal(&["-a", "-1"]),
            "invalid suffix length: '-1': Numerical result out of range"
        );
        assert_eq!(
            fatal(&["-a", "99999999999999999999"]),
            "invalid suffix length: '99999999999999999999': Value too large for defined data type"
        );
        assert_eq!(
            usage_msg(&["--additional-suffix=a/b"]),
            "invalid suffix 'a/b', contains directory separator"
        );
    }

    #[test]
    fn separators_and_misc() {
        assert_eq!(opts(&["-t", "\\0"]).eolchar, 0);
        assert_eq!(opts(&["-t", "a", "-t", "a"]).eolchar, b'a');
        assert_eq!(fatal(&["-t", ""]), "empty record separator");
        assert_eq!(fatal(&["-t", "ab"]), "multi-character separator 'ab'");
        assert_eq!(
            fatal(&["-t", "a", "-t", "b"]),
            "multiple separator characters specified"
        );
        assert_eq!(
            usage_msg(&["-n", "1/2", "--filter=cat"]),
            "--filter does not process a chunk extracted to stdout"
        );
        assert_eq!(usage_msg(&["a", "b", "c"]), "extra operand 'c'");
        assert_eq!(
            fatal(&["---io-blksize=0"]),
            "invalid IO block size: '0': Numerical result out of range"
        );
        assert_eq!(run(&["--hel"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
    }

    #[test]
    fn signed_parse() {
        let r = xstrtoimax(b"-8E", Some(MULTIPLIERS));
        assert_eq!((r.value, r.status), (i64::MIN, Status::Ok));
        let r = xstrtoimax(b"9223372036854775808", Some(""));
        assert_eq!(
            (r.value, r.status, r.digits_overflow),
            (i64::MAX, Status::Overflow, true)
        );
        let r = xstrtoimax(b"12/3", Some(""));
        assert_eq!(
            (r.value, r.status, r.end),
            (12, Status::InvalidSuffixChar, 2)
        );
        let r = xstrtoimax(b"K", Some(MULTIPLIERS));
        assert_eq!((r.value, r.status), (1024, Status::Ok));
        assert_eq!(xstrtoimax(b"-+5", Some("")).status, Status::Invalid);
        assert_eq!(xstrtoimax(b"", Some("")).status, Status::Invalid);
    }
}
