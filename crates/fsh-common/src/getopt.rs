//! コマンドライン引数の解析 (GNU `getopt_long` 互換)。
//!
//! - 短いオプションの連結 (`-lw`)、引数付きの短いオプション (`-n5`, `-n 5`)。
//! - 長いオプションは一意に定まる範囲で省略できる (`--li` → `--lines`)。
//!   引数は `--opt=VALUE` または `--opt VALUE`。
//! - `--` 以降はすべてオペランド。`-` 単独はオペランド (標準入力)。
//! - `POSIXLY_CORRECT` のときは最初のオペランド以降をすべてオペランドとして扱う。
//!   そうでなければ、オペランドの後ろのオプションも解釈する (GNU の並べ替えと同じ結果になる)。
//!
//! エラーメッセージは glibc の `getopt_long` と同じ文面にする。

use std::ffi::OsString;
use std::io::Write;

use crate::osstr;

/// オプションが引数を取るかどうか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HasArg {
    No,
    Required,
}

/// 短いオプションの定義 (`-x`)。
#[derive(Clone, Copy, Debug)]
pub struct ShortOpt<T> {
    pub ch: u8,
    pub has_arg: HasArg,
    pub id: T,
}

/// 長いオプションの定義 (`--name`)。省略形の曖昧さの表示はこの並び順になる。
#[derive(Clone, Copy, Debug)]
pub struct LongOpt<T> {
    pub name: &'static str,
    pub has_arg: HasArg,
    pub id: T,
}

/// 解析した 1 要素。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Arg<T> {
    /// オプション (引数を取るものは `Some`)。
    Opt(T, Option<OsString>),
    /// オペランド (ファイル名等)。
    Operand(OsString),
}

/// 引数のエラー。表示内容 (`prog: ` の後ろ、複数行可) を持つ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageError(pub String);

/// 引数のエラーを GNU と同じ形式で標準エラーに出力する。
///
/// `prog: MSG` に続けて `Try 'prog --help' for more information.` を出力する。
/// 呼び出し側は終了コード 1 で終了すること。
pub fn report_usage_error(prog: &str, err: &UsageError) {
    crate::report_error(prog, &err.0);
    // 標準エラーに書けなくても panic せず、終了コード 1 で終了できるようにする
    let _ = writeln!(
        std::io::stderr().lock(),
        "Try '{prog} --help' for more information."
    );
}

/// 引数の解析器。[`Iterator`] として 1 要素ずつ返す。
pub struct Parser<'a, T, I> {
    args: I,
    shorts: &'a [ShortOpt<T>],
    longs: &'a [LongOpt<T>],
    posixly_correct: bool,
    only_operands: bool,
    /// 解析途中の短いオプションの連結 (`-abc` の残り) と次の位置。
    cluster: Option<(Vec<u8>, usize)>,
}

impl<'a, T: Copy, I: Iterator<Item = OsString>> Parser<'a, T, I> {
    /// `args` はプログラム名を除いた引数。
    pub fn new(
        args: impl IntoIterator<IntoIter = I>,
        shorts: &'a [ShortOpt<T>],
        longs: &'a [LongOpt<T>],
        posixly_correct: bool,
    ) -> Self {
        Parser {
            args: args.into_iter(),
            shorts,
            longs,
            posixly_correct,
            only_operands: false,
            cluster: None,
        }
    }

    fn next_short(&mut self) -> Option<Result<Arg<T>, UsageError>> {
        let (bytes, pos) = self.cluster.take()?;
        let c = bytes[pos];
        let rest = pos + 1;
        let Some(opt) = self.shorts.iter().find(|o| o.ch == c) else {
            return Some(Err(UsageError(format!(
                "invalid option -- '{}'",
                show_short(c)
            ))));
        };
        match opt.has_arg {
            HasArg::No => {
                if rest < bytes.len() {
                    self.cluster = Some((bytes, rest));
                }
                Some(Ok(Arg::Opt(opt.id, None)))
            }
            HasArg::Required => {
                let value = if rest < bytes.len() {
                    osstr::from_bytes(&bytes[rest..])
                } else {
                    match self.args.next() {
                        Some(v) => v,
                        None => {
                            return Some(Err(UsageError(format!(
                                "option requires an argument -- '{}'",
                                show_short(c)
                            ))));
                        }
                    }
                };
                Some(Ok(Arg::Opt(opt.id, Some(value))))
            }
        }
    }

