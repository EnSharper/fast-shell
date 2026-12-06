//! コマンドライン引数の解析 (GNU 9.4 の `digest.c` と同じ規則)。
//!
//! `cksum` (`HASH_ALGO_CKSUM`) と単独のコマンド (`md5sum` 等) で、受け付けるオプションと
//! 組み合わせの検査が異なる。

use std::ffi::OsString;

use fsh_common::argmatch::xargmatch_exact;
pub use fsh_common::getopt::UsageError;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;
use fsh_common::xstrtol;

use crate::algo::{Algo, ALGORITHM_ARGS, BLAKE2B_MAX_BITS};
use crate::mode::Mode;

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub mode: Mode,
    pub algo: Algo,
    /// `-a` を指定したか (単独のコマンドでは常に真として扱う)。
    pub algorithm_specified: bool,
    /// ダイジェストのビット数 (`-l`。未指定ならアルゴリズムの既定値)。
    pub digest_bits: u64,
    pub check: bool,
    pub status_only: bool,
    pub warn: bool,
    pub quiet: bool,
    pub strict: bool,
    pub ignore_missing: bool,
    /// BSD 形式 (`ALGO (FILE) = DIGEST`) で出力するか。
    pub tagged: bool,
    /// 非 BSD 形式の 2 列目に `*` を付けるか (`--binary` / `--tag`)。
    pub binary: bool,
    pub base64: bool,
    pub raw: bool,
    /// 行の区切り (`-z` なら NUL)。
    pub delim: u8,
    pub debug: bool,
    /// ファイル名を 1 つ以上指定したか (`sysv`・`bsd`・`crc` の出力でファイル名を表示する)。
    pub files_given: bool,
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
    /// 使い方の誤り (`Try 'cksum --help' ...` 等を続けて表示する)。
    Usage(UsageError),
    /// メッセージ (1 行以上) だけを表示して終了する。
    Fatal(Vec<String>),
}

