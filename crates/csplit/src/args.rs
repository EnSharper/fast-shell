//! コマンドライン引数の解析 (GNU coreutils 9.4 の csplit.c と同じ解釈)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;

use crate::num;

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// 出力ファイル名の接頭辞 (`-f`)。既定は `xx`。
    pub prefix: Vec<u8>,
    /// 出力ファイル名の接尾辞の書式 (`-b`)。
    pub suffix: Option<Vec<u8>>,
    /// 番号の桁数 (`-n`)。既定は 2。
    pub digits: usize,
    /// エラー時に出力ファイルを消さない (`-k`)。
    pub keep_files: bool,
    /// 各ファイルのバイト数を表示しない (`-s` / `-q`)。
    pub quiet: bool,
    /// 空の出力ファイルを消す (`-z`)。
    pub elide_empty: bool,
    /// 一致した行 (行番号のパターンではその行) を出力しない (`--suppress-matched`)。
    pub suppress_matched: bool,
    /// オペランド (入力ファイルとパターン)。
    pub operands: Vec<OsString>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            prefix: b"xx".to_vec(),
            suffix: None,
            digits: 2,
            keep_files: false,
            quiet: false,
            elide_empty: false,
            suppress_matched: false,
            operands: Vec::new(),
        }
    }
}

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run(Options),
    Help,
    Version,
    /// `-n` の値が不正 (GNU はその場でメッセージを出して終了する。`Try ...` は付かない)。
    Fatal(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Digits,
    Quiet,
    Silent,
    KeepFiles,
    ElideEmpty,
    Prefix,
    SuffixFormat,
    SuppressMatched,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"f:b:kn:sqz"`。
const SHORT_OPTS: [ShortOpt<Opt>; 7] = [
    short(b'f', HasArg::Required, Opt::Prefix),
    short(b'b', HasArg::Required, Opt::SuffixFormat),
    short(b'k', HasArg::No, Opt::KeepFiles),
    short(b'n', HasArg::Required, Opt::Digits),
    short(b's', HasArg::No, Opt::Silent),
    short(b'q', HasArg::No, Opt::Quiet),
    short(b'z', HasArg::No, Opt::ElideEmpty),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 10] = [
    long("digits", HasArg::Required, Opt::Digits),
    long("quiet", HasArg::No, Opt::Quiet),
    long("silent", HasArg::No, Opt::Silent),
    long("keep-files", HasArg::No, Opt::KeepFiles),
    long("elide-empty-files", HasArg::No, Opt::ElideEmpty),
    long("prefix", HasArg::Required, Opt::Prefix),
    long("suffix-format", HasArg::Required, Opt::SuffixFormat),
    long("suppress-matched", HasArg::No, Opt::SuppressMatched),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら、最初のオペランド以降をすべてオペランドとして扱う。
/// `utf8` はエラーメッセージの引用符の選択に使う。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options::default();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(s) => opts.operands.push(s),
            Arg::Opt(Opt::Prefix, v) => {
                opts.prefix = osstr::to_bytes(&v.unwrap_or_default()).into_owned();
            }
            Arg::Opt(Opt::SuffixFormat, v) => {
                opts.suffix = Some(osstr::to_bytes(&v.unwrap_or_default()).into_owned());
            }
            Arg::Opt(Opt::KeepFiles, _) => opts.keep_files = true,
            Arg::Opt(Opt::Digits, v) => {
                let v = osstr::to_bytes(&v.unwrap_or_default()).into_owned();
                // xdectoimax (optarg, 0, MIN (INT_MAX, IDX_MAX), "", _("invalid number"), 0)
                match num::xdectoimax(&v, 0, i64::from(i32::MAX)) {
                    Ok(n) => opts.digits = n as usize,
                    Err(errno) => {
                        return Ok(Command::Fatal(
                            fsh_common::xstrtol::error_message_with_errno(
                                "invalid number",
                                &v,
                                errno,
                                utf8,
                            ),
                        ))
                    }
                }
            }
            Arg::Opt(Opt::Silent | Opt::Quiet, _) => opts.quiet = true,
            Arg::Opt(Opt::ElideEmpty, _) => opts.elide_empty = true,
            Arg::Opt(Opt::SuppressMatched, _) => opts.suppress_matched = true,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    Ok(Command::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), false, false)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn defaults() {
        let o = opts(&["f", "1"]);
        assert_eq!(o.prefix, b"xx");
        assert_eq!(o.digits, 2);
        assert_eq!(o.operands, ["f", "1"]);
    }

    #[test]
    fn options() {
        let o = opts(&["-kszf", "p", "-b%d", "-n", "3", "--suppress-m", "f", "/x/"]);
        assert!(o.keep_files && o.quiet && o.elide_empty && o.suppress_matched);
        assert_eq!(o.prefix, b"p");
        assert_eq!(o.suffix.as_deref(), Some(&b"%d"[..]));
        assert_eq!(o.digits, 3);
        assert!(opts(&["--qu"]).quiet);
        // `-1` のようなオペランドは `--` の後ろに書く
        assert_eq!(opts(&["f", "--", "-1"]).operands, ["f", "-1"]);
    }

    #[test]
    fn errors_and_help() {
        assert_eq!(
            run(&["-x"]),
            Err(UsageError("invalid option -- 'x'".into()))
        );
        assert_eq!(
            run(&["-n", "x"]),
            Ok(Command::Fatal("invalid number: 'x'".into()))
        );
        assert_eq!(
            run(&["-n", "-1"]),
            Ok(Command::Fatal(
                "invalid number: '-1': Numerical result out of range".into()
            ))
        );
        assert_eq!(run(&["--he", "-n", "x"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
    }
}
