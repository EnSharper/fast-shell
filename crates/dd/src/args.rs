//! コマンドライン引数の解析 (GNU coreutils 9.4 の dd.c の `scanargs` と同じ解釈)。
//!
//! - オプションは `--help` と `--version` だけ (GNU の `parse_gnu_standard_options_only`)。
//!   getopt は 1 回だけ呼ばれるので、最初に見つかったオプション (または引数の誤り) だけを扱う。
//! - それ以外の引数は `名前=値` のオペランド。数値は GNU の `parse_integer` と同じく
//!   `fsh_common::xstrtol` で解析し、`B` (バイト単位) と `x` (乗算) を扱う。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::{locale_quote, locale_quote_bytes, shell_quote, Style};
use fsh_common::xstrtol::{self, Status, EOVERFLOW_MESSAGE};

/// 既定のブロックサイズ (GNU の `DEFAULT_BLOCKSIZE`)。
pub const DEFAULT_BLOCKSIZE: usize = 512;

/// `conv=` の変換 (GNU の `C_*` と同じ値)。
pub mod conv {
    pub const ASCII: u32 = 0o1;
    pub const EBCDIC: u32 = 0o2;
    pub const IBM: u32 = 0o4;
    pub const BLOCK: u32 = 0o10;
    pub const UNBLOCK: u32 = 0o20;
    pub const LCASE: u32 = 0o40;
    pub const UCASE: u32 = 0o100;
    pub const SWAB: u32 = 0o200;
    pub const NOERROR: u32 = 0o400;
    pub const NOTRUNC: u32 = 0o1000;
    pub const SYNC: u32 = 0o2000;
    /// 入力と出力に別のバッファを使い、部分的な入力ブロックをまとめる。
    pub const TWOBUFS: u32 = 0o4000;
    pub const NOCREAT: u32 = 0o10000;
    pub const EXCL: u32 = 0o20000;
    pub const FDATASYNC: u32 = 0o40000;
    pub const FSYNC: u32 = 0o100000;
    pub const SPARSE: u32 = 0o200000;
}

/// `iflag=` / `oflag=` のフラグ (OS の `O_*` とは独立したビット。開くときに変換する)。
pub mod flag {
    pub const APPEND: u32 = 1 << 0;
    pub const BINARY: u32 = 1 << 1;
    pub const CIO: u32 = 1 << 2;
    pub const DIRECT: u32 = 1 << 3;
    pub const DIRECTORY: u32 = 1 << 4;
    pub const DSYNC: u32 = 1 << 5;
    pub const NOATIME: u32 = 1 << 6;
    pub const NOCACHE: u32 = 1 << 7;
    pub const NOCTTY: u32 = 1 << 8;
    pub const NOFOLLOW: u32 = 1 << 9;
    pub const NOLINKS: u32 = 1 << 10;
    pub const NONBLOCK: u32 = 1 << 11;
    pub const SYNC: u32 = 1 << 12;
    pub const TEXT: u32 = 1 << 13;
    pub const FULLBLOCK: u32 = 1 << 14;
    pub const COUNT_BYTES: u32 = 1 << 15;
    pub const SKIP_BYTES: u32 = 1 << 16;
    pub const SEEK_BYTES: u32 = 1 << 17;

    /// この OS で使えるフラグ (GNU では値が 0 の `O_*` は不正なフラグになる)。
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub const SUPPORTED: u32 = APPEND
        | DIRECT
        | DIRECTORY
        | DSYNC
        | NOATIME
        | NOCACHE
        | NOCTTY
        | NOFOLLOW
        | NONBLOCK
        | SYNC
        | FULLBLOCK
        | COUNT_BYTES
        | SKIP_BYTES
        | SEEK_BYTES;
    /// この OS で使えるフラグ (GNU では値が 0 の `O_*` は不正なフラグになる)。
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
    pub const SUPPORTED: u32 = APPEND
        | DIRECTORY
        | DSYNC
        | NOCACHE
        | NOCTTY
        | NOFOLLOW
        | NONBLOCK
        | SYNC
        | FULLBLOCK
        | COUNT_BYTES
        | SKIP_BYTES
        | SEEK_BYTES;
    /// この OS で使えるフラグ (GNU では値が 0 の `O_*` は不正なフラグになる)。
    #[cfg(windows)]
    pub const SUPPORTED: u32 =
        APPEND | BINARY | TEXT | NOCACHE | FULLBLOCK | COUNT_BYTES | SKIP_BYTES | SEEK_BYTES;
}