    /// `--` を除いた長いオプション `long` を解析する。
    fn parse_long(&mut self, long: &[u8]) -> Result<Arg<T>, UsageError> {
        let (name, value) = match long.iter().position(|&b| b == b'=') {
            Some(eq) => (&long[..eq], Some(&long[eq + 1..])),
            None => (long, None),
        };
        let opt: LongOpt<T> = match self.longs.iter().find(|o| o.name.as_bytes() == name) {
            Some(opt) => *opt,
            None => {
                // 空の名前 (`--=x`) はすべてに前方一致する (glibc と同じ)
                let candidates: Vec<&LongOpt<T>> = self
                    .longs
                    .iter()
                    .filter(|o| o.name.as_bytes().starts_with(name))
                    .collect();
                // 表示はオプション全体 (`=VALUE` を含む) にする (glibc と同じ)
                let shown = String::from_utf8_lossy(long);
                match candidates.as_slice() {
                    [] => {
                        return Err(UsageError(format!("unrecognized option '--{shown}'")));
                    }
                    [opt] => **opt,
                    many => {
                        let list: Vec<String> =
                            many.iter().map(|o| format!("'--{}'", o.name)).collect();
                        return Err(UsageError(format!(
                            "option '--{shown}' is ambiguous; possibilities: {}",
                            list.join(" ")
                        )));
                    }
                }
            }
        };
        match (opt.has_arg, value) {
            (HasArg::No, Some(_)) => Err(UsageError(format!(
                "option '--{}' doesn't allow an argument",
                opt.name
            ))),
            (HasArg::No, None) => Ok(Arg::Opt(opt.id, None)),
            (HasArg::Required, Some(v)) => Ok(Arg::Opt(opt.id, Some(osstr::from_bytes(v)))),
            (HasArg::Required, None) => match self.args.next() {
                Some(v) => Ok(Arg::Opt(opt.id, Some(v))),
                None => Err(UsageError(format!(
                    "option '--{}' requires an argument",
                    opt.name
                ))),
            },
        }
    }
}

impl<T: Copy, I: Iterator<Item = OsString>> Iterator for Parser<'_, T, I> {
    type Item = Result<Arg<T>, UsageError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.cluster.is_some() {
            return self.next_short();
        }
        loop {
            let arg = self.args.next()?;
            if self.only_operands {
                return Some(Ok(Arg::Operand(arg)));
            }
            let bytes = osstr::to_bytes(&arg);
            if bytes.as_ref() == b"--" {
                self.only_operands = true;
                continue;
            }
            if let Some(long) = bytes.strip_prefix(b"--") {
                return Some(self.parse_long(long));
            }
            if bytes.len() > 1 && bytes[0] == b'-' {
                self.cluster = Some((bytes.into_owned(), 1));
                return self.next_short();
            }
            if self.posixly_correct {
                self.only_operands = true;
            }
            return Some(Ok(Arg::Operand(arg)));
        }
    }
}

