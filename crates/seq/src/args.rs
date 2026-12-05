//! コマンドライン引数の解析 (GNU coreutils 9.4 の seq.c と同じ解釈)。
//!
//! GNU seq は `getopt_long (argc, argv, "+f:s:w", ...)` を使い (最初のオペランドで
//! オプションの解釈をやめる)、さらに `getopt_long` を呼ぶ前に次の要素が負の数
//! (`-` に続いて `.` か数字) に見えれば、そこでオプションの解釈をやめる
//! (`seq -1 1`、`seq -w -.5 1` 等)。オプションの引数として取られる要素 (`-s -1`) は対象外。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// `-f FORMAT`。
    pub format: Option<Vec<u8>>,
    /// `-s STRING` (既定は改行)。
    pub separator: Vec<u8>,
    /// `-w`。
    pub equal_width: bool,
    /// オペランド (FIRST INCREMENT LAST の 1〜3 個のはずだが、個数の検査は呼び出し側で行う)。
    pub operands: Vec<Vec<u8>>,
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
    Format,
    Separator,
    EqualWidth,
    Help,
    Version,
}

const SHORT_OPTS: [ShortOpt<Opt>; 3] = [
    ShortOpt {
        ch: b'f',
        has_arg: HasArg::Required,
        id: Opt::Format,
    },
    ShortOpt {
        ch: b's',
        has_arg: HasArg::Required,
        id: Opt::Separator,
    },
    ShortOpt {
        ch: b'w',
        has_arg: HasArg::No,
        id: Opt::EqualWidth,
    },
];

/// GNU と同じ並び。
const LONG_OPTS: [LongOpt<Opt>; 5] = [
    LongOpt {
        name: "equal-width",
        has_arg: HasArg::No,
        id: Opt::EqualWidth,
    },
    LongOpt {
        name: "format",
        has_arg: HasArg::Required,
        id: Opt::Format,
    },
    LongOpt {
        name: "separator",
        has_arg: HasArg::Required,
        id: Opt::Separator,
    },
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

/// 負の数に見えるか (`-` に続いて `.` か数字)。
fn looks_negative(arg: &[u8]) -> bool {
    arg.len() >= 2 && arg[0] == b'-' && (arg[1] == b'.' || arg[1].is_ascii_digit())
}

/// 長いオプション名 (`=` より前) を、完全一致か一意な前方一致で探す。
fn find_long(name: &[u8]) -> Option<&'static LongOpt<Opt>> {
    if let Some(o) = LONG_OPTS.iter().find(|o| o.name.as_bytes() == name) {
        return Some(o);
    }
    let mut it = LONG_OPTS
        .iter()
        .filter(|o| o.name.as_bytes().starts_with(name));
    match (it.next(), it.next()) {
        (Some(o), None) => Some(o),
        _ => None,
    }
}

/// オプションとして解釈する要素の終わりの位置 (この位置以降がオペランド)。
///
/// GNU の `getopt_long` のループと同じ位置で止まるよう、オプションの引数として取られる
/// 要素を飛ばしながら調べる。不正なオプションを含む要素で止めた場合は、その要素までを
/// 返す (エラーは `getopt` の解析で報告する)。
fn options_end(args: &[Vec<u8>]) -> usize {
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if looks_negative(a) {
            return i;
        }
        if a.as_slice() == b"--" {
            return i + 1;
        }
        if let Some(long) = a.strip_prefix(b"--") {
            let (name, has_value) = match long.iter().position(|&c| c == b'=') {
                Some(eq) => (&long[..eq], true),
                None => (long, false),
            };
            match find_long(name) {
                Some(o) if o.has_arg == HasArg::Required && !has_value => i += 2,
                Some(_) => i += 1,
                None => return i + 1,
            }
            continue;
        }
        if a.len() < 2 || a[0] != b'-' {
            // オペランド (`-` 単独を含む)。"+" 付きの getopt はここで止まる
            return i;
        }
        let mut next = i + 1;
        for (j, &c) in a.iter().enumerate().skip(1) {
            match c {
                b'w' => {}
                b'f' | b's' => {
                    if j + 1 == a.len() {
                        next = i + 2;
                    }
                    break;
                }
                _ => return i + 1,
            }
        }
        i = next;
    }
    args.len()
}