impl From<UsageError> for ArgError {
    fn from(e: UsageError) -> Self {
        ArgError::Usage(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Algorithm,
    Length,
    Binary,
    Check,
    Text,
    Warn,
    Zero,
    IgnoreMissing,
    Quiet,
    Status,
    Strict,
    Tag,
    Untagged,
    Base64,
    Debug,
    Raw,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"a:l:bctwz"`。
const SHORT_OPTS: [ShortOpt<Opt>; 7] = [
    short(b'a', HasArg::Required, Opt::Algorithm),
    short(b'l', HasArg::Required, Opt::Length),
    short(b'b', HasArg::No, Opt::Binary),
    short(b'c', HasArg::No, Opt::Check),
    short(b't', HasArg::No, Opt::Text),
    short(b'w', HasArg::No, Opt::Warn),
    short(b'z', HasArg::No, Opt::Zero),
];

/// 単独のコマンドの `"bctwz"`。
const STANDALONE_SHORT_OPTS: [ShortOpt<Opt>; 5] = [
    short(b'b', HasArg::No, Opt::Binary),
    short(b'c', HasArg::No, Opt::Check),
    short(b't', HasArg::No, Opt::Text),
    short(b'w', HasArg::No, Opt::Warn),
    short(b'z', HasArg::No, Opt::Zero),
];

/// `b2sum` の `"l:bctwz"`。
const B2SUM_SHORT_OPTS: [ShortOpt<Opt>; 6] = [
    short(b'l', HasArg::Required, Opt::Length),
    short(b'b', HasArg::No, Opt::Binary),
    short(b'c', HasArg::No, Opt::Check),
    short(b't', HasArg::No, Opt::Text),
    short(b'w', HasArg::No, Opt::Warn),
    short(b'z', HasArg::No, Opt::Zero),
];

/// `b2sum` の長いオプション (GNU と同じ並び)。単独のコマンドは先頭の `length` を除いたもの。
const B2SUM_LONG_OPTS: [LongOpt<Opt>; 13] = [
    long("length", HasArg::Required, Opt::Length),
    long("check", HasArg::No, Opt::Check),
    long("ignore-missing", HasArg::No, Opt::IgnoreMissing),
    long("quiet", HasArg::No, Opt::Quiet),
    long("status", HasArg::No, Opt::Status),
    long("warn", HasArg::No, Opt::Warn),
    long("strict", HasArg::No, Opt::Strict),
    long("tag", HasArg::No, Opt::Tag),
    long("zero", HasArg::No, Opt::Zero),
    long("binary", HasArg::No, Opt::Binary),
    long("text", HasArg::No, Opt::Text),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// `cksum` の長いオプション。GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 18] = [
    long("length", HasArg::Required, Opt::Length),
    long("check", HasArg::No, Opt::Check),
    long("ignore-missing", HasArg::No, Opt::IgnoreMissing),
    long("quiet", HasArg::No, Opt::Quiet),
    long("status", HasArg::No, Opt::Status),
    long("warn", HasArg::No, Opt::Warn),
    long("strict", HasArg::No, Opt::Strict),
    long("tag", HasArg::No, Opt::Tag),
    long("zero", HasArg::No, Opt::Zero),
    long("algorithm", HasArg::Required, Opt::Algorithm),
    long("base64", HasArg::No, Opt::Base64),
    long("debug", HasArg::No, Opt::Debug),
    long("raw", HasArg::No, Opt::Raw),
    long("untagged", HasArg::No, Opt::Untagged),
    long("binary", HasArg::No, Opt::Binary),
    long("text", HasArg::No, Opt::Text),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

fn usage(msg: &str) -> ArgError {
    ArgError::Usage(UsageError(msg.to_owned()))
}

fn fatal(msg: impl Into<String>) -> ArgError {
    ArgError::Fatal(vec![msg.into()])
}

/// `mode` のコマンドの引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のファイル名以降をすべてファイル名として扱う。
/// `utf8` はエラーメッセージの引用符の選択に使う。
pub fn parse<I>(mode: Mode, args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let cksum = mode == Mode::Cksum;
    let mut algo = mode.fixed_algo().unwrap_or(Algo::Crc);
    let mut algorithm_specified = !cksum;
    let mut digest_bits = 0u64;
    let mut length_str: Vec<u8> = Vec::new();
    let mut check = false;
    let mut status_only = false;
    let mut warn = false;
    let mut quiet = false;
    let mut strict = false;
    let mut ignore_missing = false;
    let mut tagged = cksum;
    // -1: 未指定、0: --text、1: --binary
    let mut binary: i8 = -1;
    let mut base64 = false;
    let mut raw = false;
    let mut delim = b'\n';
    let mut debug = false;
    let mut files = Vec::new();

    let (short_opts, long_opts): (&[ShortOpt<Opt>], &[LongOpt<Opt>]) = match mode {
        Mode::Cksum => (&SHORT_OPTS, &LONG_OPTS),
        Mode::B2sum => (&B2SUM_SHORT_OPTS, &B2SUM_LONG_OPTS),
        _ => (&STANDALONE_SHORT_OPTS, &B2SUM_LONG_OPTS[1..]),
    };
    for arg in Parser::new(args, short_opts, long_opts, posixly_correct) {
        match arg? {
            Arg::Operand(file) => files.push(file),
            Arg::Opt(opt, value) => {
                let value = value.map(|v| osstr::to_bytes(&v).into_owned());
                let value = value.as_deref().unwrap_or_default();
                match opt {
                    Opt::Algorithm => {
                        algo = xargmatch_exact("--algorithm", value, &ALGORITHM_ARGS, utf8)?;
                        algorithm_specified = true;
                    }
                    Opt::Length => {
                        digest_bits = xstrtol::xdectoumax(value, 0, u64::MAX, "").map_err(|e| {
                            fatal(xstrtol::error_message("invalid length", value, e, utf8))
                        })?;
                        length_str = value.to_vec();
                        if digest_bits % 8 != 0 {
                            return Err(ArgError::Fatal(vec![
                                format!("invalid length: {}", locale_quote_bytes(value, utf8)),
                                "length is not a multiple of 8".to_owned(),
                            ]));
                        }
                    }
                    Opt::Debug => debug = true,
                    Opt::Check => check = true,
                    Opt::Status => {
                        status_only = true;
                        warn = false;
                        quiet = false;
                    }
                    Opt::Binary => binary = 1,
                    Opt::Text => binary = 0,
                    Opt::Warn => {
                        status_only = false;
                        warn = true;
                        quiet = false;
                    }
                    Opt::IgnoreMissing => ignore_missing = true,
                    Opt::Quiet => {
                        status_only = false;
                        warn = false;
                        quiet = true;
                    }
                    Opt::Strict => strict = true,
                    Opt::Base64 => base64 = true,
                    Opt::Raw => raw = true,
                    Opt::Untagged => tagged = false,
                    Opt::Tag => {
                        tagged = true;
                        binary = 1;
                    }
                    Opt::Zero => delim = 0,
                    Opt::Help => return Ok(Command::Help),
                    Opt::Version => return Ok(Command::Version),
                }
            }
        }
    }

    if cksum && digest_bits != 0 && algo != Algo::Blake2b {
        return Err(fatal("--length is only supported with --algorithm=blake2b"));
    }
    if digest_bits > BLAKE2B_MAX_BITS {
        return Err(ArgError::Fatal(vec![
            format!("invalid length: {}", locale_quote_bytes(&length_str, utf8)),
            format!(
                "maximum digest length for {} is {BLAKE2B_MAX_BITS} bits",
                locale_quote_bytes(b"BLAKE2b", utf8)
            ),
        ]));
    }
    if digest_bits == 0 {
        digest_bits = algo.bits();
    }
    if cksum && check && algorithm_specified && matches!(algo, Algo::Bsd | Algo::Sysv | Algo::Crc) {
        return Err(fatal(
            "--check is not supported with --algorithm={bsd,sysv,crc}",
        ));
    }
    if base64 && raw {
        return Err(usage("--base64 and --raw are mutually exclusive"));
    }
    if tagged && binary == 0 {
        return Err(usage(if cksum {
            "--text mode is only supported with --untagged"
        } else {
            "--tag does not support --text mode"
        }));
    }
    if delim != b'\n' && check {
        return Err(usage(
            "the --zero option is not supported when verifying checksums",
        ));
    }
    if !cksum && tagged && check {
        return Err(usage(
            "the --tag option is meaningless when verifying checksums",
        ));
    }
    if binary >= 0 && check {
        return Err(usage(
            "the --binary and --text options are meaningless when verifying checksums",
        ));
    }
    if ignore_missing && !check {
        return Err(usage(
            "the --ignore-missing option is meaningful only when verifying checksums",
        ));
    }
    if status_only && !check {
        return Err(usage(
            "the --status option is meaningful only when verifying checksums",
        ));
    }
    if warn && !check {
        return Err(usage(
            "the --warn option is meaningful only when verifying checksums",
        ));
    }
    if quiet && !check {
        return Err(usage(
            "the --quiet option is meaningful only when verifying checksums",
        ));
    }
    if strict && !check {
        return Err(usage(
            "the --strict option is meaningful only when verifying checksums",
        ));
    }
    let files_given = !files.is_empty();
    if files.len() > 1 && raw {
        return Err(fatal(
            "the --raw option is not supported with multiple files",
        ));
    }

    Ok(Command::Run(Options {
        mode,
        algo,
        algorithm_specified,
        digest_bits,
        check,
        status_only,
        warn,
        quiet,
        strict,
        ignore_missing,
        tagged,
        binary: binary == 1,
        base64,
        raw,
        delim,
        debug,
        files_given,
        files,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, ArgError> {
        parse(Mode::Cksum, args.iter().map(OsString::from), false, false)
    }

    fn run_as(mode: Mode, args: &[&str]) -> Result<Command, ArgError> {
        parse(mode, args.iter().map(OsString::from), false, false)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn usage_err(args: &[&str]) -> String {
        match run(args) {
            Err(ArgError::Usage(UsageError(msg))) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn fatal_err(args: &[&str]) -> Vec<String> {
        match run(args) {
            Err(ArgError::Fatal(msg)) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn defaults() {
        let o = opts(&[]);
        assert_eq!(o.algo, Algo::Crc);
        assert!(o.tagged && !o.binary && !o.check && !o.files_given);
        assert_eq!(o.digest_bits, 32);
        assert_eq!(o.delim, b'\n');
    }

    #[test]
    fn algorithm_and_length() {
        let o = opts(&["-a", "blake2b", "-l", "256", "f"]);
        assert_eq!(o.algo, Algo::Blake2b);
        assert_eq!(o.digest_bits, 256);
        assert_eq!(o.files, ["f"]);
        assert_eq!(opts(&["-a", "sha256", "-l", "0"]).digest_bits, 256);
        assert!(usage_err(&["-a", "sha"]).starts_with("invalid argument 'sha' for '--algorithm'"));
        assert_eq!(
            fatal_err(&["-l", "12"]),
            ["invalid length: '12'", "length is not a multiple of 8"]
        );
        assert_eq!(
            fatal_err(&["-l", "16"]),
            ["--length is only supported with --algorithm=blake2b"]
        );
        assert_eq!(
            fatal_err(&["-a", "blake2b", "-l", "1024"]),
            [
                "invalid length: '1024'",
                "maximum digest length for 'BLAKE2b' is 512 bits"
            ]
        );
        assert_eq!(fatal_err(&["-l", "x"]), ["invalid length: 'x'"]);
    }

    #[test]
    fn tag_and_text() {
        let o = opts(&["--untagged", "-b"]);
        assert!(!o.tagged && o.binary);
        let o = opts(&["--tag", "--untagged"]);
        assert!(!o.tagged && o.binary);
        assert_eq!(
            usage_err(&["-t"]),
            "--text mode is only supported with --untagged"
        );
    }

    #[test]
    fn check_only_options() {
        assert_eq!(
            usage_err(&["--status"]),
            "the --status option is meaningful only when verifying checksums"
        );
        assert_eq!(
            usage_err(&["-c", "-z"]),
            "the --zero option is not supported when verifying checksums"
        );
        assert_eq!(
            usage_err(&["-c", "--tag"]),
            "the --binary and --text options are meaningless when verifying checksums"
        );
        let o = opts(&["-c", "--status", "-w"]);
        assert!(o.warn && !o.status_only);
        assert_eq!(
            fatal_err(&["-c", "-a", "crc"]),
            ["--check is not supported with --algorithm={bsd,sysv,crc}"]
        );
    }

    #[test]
    fn raw_and_base64() {
        assert_eq!(
            usage_err(&["--raw", "--base64"]),
            "--base64 and --raw are mutually exclusive"
        );
        assert_eq!(
            fatal_err(&["--raw", "a", "b"]),
            ["the --raw option is not supported with multiple files"]
        );
    }

    #[test]
    fn standalone() {
        let Ok(Command::Run(o)) = run_as(Mode::Sha256sum, &["f"]) else {
            panic!()
        };
        assert_eq!(o.algo, Algo::Sha256);
        assert!(!o.tagged && !o.binary && o.algorithm_specified);
        assert_eq!(o.digest_bits, 256);
        // cksum だけのオプションは無い
        assert!(matches!(
            run_as(Mode::Md5sum, &["-a", "md5"]),
            Err(ArgError::Usage(_))
        ));
        assert!(matches!(
            run_as(Mode::Md5sum, &["-l", "8"]),
            Err(ArgError::Usage(_))
        ));
        assert!(matches!(
            run_as(Mode::Md5sum, &["--untagged"]),
            Err(ArgError::Usage(_))
        ));
        assert_eq!(
            run_as(Mode::Md5sum, &["--tag", "-t"]),
            Err(usage("--tag does not support --text mode"))
        );
        assert_eq!(
            run_as(Mode::Md5sum, &["--tag", "-c"]),
            Err(usage(
                "the --tag option is meaningless when verifying checksums"
            ))
        );
        let Ok(Command::Run(o)) = run_as(Mode::B2sum, &["-l", "128"]) else {
            panic!()
        };
        assert_eq!(o.digest_bits, 128);
        let Ok(Command::Run(o)) = run_as(Mode::B2sum, &["-l", "0"]) else {
            panic!()
        };
        assert_eq!(o.digest_bits, 512);
        assert_eq!(
            run_as(Mode::B2sum, &["-l", "520"]),
            Err(ArgError::Fatal(vec![
                "invalid length: '520'".to_owned(),
                "maximum digest length for 'BLAKE2b' is 512 bits".to_owned()
            ]))
        );
    }

    #[test]
    fn help_and_version() {
        assert_eq!(run(&["--help", "-a", "x"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
    }
}