/// `status=` の水準。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StatusLevel {
    None = 1,
    Noxfer = 2,
    Default = 3,
    Progress = 4,
}

const CONVERSIONS: &[(&str, u32)] = &[
    ("ascii", conv::ASCII | conv::UNBLOCK | conv::TWOBUFS),
    ("ebcdic", conv::EBCDIC | conv::BLOCK | conv::TWOBUFS),
    ("ibm", conv::IBM | conv::BLOCK | conv::TWOBUFS),
    ("block", conv::BLOCK | conv::TWOBUFS),
    ("unblock", conv::UNBLOCK | conv::TWOBUFS),
    ("lcase", conv::LCASE | conv::TWOBUFS),
    ("ucase", conv::UCASE | conv::TWOBUFS),
    ("sparse", conv::SPARSE),
    ("swab", conv::SWAB | conv::TWOBUFS),
    ("noerror", conv::NOERROR),
    ("nocreat", conv::NOCREAT),
    ("excl", conv::EXCL),
    ("notrunc", conv::NOTRUNC),
    ("sync", conv::SYNC),
    ("fdatasync", conv::FDATASYNC),
    ("fsync", conv::FSYNC),
];

const FLAGS: &[(&str, u32)] = &[
    ("append", flag::APPEND),
    ("binary", flag::BINARY),
    ("cio", flag::CIO),
    ("direct", flag::DIRECT),
    ("directory", flag::DIRECTORY),
    ("dsync", flag::DSYNC),
    ("noatime", flag::NOATIME),
    ("nocache", flag::NOCACHE),
    ("noctty", flag::NOCTTY),
    ("nofollow", flag::NOFOLLOW),
    ("nolinks", flag::NOLINKS),
    ("nonblock", flag::NONBLOCK),
    ("sync", flag::SYNC),
    ("text", flag::TEXT),
    ("fullblock", flag::FULLBLOCK),
    ("count_bytes", flag::COUNT_BYTES),
    ("skip_bytes", flag::SKIP_BYTES),
    ("seek_bytes", flag::SEEK_BYTES),
];

const STATUSES: &[(&str, u32)] = &[
    ("none", StatusLevel::None as u32),
    ("noxfer", StatusLevel::Noxfer as u32),
    ("progress", StatusLevel::Progress as u32),
];

/// 解析済みの設定 (GNU の大域変数に当たる)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// `if=` (無ければ標準入力)。
    pub input_file: Option<OsString>,
    /// `of=` (無ければ標準出力)。
    pub output_file: Option<OsString>,
    pub input_blocksize: usize,
    pub output_blocksize: usize,
    /// `cbs=` (0 なら block・unblock を行わない)。
    pub conversion_blocksize: usize,
    pub skip_records: i64,
    pub skip_bytes: i64,
    pub seek_records: i64,
    pub seek_bytes: i64,
    /// コピーするレコード数 (既定は `i64::MAX`)。
    pub max_records: i64,
    /// `max_records` に加えてコピーするバイト数。
    pub max_bytes: i64,
    /// `conv=` のビット集合 ([`conv`])。
    pub conversions: u32,
    /// `iflag=` のビット集合 ([`flag`]。`fullblock`・`nocache` は取り除いてある)。
    pub input_flags: u32,
    /// `oflag=` のビット集合 ([`flag`]。`nocache` は取り除いてある)。
    pub output_flags: u32,
    pub status: StatusLevel,
    /// 部分的な読み込みを警告するか。
    pub warn_partial_read: bool,
    /// `iflag=fullblock`。
    pub fullblock: bool,
    pub i_nocache: bool,
    pub o_nocache: bool,
    pub i_nocache_eof: bool,
    pub o_nocache_eof: bool,
}

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run(Box<Settings>),
    Help,
    Version,
}