/// 引数 (プログラム名を除く) を解析する。
pub fn parse(args: Vec<OsString>) -> Result<Command, UsageError> {
    let bytes: Vec<Vec<u8>> = args
        .iter()
        .map(|a| osstr::to_bytes(a).into_owned())
        .collect();
    let end = options_end(&bytes).min(args.len());
    let mut opts = Options {
        format: None,
        separator: b"\n".to_vec(),
        equal_width: false,
        operands: Vec::new(),
    };
    // 最初のオペランドで止まるよう POSIXLY_CORRECT と同じ動作にする ("+f:s:w")
    for arg in Parser::new(args[..end].iter().cloned(), &SHORT_OPTS, &LONG_OPTS, true) {
        match arg? {
            Arg::Operand(s) => opts.operands.push(osstr::to_bytes(&s).into_owned()),
            Arg::Opt(Opt::Format, v) => {
                opts.format = Some(osstr::to_bytes(&v.unwrap_or_default()).into_owned());
            }
            Arg::Opt(Opt::Separator, v) => {
                opts.separator = osstr::to_bytes(&v.unwrap_or_default()).into_owned();
            }
            Arg::Opt(Opt::EqualWidth, _) => opts.equal_width = true,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    opts.operands.extend(bytes.into_iter().skip(end));
    Ok(Command::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from).collect())
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn operands(o: &Options) -> Vec<&str> {
        o.operands
            .iter()
            .map(|s| std::str::from_utf8(s).unwrap())
            .collect()
    }

    #[test]
    fn negative_numbers_stop_options() {
        let o = opts(&["-1", "-w", "1"]);
        assert_eq!(operands(&o), ["-1", "-w", "1"]);
        assert!(!o.equal_width);
        let o = opts(&["-w", "-.5", "1"]);
        assert!(o.equal_width);
        assert_eq!(operands(&o), ["-.5", "1"]);
        // オプションの引数は負の数でもよい
        let o = opts(&["-s", "-1", "5"]);
        assert_eq!(o.separator, b"-1");
        assert_eq!(operands(&o), ["5"]);
        let o = opts(&["-ws", "-1", "--format", "-2%g", "5"]);
        assert_eq!(o.separator, b"-1");
        assert_eq!(o.format.as_deref(), Some(&b"-2%g"[..]));
        assert_eq!(operands(&o), ["5"]);
    }

    #[test]
    fn stops_at_first_operand() {
        let o = opts(&["1", "-w", "3"]);
        assert!(!o.equal_width);
        assert_eq!(operands(&o), ["1", "-w", "3"]);
        let o = opts(&["--", "-w"]);
        assert_eq!(operands(&o), ["-w"]);
        let o = opts(&["-sx", "-f%g", "--eq", "1"]);
        assert_eq!(o.separator, b"x");
        assert_eq!(o.format.as_deref(), Some(&b"%g"[..]));
        assert!(o.equal_width);
    }

    #[test]
    fn help_and_errors() {
        assert_eq!(run(&["--help", "--bogus"]), Ok(Command::Help));
        assert_eq!(run(&["--vers"]), Ok(Command::Version));
        assert_eq!(
            run(&["-x", "--help"]).unwrap_err().0,
            "invalid option -- 'x'"
        );
        assert_eq!(run(&["-inf"]).unwrap_err().0, "invalid option -- 'i'");
        assert_eq!(
            run(&["-s"]).unwrap_err().0,
            "option requires an argument -- 's'"
        );
        assert_eq!(
            run(&["--format"]).unwrap_err().0,
            "option '--format' requires an argument"
        );
    }
}
