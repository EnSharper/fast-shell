//! コマンドライン引数の解析 (GNU coreutils 9.4 の cut.c と同じ解釈)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;

use crate::list::{self, Range, Unit};

/// 選択の単位。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// `-b` / `-c` (GNU 9.4 ではどちらもバイト単位)。
    Bytes,
    /// `-f`。
    Fields,
}

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub mode: Mode,
    /// 選択する範囲 (昇順・重なり無し・末尾に番兵)。
    pub ranges: Vec<Range>,
    /// フィールドの区切り (`-d`。既定はタブ)。
    pub delim: u8,
    /// 出力の区切り (`--output-delimiter`)。指定が無ければ `None`。
    pub output_delim: Option<Vec<u8>>,
    /// 区切りを含まない行を出力しない (`-s`)。
    pub suppress: bool,
    /// 行の区切り (`-z` なら NUL)。
    pub line_delim: u8,
    pub files: Vec<OsString>,
}

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run(Options),
    Help,
    Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Bytes,
    Characters,
    Delimiter,
    Fields,
    Ignored,
    OnlyDelimited,
    ZeroTerminated,
    OutputDelimiter,
    Complement,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"b:c:d:f:nsz"`。
const SHORT_OPTS: [ShortOpt<Opt>; 7] = [
    short(b'b', HasArg::Required, Opt::Bytes),
    short(b'c', HasArg::Required, Opt::Characters),
    short(b'd', HasArg::Required, Opt::Delimiter),
    short(b'f', HasArg::Required, Opt::Fields),
    short(b'n', HasArg::No, Opt::Ignored),
    short(b's', HasArg::No, Opt::OnlyDelimited),
    short(b'z', HasArg::No, Opt::ZeroTerminated),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 10] = [
    long("bytes", HasArg::Required, Opt::Bytes),
    long("characters", HasArg::Required, Opt::Characters),
    long("fields", HasArg::Required, Opt::Fields),
    long("delimiter", HasArg::Required, Opt::Delimiter),
    long("only-delimited", HasArg::No, Opt::OnlyDelimited),
    long("output-delimiter", HasArg::Required, Opt::OutputDelimiter),
    long("complement", HasArg::No, Opt::Complement),
    long("zero-terminated", HasArg::No, Opt::ZeroTerminated),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

fn usage(msg: impl Into<String>) -> UsageError {
    UsageError(msg.into())
}

/// 引数 (プログラム名を除く) を解析する。
///
/// エラーはすべて使い方の誤り (`Try 'cut --help' ...` を続けて表示する) で、GNU と同じ順に検出する。
/// `utf8` はエラーメッセージの引用符 ('…' / ‘…’) を決める。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut byte_mode = false;
    let mut list: Option<Vec<u8>> = None;
    let mut delim: Option<u8> = None;
    let mut output_delim = None;
    let mut suppress = false;
    let mut complement = false;
    let mut line_delim = b'\n';
    let mut files = Vec::new();

    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let (opt, value) = match arg? {
            Arg::Operand(file) => {
                files.push(file);
                continue;
            }
            Arg::Opt(opt, value) => (opt, value),
        };
        let value = value.map(|v| osstr::to_bytes(&v).into_owned());
        match opt {
            Opt::Bytes | Opt::Characters | Opt::Fields => {
                if opt != Opt::Fields {
                    byte_mode = true;
                }
                if list.is_some() {
                    return Err(usage("only one list may be specified"));
                }
                list = Some(value.unwrap_or_default());
            }
            Opt::Delimiter => {
                // `-d ''` は NUL を区切りにする。2 バイト以上 (マルチバイト文字を含む) は不正
                let value = value.unwrap_or_default();
                if value.len() > 1 {
                    return Err(usage("the delimiter must be a single character"));
                }
                delim = Some(value.first().copied().unwrap_or(0));
            }
            Opt::OutputDelimiter => {
                // `--output-delimiter=''` は NUL 1 バイトを出力する
                let value = value.unwrap_or_default();
                output_delim = Some(if value.is_empty() { vec![0] } else { value });
            }
            Opt::Ignored => {}
            Opt::OnlyDelimited => suppress = true,
            Opt::ZeroTerminated => line_delim = 0,
            Opt::Complement => complement = true,
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }

    let Some(list) = list else {
        return Err(usage(
            "you must specify a list of bytes, characters, or fields",
        ));
    };
    if byte_mode {
        if delim.is_some() {
            return Err(usage(
                "an input delimiter may be specified only when operating on fields",
            ));
        }
        if suppress {
            return Err(usage(
                "suppressing non-delimited lines makes sense\n\tonly when operating on fields",
            ));
        }
    }
    let unit = if byte_mode {
        Unit::Position
    } else {
        Unit::Field
    };
    let ranges = list::parse(&list, unit, complement, utf8).map_err(UsageError)?;
    Ok(Command::Run(Options {
        mode: if byte_mode { Mode::Bytes } else { Mode::Fields },
        ranges,
        delim: delim.unwrap_or(b'\t'),
        output_delim,
        suppress,
        line_delim,
        files,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::OPEN;

    fn run(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), false, false)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn usage_msg(args: &[&str]) -> String {
        match run(args) {
            Err(UsageError(msg)) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn modes_and_defaults() {
        let o = opts(&["-f", "2", "a", "b"]);
        assert_eq!(o.mode, Mode::Fields);
        assert_eq!(o.delim, b'\t');
        assert_eq!(o.output_delim, None);
        assert!(!o.suppress);
        assert_eq!(o.line_delim, b'\n');
        assert_eq!(o.files, ["a", "b"]);
        assert_eq!(
            o.ranges,
            [Range { lo: 2, hi: 2 }, Range { lo: OPEN, hi: OPEN }]
        );
        assert_eq!(opts(&["-c1"]).mode, Mode::Bytes);
        assert_eq!(opts(&["--bytes=1", "-n"]).mode, Mode::Bytes);
        assert_eq!(opts(&["--char", "1"]).mode, Mode::Bytes);
    }

    #[test]
    fn delimiters() {
        assert_eq!(opts(&["-f1", "-d:"]).delim, b':');
        assert_eq!(opts(&["-f1", "-d", ""]).delim, 0);
        assert_eq!(
            opts(&["-f1", "--output-delimiter="]).output_delim,
            Some(vec![0])
        );
        assert_eq!(
            opts(&["-b1", "--output-delimiter", "::"]).output_delim,
            Some(b"::".to_vec())
        );
        assert_eq!(
            usage_msg(&["-f1", "-d", "ab"]),
            "the delimiter must be a single character"
        );
        assert_eq!(
            usage_msg(&["-f1", "-d", "é"]),
            "the delimiter must be a single character"
        );
        let o = opts(&["-sz", "--complement", "-f1"]);
        assert!(o.suppress);
        assert_eq!(o.line_delim, 0);
        assert_eq!(
            o.ranges,
            [Range { lo: 2, hi: OPEN }, Range { lo: OPEN, hi: OPEN }]
        );
    }

    #[test]
    fn errors_in_gnu_order() {
        assert_eq!(
            usage_msg(&[]),
            "you must specify a list of bytes, characters, or fields"
        );
        assert_eq!(usage_msg(&["-b1", "-f2"]), "only one list may be specified");
        assert_eq!(usage_msg(&["-b1", "-c2"]), "only one list may be specified");
        // 引数の並び順に検出する
        assert_eq!(usage_msg(&["-b1", "-x", "-f2"]), "invalid option -- 'x'");
        assert_eq!(
            usage_msg(&["-b1", "-f2", "-x"]),
            "only one list may be specified"
        );
        assert_eq!(
            usage_msg(&["-b0", "-d:"]),
            "an input delimiter may be specified only when operating on fields"
        );
        assert_eq!(
            usage_msg(&["-c0", "-s"]),
            "suppressing non-delimited lines makes sense\n\tonly when operating on fields"
        );
        assert_eq!(
            usage_msg(&["-b0"]),
            "byte/character positions are numbered from 1"
        );
        assert_eq!(usage_msg(&["-f", "x"]), "invalid field value 'x'");
        assert_eq!(usage_msg(&["-f"]), "option requires an argument -- 'f'");
        assert_eq!(run(&["-f1", "--he", "-x"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
        assert_eq!(
            usage_msg(&["-f1", "-d", "ab", "--help"]),
            "the delimiter must be a single character"
        );
    }

    #[test]
    fn posixly_correct_stops_at_first_operand() {
        match parse(["-f1", "a", "-s"].map(OsString::from), true, false) {
            Ok(Command::Run(o)) => {
                assert!(!o.suppress);
                assert_eq!(o.files, ["a", "-s"]);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}