/// 引数のエラー。
#[derive(Debug, PartialEq, Eq)]
pub enum ArgError {
    /// 使い方の誤り (`Try 'dd --help' ...` を続けて表示する)。
    Usage(String),
    /// 数値の誤り等 (メッセージだけを表示する)。
    Fatal(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Help,
    Version,
}

const LONG_OPTS: [LongOpt<Opt>; 2] = [
    LongOpt {
        name: "help",
        has_arg: HasArg::No,
        id: Opt::Help,
    },
    LongOpt {
        name: "version",
        has_arg: HasArg::No,
        id: Opt::Version,
    },
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `warn` には解析中の警告 (`0x` の乗数の警告。GNU の `diagnose`) を渡す。
pub fn parse<I>(
    args: I,
    posixly_correct: bool,
    utf8: bool,
    warn: &mut dyn FnMut(&str),
) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let shorts: &[ShortOpt<Opt>] = &[];
    let parser = Parser::new(args, shorts, &LONG_OPTS, posixly_correct);
    let mut operands = Vec::new();
    for arg in parser {
        match arg {
            Ok(Arg::Operand(s)) => operands.push(s),
            // GNU は getopt を 1 回だけ呼ぶため、最初のオプションだけを扱う
            Ok(Arg::Opt(Opt::Help, _)) => return Ok(Command::Help),
            Ok(Arg::Opt(Opt::Version, _)) => return Ok(Command::Version),
            Err(UsageError(msg)) => return Err(ArgError::Usage(msg)),
        }
    }
    scan_operands(&operands, utf8, warn).map(|s| Command::Run(Box::new(s)))
}

/// `str` が `pattern` か `pattern` + `delim` + ... の形か (GNU の `operand_matches`)。
fn operand_matches(s: &[u8], pattern: &[u8], delim: u8) -> bool {
    s.starts_with(pattern) && s.get(pattern.len()).is_none_or(|&c| c == delim)
}

/// `conv=` 等の値を解釈する (GNU の `parse_symbols`)。
fn parse_symbols(
    s: &[u8],
    table: &[(&str, u32)],
    supported: u32,
    exclusive: bool,
    error_msg: &str,
    utf8: bool,
) -> Result<u32, ArgError> {
    let mut value = 0;
    for word in s.split(|&c| c == b',') {
        let found = table
            .iter()
            .find(|&&(name, v)| name.as_bytes() == word && v & supported != 0);
        let Some(&(_, v)) = found else {
            return Err(ArgError::Usage(format!(
                "{error_msg}: {}",
                locale_quote_bytes(word, utf8)
            )));
        };
        if exclusive {
            value = v;
        } else {
            value |= v;
        }
    }
    Ok(value)
}

/// GNU の `strtol_error` のうち `parse_integer` が扱う部分。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NumStatus {
    Ok,
    Overflow,
    InvalidSuffixChar,
    InvalidSuffixCharWithOverflow,
    Invalid,
}

impl NumStatus {
    fn from_status(s: Status) -> NumStatus {
        match s {
            Status::Ok => NumStatus::Ok,
            Status::Overflow => NumStatus::Overflow,
            Status::InvalidSuffixChar => NumStatus::InvalidSuffixChar,
            Status::InvalidSuffixCharWithOverflow => NumStatus::InvalidSuffixCharWithOverflow,
            Status::Invalid => NumStatus::Invalid,
        }
    }

    /// `e & ~LONGINT_OVERFLOW`。
    fn without_overflow(self) -> NumStatus {
        match self {
            NumStatus::Overflow => NumStatus::Ok,
            NumStatus::InvalidSuffixCharWithOverflow => NumStatus::InvalidSuffixChar,
            s => s,
        }
    }

    fn has_overflow(self) -> bool {
        matches!(
            self,
            NumStatus::Overflow | NumStatus::InvalidSuffixCharWithOverflow
        )
    }
}

/// 数値の接尾辞 (GNU の `"bcEGkKMPQRTwYZ0"`)。
const NUM_SUFFIXES: &str = "bcEGkKMPQRTwYZ0";