/// エラーメッセージ用に短いオプションの文字を表示する。
/// 非 ASCII のバイトは `\377` の形にする (GNU は生のバイトを出力する)。
fn show_short(c: u8) -> String {
    if c.is_ascii() {
        char::from(c).to_string()
    } else {
        format!("\\{c:03o}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Id {
        A,
        B,
        N,
        Number,
        NumberNonblank,
        Help,
    }

    const SHORTS: &[ShortOpt<Id>] = &[
        ShortOpt {
            ch: b'a',
            has_arg: HasArg::No,
            id: Id::A,
        },
        ShortOpt {
            ch: b'b',
            has_arg: HasArg::No,
            id: Id::B,
        },
        ShortOpt {
            ch: b'n',
            has_arg: HasArg::Required,
            id: Id::N,
        },
    ];

    const LONGS: &[LongOpt<Id>] = &[
        LongOpt {
            name: "number-nonblank",
            has_arg: HasArg::No,
            id: Id::NumberNonblank,
        },
        LongOpt {
            name: "number",
            has_arg: HasArg::Required,
            id: Id::Number,
        },
        LongOpt {
            name: "help",
            has_arg: HasArg::No,
            id: Id::Help,
        },
    ];

    fn parse(args: &[&str], posixly_correct: bool) -> Result<Vec<Arg<Id>>, UsageError> {
        Parser::new(
            args.iter().map(OsString::from),
            SHORTS,
            LONGS,
            posixly_correct,
        )
        .collect()
    }

    fn opt(id: Id, v: Option<&str>) -> Arg<Id> {
        Arg::Opt(id, v.map(OsString::from))
    }

    fn operand(s: &str) -> Arg<Id> {
        Arg::Operand(OsString::from(s))
    }

    fn err(args: &[&str]) -> String {
        parse(args, false).unwrap_err().0
    }

    #[test]
    fn short_clusters_and_arguments() {
        assert_eq!(
            parse(&["-ab", "-n5", "-an", "7", "x"], false).unwrap(),
            [
                opt(Id::A, None),
                opt(Id::B, None),
                opt(Id::N, Some("5")),
                opt(Id::A, None),
                opt(Id::N, Some("7")),
                operand("x"),
            ]
        );
        // 引数は次の要素が `-` で始まっていてもそのまま取る
        assert_eq!(
            parse(&["-n", "-a"], false).unwrap(),
            [opt(Id::N, Some("-a"))]
        );
    }

    #[test]
    fn operands_and_permutation() {
        assert_eq!(
            parse(&["x", "-a", "-", "--", "-b"], false).unwrap(),
            [operand("x"), opt(Id::A, None), operand("-"), operand("-b"),]
        );
        assert_eq!(
            parse(&["x", "-a", "--"], true).unwrap(),
            [operand("x"), operand("-a"), operand("--")]
        );
    }

    #[test]
    fn long_options() {
        assert_eq!(
            parse(
                &["--number=3", "--number", "4", "--number-n", "--he"],
                false
            )
            .unwrap(),
            [
                opt(Id::Number, Some("3")),
                opt(Id::Number, Some("4")),
                opt(Id::NumberNonblank, None),
                opt(Id::Help, None),
            ]
        );
        // 完全一致は他の候補の接頭辞でも曖昧にならない
        assert_eq!(
            parse(&["--number="], false).unwrap(),
            [opt(Id::Number, Some(""))]
        );
    }

    #[test]
    fn errors() {
        assert_eq!(err(&["-x"]), "invalid option -- 'x'");
        assert_eq!(err(&["-ax"]), "invalid option -- 'x'");
        assert_eq!(err(&["-n"]), "option requires an argument -- 'n'");
        assert_eq!(err(&["--bogus=1"]), "unrecognized option '--bogus=1'");
        assert_eq!(
            err(&["--=x"]),
            "option '--=x' is ambiguous; possibilities: '--number-nonblank' '--number' '--help'"
        );
        assert_eq!(
            err(&["--num=3"]),
            "option '--num=3' is ambiguous; possibilities: '--number-nonblank' '--number'"
        );
        assert_eq!(
            err(&["--help=1"]),
            "option '--help' doesn't allow an argument"
        );
        assert_eq!(err(&["--h=1"]), "option '--help' doesn't allow an argument");
        assert_eq!(err(&["--number"]), "option '--number' requires an argument");
    }

    #[cfg(unix)]
    #[test]
    fn non_ascii_short_option_is_escaped() {
        use std::os::unix::ffi::OsStringExt;
        let args = [OsString::from_vec(vec![b'-', 0xff])];
        let result: Result<Vec<_>, _> = Parser::new(args, SHORTS, LONGS, false).collect();
        assert_eq!(result.unwrap_err().0, "invalid option -- '\\377'");
    }
}