/// GNU の `parse_integer`。値と状態を返す (状態が `Overflow` なら値は `i64::MAX`)。
fn parse_integer(s: &[u8], utf8: bool, warn: &mut dyn FnMut(&str)) -> (i64, NumStatus) {
    let parsed = xstrtol::xstrtoumax(s, Some(NUM_SUFFIXES));
    let n = parsed.value;
    let mut e = NumStatus::from_status(parsed.status);
    let mut suffix = parsed.end;
    let at = |i: usize| s.get(i).copied().unwrap_or(0);

    if e.without_overflow() == NumStatus::InvalidSuffixChar
        && at(suffix) == b'B'
        && suffix > 0
        && at(suffix - 1) != b'B'
    {
        suffix += 1;
        if at(suffix) == 0 {
            // e &= ~LONGINT_INVALID_SUFFIX_CHAR
            e = if e.has_overflow() {
                NumStatus::Overflow
            } else {
                NumStatus::Ok
            };
        }
    }

    if e.without_overflow() == NumStatus::InvalidSuffixChar && at(suffix) == b'x' {
        let (o, f) = parse_integer(&s[suffix + 1..], utf8, warn);
        if f.without_overflow() != NumStatus::Ok {
            return (0, f);
        }
        let product = i64::try_from(n)
            .ok()
            .and_then(|n| n.checked_mul(o))
            .or_else(|| (o == 0).then_some(0));
        match product {
            Some(r) if !(r != 0 && (e.has_overflow() || f.has_overflow())) => {
                if r == 0 && s.starts_with(b"0x") {
                    warn(&format!(
                        "warning: {} is a zero multiplier; use {} if that is intended",
                        locale_quote("0x", utf8),
                        locale_quote("00x", utf8)
                    ));
                }
                (r, NumStatus::Ok)
            }
            _ => (i64::MAX, NumStatus::Overflow),
        }
    } else if let Ok(r) = i64::try_from(n) {
        (r, e)
    } else {
        (i64::MAX, NumStatus::Overflow)
    }
}

/// オペランドを解釈する (GNU の `scanargs`)。
fn scan_operands(
    operands: &[OsString],
    utf8: bool,
    warn: &mut dyn FnMut(&str),
) -> Result<Settings, ArgError> {
    let mut input_file = None;
    let mut output_file = None;
    let mut input_blocksize: usize = 0;
    let mut output_blocksize: usize = 0;
    let mut conversion_blocksize: usize = 0;
    let mut blocksize: usize = 0;
    let mut count = i64::MAX;
    let mut skip: i64 = 0;
    let mut seek: i64 = 0;
    let (mut count_b, mut skip_b, mut seek_b) = (false, false, false);
    let mut conversions = 0;
    let mut input_flags = 0;
    let mut output_flags = 0;
    let mut status = StatusLevel::Default;

    let unrecognized = |name: &[u8]| {
        ArgError::Usage(format!(
            "unrecognized operand {}",
            shell_quote(name, Style::Always, utf8)
        ))
    };

    // ブロックサイズの上限 (GNU の MIN (IDX_MAX - 1, MIN (SSIZE_MAX, OFF_T_MAX)))
    let max_blocksize = (isize::MAX - 1) as u64;

    for operand in operands {
        let name_os = osstr::to_bytes(operand);
        let name: &[u8] = &name_os;
        let Some(eq) = name.iter().position(|&c| c == b'=') else {
            return Err(unrecognized(name));
        };
        let val = &name[eq + 1..];
        let is = |n: &str| operand_matches(name, n.as_bytes(), b'=');

        if is("if") {
            input_file = Some(osstr::from_bytes(val));
        } else if is("of") {
            output_file = Some(osstr::from_bytes(val));
        } else if is("conv") {
            conversions |= parse_symbols(
                val,
                CONVERSIONS,
                u32::MAX,
                false,
                "invalid conversion",
                utf8,
            )?;
        } else if is("iflag") {
            input_flags |= parse_symbols(
                val,
                FLAGS,
                flag::SUPPORTED,
                false,
                "invalid input flag",
                utf8,
            )?;
        } else if is("oflag") {
            output_flags |= parse_symbols(
                val,
                FLAGS,
                flag::SUPPORTED,
                false,
                "invalid output flag",
                utf8,
            )?;
        } else if is("status") {
            let v = parse_symbols(val, STATUSES, u32::MAX, true, "invalid status level", utf8)?;
            status = match v {
                1 => StatusLevel::None,
                2 => StatusLevel::Noxfer,
                _ => StatusLevel::Progress,
            };
        } else {
            let (n, mut invalid) = parse_integer(val, utf8, warn);
            let has_b = val.contains(&b'B');
            let mut n_min: i64 = 0;
            let mut n_max: u64 = i64::MAX as u64;
            enum Target {
                Ibs,
                Obs,
                Bs,
                Cbs,
                None,
            }
            let mut target = Target::None;
            if is("ibs") {
                n_min = 1;
                n_max = max_blocksize;
                target = Target::Ibs;
            } else if is("obs") {
                n_min = 1;
                n_max = max_blocksize;
                target = Target::Obs;
            } else if is("bs") {
                n_min = 1;
                n_max = max_blocksize;
                target = Target::Bs;
            } else if is("cbs") {
                n_min = 1;
                n_max = isize::MAX as u64;
                target = Target::Cbs;
            } else if is("skip") || is("iseek") {
                skip = n;
                skip_b = has_b;
            } else if operand_matches(
                &name[usize::from(name.first() == Some(&b'o'))..],
                b"seek",
                b'=',
            ) {
                seek = n;
                seek_b = has_b;
            } else if is("count") {
                count = n;
                count_b = has_b;
            } else {
                return Err(unrecognized(name));
            }

            if n < n_min {
                invalid = NumStatus::Invalid;
            } else if n_max < n as u64 {
                invalid = NumStatus::Overflow;
            }

            if invalid != NumStatus::Ok {
                let mut msg = format!("invalid number: {}", shell_quote(val, Style::Always, utf8));
                if invalid == NumStatus::Overflow {
                    msg.push_str(": ");
                    msg.push_str(EOVERFLOW_MESSAGE);
                }
                return Err(ArgError::Fatal(msg));
            }
            // n は n_min 以上 n_max 以下 (isize::MAX 以下) なので usize に収まる
            let size = n as usize;
            match target {
                Target::Ibs => input_blocksize = size,
                Target::Obs => output_blocksize = size,
                Target::Bs => blocksize = size,
                Target::Cbs => conversion_blocksize = size,
                Target::None => {}
            }
        }
    }

    if blocksize != 0 {
        input_blocksize = blocksize;
        output_blocksize = blocksize;
    } else {
        // POSIX では bs= が無ければ部分的な読み込みを obs にまとめる
        conversions |= conv::TWOBUFS;
    }
    if input_blocksize == 0 {
        input_blocksize = DEFAULT_BLOCKSIZE;
    }
    if output_blocksize == 0 {
        output_blocksize = DEFAULT_BLOCKSIZE;
    }
    if conversion_blocksize == 0 {
        conversions &= !(conv::BLOCK | conv::UNBLOCK);
    }

    if output_flags & flag::FULLBLOCK != 0 {
        return Err(ArgError::Usage(format!(
            "invalid output flag: {}",
            locale_quote("fullblock", utf8)
        )));
    }

    let ibs = input_blocksize as i64;
    let obs = output_blocksize as i64;
    let (mut skip_records, mut skip_bytes) = (0, 0);
    if skip_b {
        input_flags |= flag::SKIP_BYTES;
    }
    if input_flags & flag::SKIP_BYTES != 0 && skip != 0 {
        skip_records = skip / ibs;
        skip_bytes = skip % ibs;
    } else if skip != 0 {
        skip_records = skip;
    }

    let (mut max_records, mut max_bytes) = (i64::MAX, 0);
    if count_b {
        input_flags |= flag::COUNT_BYTES;
    }
    if input_flags & flag::COUNT_BYTES != 0 && count != i64::MAX {
        max_records = count / ibs;
        max_bytes = count % ibs;
    } else if count != i64::MAX {
        max_records = count;
    }

    let (mut seek_records, mut seek_bytes) = (0, 0);
    if seek_b {
        output_flags |= flag::SEEK_BYTES;
    }
    if output_flags & flag::SEEK_BYTES != 0 && seek != 0 {
        seek_records = seek / obs;
        seek_bytes = seek % obs;
    } else if seek != 0 {
        seek_records = seek;
    }

    let fullblock = input_flags & flag::FULLBLOCK != 0;
    let warn_partial_read = conversions & conv::TWOBUFS == 0
        && !fullblock
        && (skip_records != 0
            || (0 < max_records && max_records < i64::MAX)
            || (input_flags | output_flags) & flag::DIRECT != 0);
    input_flags &= !flag::FULLBLOCK;

    let multiple = |v: u32| v & v.wrapping_sub(1) != 0;
    let fatal = |m: &str| Err(ArgError::Fatal(m.to_owned()));
    if multiple(conversions & (conv::ASCII | conv::EBCDIC | conv::IBM)) {
        return fatal("cannot combine any two of {ascii,ebcdic,ibm}");
    }
    if multiple(conversions & (conv::BLOCK | conv::UNBLOCK)) {
        return fatal("cannot combine block and unblock");
    }
    if multiple(conversions & (conv::LCASE | conv::UCASE)) {
        return fatal("cannot combine lcase and ucase");
    }
    if multiple(conversions & (conv::EXCL | conv::NOCREAT)) {
        return fatal("cannot combine excl and nocreat");
    }
    if multiple(input_flags & (flag::DIRECT | flag::NOCACHE))
        || multiple(output_flags & (flag::DIRECT | flag::NOCACHE))
    {
        return fatal("cannot combine direct and nocache");
    }

    let (mut i_nocache, mut i_nocache_eof, mut o_nocache, mut o_nocache_eof) =
        (false, false, false, false);
    if input_flags & flag::NOCACHE != 0 {
        i_nocache = true;
        i_nocache_eof = max_records == 0 && max_bytes == 0;
        input_flags &= !flag::NOCACHE;
    }
    if output_flags & flag::NOCACHE != 0 {
        o_nocache = true;
        o_nocache_eof = max_records == 0 && max_bytes == 0;
        output_flags &= !flag::NOCACHE;
    }

    Ok(Settings {
        input_file,
        output_file,
        input_blocksize,
        output_blocksize,
        conversion_blocksize,
        skip_records,
        skip_bytes,
        seek_records,
        seek_bytes,
        max_records,
        max_bytes,
        conversions,
        input_flags,
        output_flags,
        status,
        warn_partial_read,
        fullblock,
        i_nocache,
        o_nocache,
        i_nocache_eof,
        o_nocache_eof,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn num(s: &str) -> (i64, NumStatus, Vec<String>) {
        let mut warnings = Vec::new();
        let (n, e) = parse_integer(s.as_bytes(), false, &mut |w| warnings.push(w.to_owned()));
        (n, e, warnings)
    }

    fn run(args: &[&str]) -> Result<Settings, ArgError> {
        let args = args.iter().map(OsString::from);
        match parse(args, false, false, &mut |_| {})? {
            Command::Run(s) => Ok(*s),
            c => panic!("{c:?}"),
        }
    }

    #[test]
    fn integers() {
        assert_eq!(num("12").0, 12);
        assert_eq!(num("1k").0, 1024);
        assert_eq!(num("1kB").0, 1000);
        assert_eq!(num("2w").0, 4);
        assert_eq!(num("3c").0, 3);
        assert_eq!(num("1b").0, 512);
        assert_eq!(num("1xM").0, 1 << 20);
        assert_eq!(num("2x3x4").0, 24);
        assert_eq!(num("5B").0, 5);
        assert_eq!(num("2Bx3").0, 6);
        assert_eq!(num("1kBB").1, NumStatus::InvalidSuffixChar);
        assert_eq!(num("BB").1, NumStatus::Invalid);
        assert_eq!(num("1x").1, NumStatus::Invalid);
        assert_eq!(num("-1").1, NumStatus::Invalid);
        assert_eq!(num("1Q"), (i64::MAX, NumStatus::Overflow, vec![]));
        assert_eq!(num("99999999999999999999").1, NumStatus::Overflow);
        assert_eq!(num("4611686018427387904x2").1, NumStatus::Overflow);
        assert_eq!(num("0x5").2.len(), 1);
        assert_eq!(num("0x5").0, 0);
        assert!(num("00x5").2.is_empty());
        assert_eq!(num("1x0x3").2.len(), 1);
    }

    #[test]
    fn operands() {
        let s = run(&["bs=4", "skip=3B", "count=10B", "seek=5"]).unwrap();
        assert_eq!((s.input_blocksize, s.output_blocksize), (4, 4));
        assert_eq!((s.skip_records, s.skip_bytes), (0, 3));
        assert_eq!((s.max_records, s.max_bytes), (2, 2));
        assert_eq!((s.seek_records, s.seek_bytes), (5, 0));
        assert_eq!(s.conversions & conv::TWOBUFS, 0);
        assert!(s.warn_partial_read);

        let s = run(&["oseek=2", "iseek=1", "conv=ucase,notrunc"]).unwrap();
        assert_eq!((s.seek_records, s.skip_records), (2, 1));
        assert_ne!(s.conversions & conv::UCASE, 0);
        assert_eq!(s.input_blocksize, DEFAULT_BLOCKSIZE);

        assert_eq!(
            run(&["foo"]),
            Err(ArgError::Usage("unrecognized operand 'foo'".into()))
        );
        assert_eq!(
            run(&["conv=ucase,x"]),
            Err(ArgError::Usage("invalid conversion: 'x'".into()))
        );
        assert_eq!(
            run(&["bs=0"]),
            Err(ArgError::Fatal("invalid number: '0'".into()))
        );
        assert_eq!(
            run(&["conv=lcase,ucase"]),
            Err(ArgError::Fatal("cannot combine lcase and ucase".into()))
        );
    }
}
