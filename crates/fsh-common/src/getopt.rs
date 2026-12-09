//! コマンドライン引数の解析 (GNU `getopt_long` 互換)。
//!
//! - 短いオプションの連結 (`-lw`)、引数付きの短いオプション (`-n5`, `-n 5`)。
//! - 長いオプションは一意に定まる範囲で省略できる (`--li` → `--lines`)。
//!   引数は `--opt=VALUE` または `--opt VALUE`。
//!   前方一致する候補が複数あっても、引数の有無と ID がすべて同じなら曖昧にしない
//!   (同じ意味の別名。glibc と同じ)。
//! - 省略可能な引数 ([`HasArg::Optional`]、glibc の `optional_argument`) は
//!   `--opt=VALUE` (`--opt=` なら空の値) か `-xVALUE` の形のときだけ取る。
//!   `--opt VALUE` / `-x VALUE` の `VALUE` は次の要素 (オペランド等) として扱う。
//! - `--` 以降はすべてオペランド。`-` 単独はオペランド (標準入力)。
//!   オペランドが `--` より後ろにあったかは [`Parser::after_double_dash`] で判別できる
//!   (sort・uniq の旧形式 `+N` のように、`--` の後ろでは特別扱いしない場合に使う)。
//! - `POSIXLY_CORRECT` のときは最初のオペランド以降をすべてオペランドとして扱う。
//!   そうでなければ、オペランドの後ろのオプションも解釈する (GNU の並べ替えと同じ結果になる)。
//!
//! エラーメッセージは glibc の `getopt_long` と同じ文面にする。
//!
//! 引数の要素は `OsString` (`std::env::args_os()`) と `&OsStr` (`crate::argv::args_os()`) の
//! どちらでもよい ([`ArgStr`])。`&OsStr` で渡すと、オペランドもオプションの値 (`-sSUF` の `SUF`、
//! `--opt=VALUE` の `VALUE`) も元の文字列の一部を借りるので、複製は起きない。
//!
//! ```
//! use std::ffi::OsStr;
//! use fsh_common::getopt::{Arg, HasArg, Parser, ShortOpt};
//!
//! let shorts = [ShortOpt { ch: b's', has_arg: HasArg::Required, id: 's' }];
//! let args = ["-s.c", "a.c"].map(OsStr::new);
//! let parsed: Vec<Arg<char, &OsStr>> = Parser::new(args, &shorts, &[], false)
//!     .collect::<Result<_, _>>()
//!     .unwrap();
//! assert_eq!(
//!     parsed,
//!     [Arg::Opt('s', Some(OsStr::new(".c"))), Arg::Operand(OsStr::new("a.c"))]
//! );
//! ```

use std::borrow::Cow;
use std::ffi::{OsStr, OsString};

use crate::osstr;
use sealed::Sealed as _;

/// [`Parser`] に渡せる引数の要素 (`OsString` と `&OsStr`)。
///
/// 外部での実装はできない (封印したトレイト)。
///
/// Windows で孤立サロゲートを含む引数のエラー表示 (不正なオプションの文字・未知の長いオプション) は、
/// `OsString` (U+FFFD に置き換えた UTF-8) と `&OsStr` (WTF-8) で異なる (意図した差)。
pub trait ArgStr: Clone + sealed::Sealed {
    /// 要素の文字列。
    fn as_os_str(&self) -> &OsStr;
}

mod sealed {
    use std::borrow::Cow;

    /// [`super::ArgStr`] の内部の処理。
    pub trait Sealed: Sized {
        /// 解析に使うバイト列。
        fn bytes(&self) -> Cow<'_, [u8]>;
        /// `self.bytes()[start..]` に当たる値。`start` は ASCII のバイト (オプションの文字・`=`) の
        /// 直後の位置であること。
        fn tail(&self, start: usize) -> Self;
    }
}

impl ArgStr for OsString {
    fn as_os_str(&self) -> &OsStr {
        self
    }
}

impl sealed::Sealed for OsString {
    /// Windows では不正な UTF-16 を U+FFFD にしたもの ([`osstr::to_bytes`])。
    fn bytes(&self) -> Cow<'_, [u8]> {
        osstr::to_bytes(self)
    }

    fn tail(&self, start: usize) -> Self {
        osstr::from_bytes(&self.bytes()[start..])
    }
}

impl ArgStr for &OsStr {
    fn as_os_str(&self) -> &OsStr {
        self
    }
}

impl sealed::Sealed for &OsStr {
    /// Unix ではそのままのバイト列。Windows では WTF-8 ([`OsStr::as_encoded_bytes`]。正しい
    /// UTF-16 なら UTF-8 と同じで、`OsString` の場合と同じ結果になる)。
    fn bytes(&self) -> Cow<'_, [u8]> {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            Cow::Borrowed(self.as_bytes())
        }
        #[cfg(not(unix))]
        {
            Cow::Borrowed(self.as_encoded_bytes())
        }
    }

    fn tail(&self, start: usize) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            OsStr::from_bytes(&self.as_bytes()[start..])
        }
        #[cfg(not(unix))]
        {
            let bytes = self.as_encoded_bytes();
            assert!(
                start == 0 || bytes[start - 1].is_ascii(),
                "ASCII の直後でない位置で分けようとした"
            );
            // SAFETY: `bytes` は `as_encoded_bytes` の結果で、分ける位置は ASCII のバイトの直後
            // (上で確かめた)。ASCII のバイトは複数バイトの並びの途中に現れないので、ここは UTF-8 の
            // 部分文字列の境界で、`from_encoded_bytes_unchecked` の条件を満たす
            unsafe { OsStr::from_encoded_bytes_unchecked(&bytes[start..]) }
        }
    }
}

/// オプションが引数を取るかどうか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HasArg {
    /// 引数を取らない (`no_argument`)。
    No,
    /// 引数を必ず取る (`required_argument`)。
    Required,
    /// 引数を省略できる (`optional_argument`)。値は同じ要素の中に書いたときだけ取る。
    Optional,
}

/// 短いオプションの定義 (`-x`)。
#[derive(Clone, Copy, Debug)]
pub struct ShortOpt<T> {
    /// オプションの文字。ASCII であること (値を `&OsStr` から借りるとき、この文字の直後で分けるため)。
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

/// 解析した 1 要素。`A` は引数の要素の型 ([`ArgStr`])。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Arg<T, A = OsString> {
    /// オプション。値は引数を取ったときだけ `Some` (省略可能な引数を省略したら `None`)。
    Opt(T, Option<A>),
    /// オペランド (ファイル名等)。
    Operand(A),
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
    crate::report_try_help(prog);
}

/// 引数の解析器。[`Iterator`] として 1 要素ずつ返す。
///
/// `I` は引数の要素 ([`ArgStr`]: `OsString` か `&OsStr`) を返すイテレータ。
pub struct Parser<'a, T, I: Iterator> {
    args: I,
    shorts: &'a [ShortOpt<T>],
    longs: &'a [LongOpt<T>],
    posixly_correct: bool,
    only_operands: bool,
    /// 区切りの `--` を読んだか。
    double_dash: bool,
    /// 解析途中の短いオプションの連結 (`-abc`) の次の位置。連結は `current` にある。
    cluster: Option<usize>,
    /// 直前に返したオプションの名前。
    last: Option<OptionName<'a>>,
    /// 直前に返したオプションを含む引数の要素 ([`Parser::current_arg`])。
    current: Option<I::Item>,
}

/// 指定されたオプションの名前 ([`Parser::last_option`])。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionName<'a> {
    /// 短いオプション (`-j`)。
    Short(u8),
    /// 長いオプション (`--skip-bytes`。`--` は含めない)。省略形で指定された場合も
    /// 正式な名前 (glibc の `long_options[opt_idx].name`)。
    Long(&'a str),
}

impl<'a, T: Copy + PartialEq, I: Iterator<Item: ArgStr>> Parser<'a, T, I> {
    /// `args` はプログラム名を除いた引数。
    pub fn new(
        args: impl IntoIterator<IntoIter = I>,
        shorts: &'a [ShortOpt<T>],
        longs: &'a [LongOpt<T>],
        posixly_correct: bool,
    ) -> Self {
        debug_assert!(
            shorts.iter().all(|o| o.ch.is_ascii()),
            "短いオプションの文字は ASCII であること"
        );
        Parser {
            args: args.into_iter(),
            shorts,
            longs,
            posixly_correct,
            only_operands: false,
            double_dash: false,
            cluster: None,
            last: None,
            current: None,
        }
    }

    /// 直前に [`Iterator::next`] が返したオプションが、短い形と長い形のどちらで
    /// 指定されたか (GNU で `getopt_long` の `opt_idx` が -1 かどうかに当たる)。
    /// 直前に返したのがオプションでない (オペランド・未知のオプションや曖昧な省略形の
    /// エラー) 場合や、まだ何も返していない場合は `None`。オプションを認識した後の
    /// エラー (引数が無い等) では、そのオプションを返す。
    ///
    /// gnulib の `xstrtol_fatal` のように、指定された形でオプション名を表示する場合に使う
    /// ([`crate::xstrtol::fatal_message`])。
    ///
    /// ```
    /// use std::ffi::OsString;
    /// use fsh_common::getopt::{HasArg, LongOpt, OptionName, Parser, ShortOpt};
    ///
    /// let shorts = [ShortOpt { ch: b'j', has_arg: HasArg::Required, id: 0 }];
    /// let longs = [LongOpt { name: "skip-bytes", has_arg: HasArg::Required, id: 0 }];
    /// let args = ["-j1", "--skip=2"].map(OsString::from);
    /// let mut parser = Parser::new(args, &shorts, &longs, false);
    /// parser.next();
    /// assert_eq!(parser.last_option(), Some(OptionName::Short(b'j')));
    /// parser.next();
    /// assert_eq!(parser.last_option(), Some(OptionName::Long("skip-bytes")));
    /// ```
    ///
    /// ```
    /// use std::ffi::OsString;
    /// use fsh_common::getopt::{HasArg, OptionName, Parser, ShortOpt};
    ///
    /// let shorts = [ShortOpt { ch: b'j', has_arg: HasArg::No, id: 0 }];
    /// let args = ["-j", "file", "-j", "-x", "--y"].map(OsString::from);
    /// let mut parser = Parser::new(args, &shorts, &[], false);
    /// parser.next();
    /// parser.next(); // file (オペランド)
    /// assert_eq!(parser.last_option(), None);
    /// parser.next();
    /// parser.next(); // -x (未知のオプション)
    /// assert_eq!(parser.last_option(), None);
    /// parser.next(); // --y (未知のオプション)
    /// assert_eq!(parser.last_option(), None);
    /// ```
    pub fn last_option(&self) -> Option<OptionName<'a>> {
        self.last
    }

    /// これまでに区切りの `--` を読んだか。
    ///
    /// [`Iterator::next`] が [`Arg::Operand`] を返した直後に呼ぶと、そのオペランドが
    /// `--` より後ろにあったかがわかる (GNU で `getopt_long` が -1 を返した後に
    /// `argv[optind]` から読むオペランドに当たる)。オプションの引数として取った `--`
    /// (`-n --` 等) は区切りとみなさない。`POSIXLY_CORRECT` で最初のオペランド以降が
    /// すべてオペランドになった場合も、`--` を読んでいなければ偽のまま。
    ///
    /// ```
    /// use std::ffi::OsString;
    /// use fsh_common::getopt::{Arg, Parser, ShortOpt};
    ///
    /// let args = ["+1", "--", "+2"].map(OsString::from);
    /// let shorts: &[ShortOpt<()>] = &[];
    /// let mut parser = Parser::new(args, shorts, &[], false);
    /// let mut seen = Vec::new();
    /// while let Some(arg) = parser.next() {
    ///     if let Ok(Arg::Operand(s)) = arg {
    ///         seen.push((s, parser.after_double_dash()));
    ///     }
    /// }
    /// assert_eq!(
    ///     seen,
    ///     [(OsString::from("+1"), false), (OsString::from("+2"), true)]
    /// );
    /// ```
    pub fn after_double_dash(&self) -> bool {
        self.double_dash
    }

    /// 直前に [`Iterator::next`] が返したオプション (またはそのエラー) を含む引数の要素。
    /// 引数を次の要素から取った場合 (`-n 5`・`--lines 5`) はその要素 (`5`)。GNU で
    /// `getopt_long` が返った直後の `argv[optind - 1]` に当たる。直前に返したのがオペランドの
    /// 場合や、まだ何も返していない場合は `None`。
    ///
    /// chmod が `-w` のような `-` で始まるモードを、そのオプションを含む引数全体として取り出すのに
    /// 使う。GNU と異なるのは、引数を取らないオプションが連結の途中にある場合 (`-Rc` の `R`):
    /// GNU の `optind` はまだ進んでいないため前の要素を指すが、ここではその連結 (`-Rc`) を返す。
    ///
    /// ```
    /// use std::ffi::{OsStr, OsString};
    /// use fsh_common::getopt::{HasArg, Parser, ShortOpt};
    ///
    /// let shorts = [
    ///     ShortOpt { ch: b'R', has_arg: HasArg::No, id: 'R' },
    ///     ShortOpt { ch: b'w', has_arg: HasArg::Optional, id: 'w' },
    ///     ShortOpt { ch: b'n', has_arg: HasArg::Required, id: 'n' },
    /// ];
    /// let args = ["-Rw", "file", "-n", "5"].map(OsString::from);
    /// let mut parser = Parser::new(args, &shorts, &[], false);
    /// parser.next(); // -R
    /// parser.next(); // -w (値は無い)
    /// assert_eq!(parser.current_arg(), Some(OsStr::new("-Rw")));
    /// parser.next(); // file
    /// assert_eq!(parser.current_arg(), None);
    /// parser.next(); // -n 5
    /// assert_eq!(parser.current_arg(), Some(OsStr::new("5")));
    /// ```
    pub fn current_arg(&self) -> Option<&OsStr> {
        self.current.as_ref().map(ArgStr::as_os_str)
    }

    fn next_short(&mut self) -> Option<Result<Arg<T, I::Item>, UsageError>> {
        let pos = self.cluster.take()?;
        let arg = self.current.as_ref()?;
        let bytes = arg.bytes();
        let len = bytes.len();
        let c = bytes[pos];
        let rest = pos + 1;
        let shorts = self.shorts;
        let Some(opt) = shorts.iter().find(|o| o.ch == c) else {
            // glibc と同じく、連結の残りは続けて解析する (`-qaZ` の `Z` も報告する)。
            // 残りの `-` も短いオプションの文字として扱う (`-q-help` は `-`・`h`・… の順)
            if rest < len {
                self.cluster = Some(rest);
            }
            return Some(Err(UsageError(format!(
                "invalid option -- '{}'",
                show_short(c)
            ))));
        };
        self.last = Some(OptionName::Short(c));
        match opt.has_arg {
            HasArg::No => {
                if rest < len {
                    self.cluster = Some(rest);
                }
                Some(Ok(Arg::Opt(opt.id, None)))
            }
            HasArg::Required => {
                // `c` は短いオプションの文字 (ASCII) なので、`rest` で分けてよい
                let value = if rest < len {
                    arg.tail(rest)
                } else {
                    match self.args.next() {
                        Some(v) => {
                            self.current = Some(v.clone());
                            v
                        }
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
            // 残りがあればそれを値にする。無ければ次の要素は取らない
            HasArg::Optional => {
                let value = (rest < len).then(|| arg.tail(rest));
                Some(Ok(Arg::Opt(opt.id, value)))
            }
        }
    }

    /// `--` で始まる要素 `arg` を長いオプションとして解析する。
    fn parse_long(&mut self, arg: I::Item) -> Result<Arg<T, I::Item>, UsageError> {
        let bytes = arg.bytes();
        let long = &bytes[2..];
        // `=` の後ろ (値) の `arg` の中での位置
        let (name, value) = match long.iter().position(|&b| b == b'=') {
            Some(eq) => (&long[..eq], Some(2 + eq + 1)),
            None => (long, None),
        };
        let opt = match self.find_long(long, name) {
            Ok(opt) => opt,
            Err(e) => {
                drop(bytes);
                self.current = Some(arg);
                return Err(e);
            }
        };
        drop(bytes);
        self.last = Some(OptionName::Long(opt.name));
        // 値は `=` (ASCII) の直後で分ける
        let result = match (opt.has_arg, value) {
            (HasArg::No, Some(_)) => Err(UsageError(format!(
                "option '--{}' doesn't allow an argument",
                opt.name
            ))),
            (HasArg::No, None) => Ok(Arg::Opt(opt.id, None)),
            (HasArg::Required, Some(v)) => Ok(Arg::Opt(opt.id, Some(arg.tail(v)))),
            (HasArg::Required, None) => match self.args.next() {
                Some(v) => {
                    self.current = Some(v.clone());
                    return Ok(Arg::Opt(opt.id, Some(v)));
                }
                None => Err(UsageError(format!(
                    "option '--{}' requires an argument",
                    opt.name
                ))),
            },
            (HasArg::Optional, value) => Ok(Arg::Opt(opt.id, value.map(|v| arg.tail(v)))),
        };
        self.current = Some(arg);
        result
    }

    /// 長いオプション (`--` を除いた `long`。名前の部分は `name`) の定義を探す。一意に定まらなければ
    /// エラー。
    fn find_long(&self, long: &[u8], name: &[u8]) -> Result<&'a LongOpt<T>, UsageError> {
        let longs = self.longs;
        match longs.iter().find(|o| o.name.as_bytes() == name) {
            Some(opt) => Ok(opt),
            None => {
                // 空の名前 (`--=x`) はすべてに前方一致する (glibc と同じ)。
                // 最初の候補と引数の有無・ID が同じ候補 (同じ意味の別名) は数えない
                let mut matching = longs.iter().filter(|o| o.name.as_bytes().starts_with(name));
                let candidates: Vec<&'a LongOpt<T>> = match matching.next() {
                    Some(first) => std::iter::once(first)
                        .chain(
                            matching.filter(|o| !(o.has_arg == first.has_arg && o.id == first.id)),
                        )
                        .collect(),
                    None => Vec::new(),
                };
                // 表示はオプション全体 (`=VALUE` を含む) にする (glibc と同じ)
                let shown = String::from_utf8_lossy(long);
                match candidates.as_slice() {
                    [] => Err(UsageError(format!("unrecognized option '--{shown}'"))),
                    [opt] => Ok(opt),
                    many => {
                        let list: Vec<String> =
                            many.iter().map(|o| format!("'--{}'", o.name)).collect();
                        Err(UsageError(format!(
                            "option '--{shown}' is ambiguous; possibilities: {}",
                            list.join(" ")
                        )))
                    }
                }
            }
        }
    }
}

impl<T: Copy + PartialEq, I: Iterator<Item: ArgStr>> Iterator for Parser<'_, T, I> {
    type Item = Result<Arg<T, I::Item>, UsageError>;

    fn next(&mut self) -> Option<Self::Item> {
        // オプションを認識した箇所 (next_short・parse_long) で設定し直す
        self.last = None;
        if self.cluster.is_some() {
            return self.next_short();
        }
        loop {
            let Some(arg) = self.args.next() else {
                self.current = None;
                return None;
            };
            if self.only_operands {
                self.current = None;
                return Some(Ok(Arg::Operand(arg)));
            }
            let bytes = arg.bytes();
            if bytes.as_ref() == b"--" {
                self.only_operands = true;
                self.double_dash = true;
                continue;
            }
            if bytes.starts_with(b"--") {
                drop(bytes);
                // parse_long が current を設定する
                return Some(self.parse_long(arg));
            }
            if bytes.len() > 1 && bytes[0] == b'-' {
                drop(bytes);
                self.current = Some(arg);
                self.cluster = Some(1);
                return self.next_short();
            }
            drop(bytes);
            if self.posixly_correct {
                self.only_operands = true;
            }
            self.current = None;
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
        let owned: Result<Vec<Arg<Id>>, UsageError> = Parser::new(
            args.iter().map(OsString::from),
            SHORTS,
            LONGS,
            posixly_correct,
        )
        .collect();
        // 借りた要素 (&OsStr) で渡しても同じ結果になる
        let borrowed: Result<Vec<Arg<Id, &OsStr>>, UsageError> =
            Parser::new(args.iter().map(OsStr::new), SHORTS, LONGS, posixly_correct).collect();
        assert_eq!(borrowed.map(to_owned_args), owned);
        owned
    }

    fn to_owned_args<T>(args: Vec<Arg<T, &OsStr>>) -> Vec<Arg<T>> {
        args.into_iter()
            .map(|a| match a {
                Arg::Opt(id, v) => Arg::Opt(id, v.map(OsStr::to_owned)),
                Arg::Operand(s) => Arg::Operand(s.to_owned()),
            })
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

    /// エラーも含めて最後まで解析する (du のようにエラーの後も続ける呼び出し方)。
    fn parse_all(args: &[&str]) -> Vec<Result<Arg<Id>, String>> {
        let owned: Vec<Result<Arg<Id>, String>> =
            Parser::new(args.iter().map(OsString::from), SHORTS, LONGS, false)
                .map(|r| r.map_err(|e| e.0))
                .collect();
        let borrowed: Vec<Result<Arg<Id>, String>> =
            Parser::new(args.iter().map(OsStr::new), SHORTS, LONGS, false)
                .map(|r| r.map(|a| to_owned_args(vec![a]).remove(0)).map_err(|e| e.0))
                .collect();
        assert_eq!(borrowed, owned);
        owned
    }

    #[test]
    fn invalid_short_in_cluster_continues() {
        // glibc と同じく、不正な文字の後も連結の残りを解析する
        let inv = |c: char| Err(format!("invalid option -- '{c}'"));
        assert_eq!(
            parse_all(&["-aZb", "-ZY", "x"]),
            [
                Ok(opt(Id::A, None)),
                inv('Z'),
                Ok(opt(Id::B, None)),
                inv('Z'),
                inv('Y'),
                Ok(operand("x")),
            ]
        );
        // 不正な文字の後の引数付きのオプションは、残りを値にする
        assert_eq!(
            parse_all(&["-Zn5", "-Zn", "7"]),
            [
                inv('Z'),
                Ok(opt(Id::N, Some("5"))),
                inv('Z'),
                Ok(opt(Id::N, Some("7"))),
            ]
        );
        // 連結の中の `-` は短いオプションの文字 (長いオプションや `--` にはならない)
        assert_eq!(
            parse_all(&["-a-help", "-Z--", "b"]),
            [
                Ok(opt(Id::A, None)),
                inv('-'),
                inv('h'),
                inv('e'),
                inv('l'),
                inv('p'),
                inv('Z'),
                inv('-'),
                inv('-'),
                Ok(operand("b")),
            ]
        );
        // 最初のエラーで止める呼び出し方では、これまでと同じく最初のエラーだけ
        assert_eq!(err(&["-aZY"]), "invalid option -- 'Z'");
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

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Opt2 {
        Color,
        Follow,
        Format,
        Force,
        Quiet,
    }

    /// 省略可能な引数と同じ意味の別名を含む定義。
    const SHORTS2: &[ShortOpt<Opt2>] = &[
        ShortOpt {
            ch: b'c',
            has_arg: HasArg::Optional,
            id: Opt2::Color,
        },
        ShortOpt {
            ch: b'q',
            has_arg: HasArg::No,
            id: Opt2::Quiet,
        },
    ];

    const LONGS2: &[LongOpt<Opt2>] = &[
        LongOpt {
            name: "color",
            has_arg: HasArg::Optional,
            id: Opt2::Color,
        },
        LongOpt {
            name: "colour",
            has_arg: HasArg::Optional,
            id: Opt2::Color,
        },
        LongOpt {
            name: "follow",
            has_arg: HasArg::Optional,
            id: Opt2::Follow,
        },
        LongOpt {
            name: "format",
            has_arg: HasArg::Required,
            id: Opt2::Format,
        },
        LongOpt {
            name: "force",
            has_arg: HasArg::No,
            id: Opt2::Force,
        },
        // ID は同じだが引数の有無が違う (別名とはみなさない)
        LongOpt {
            name: "formats",
            has_arg: HasArg::No,
            id: Opt2::Format,
        },
    ];

    fn parse2(args: &[&str]) -> Result<Vec<Arg<Opt2>>, UsageError> {
        let owned: Result<Vec<Arg<Opt2>>, UsageError> =
            Parser::new(args.iter().map(OsString::from), SHORTS2, LONGS2, false).collect();
        let borrowed: Result<Vec<Arg<Opt2, &OsStr>>, UsageError> =
            Parser::new(args.iter().map(OsStr::new), SHORTS2, LONGS2, false).collect();
        assert_eq!(borrowed.map(to_owned_args), owned);
        owned
    }

    fn opt2(id: Opt2, v: Option<&str>) -> Arg<Opt2> {
        Arg::Opt(id, v.map(OsString::from))
    }

    #[test]
    fn optional_argument_long() {
        // `--opt=VALUE` のときだけ値を取り、`--opt VALUE` の VALUE はオペランド
        assert_eq!(
            parse2(&["--follow=name", "--follow", "name", "--fol=x", "--follow="]).unwrap(),
            [
                opt2(Opt2::Follow, Some("name")),
                opt2(Opt2::Follow, None),
                Arg::Operand(OsString::from("name")),
                opt2(Opt2::Follow, Some("x")),
                opt2(Opt2::Follow, Some("")),
            ]
        );
        // 最後の要素でも「引数が必要」のエラーにならない
        assert_eq!(parse2(&["--follow"]).unwrap(), [opt2(Opt2::Follow, None)]);
        // 値に `=` を含んでもよい
        assert_eq!(
            parse2(&["--follow=a=b"]).unwrap(),
            [opt2(Opt2::Follow, Some("a=b"))]
        );
    }

    #[test]
    fn optional_argument_short() {
        // `-cVALUE` のときだけ値を取る。連結の途中でも残り全体が値になる
        assert_eq!(
            parse2(&["-calways", "-c", "never", "-qc", "-qcq"]).unwrap(),
            [
                opt2(Opt2::Color, Some("always")),
                opt2(Opt2::Color, None),
                Arg::Operand(OsString::from("never")),
                opt2(Opt2::Quiet, None),
                opt2(Opt2::Color, None),
                opt2(Opt2::Quiet, None),
                opt2(Opt2::Color, Some("q")),
            ]
        );
    }

    #[test]
    fn equivalent_abbreviations_are_not_ambiguous() {
        // `--col` は color と colour に一致するが、同じ意味なので最初の候補になる
        assert_eq!(
            parse2(&["--col", "--colo=auto"]).unwrap(),
            [opt2(Opt2::Color, None), opt2(Opt2::Color, Some("auto"))]
        );
        // 引数の有無が違えば曖昧。最初の候補と同じ意味の候補は一覧に出さない
        assert_eq!(
            parse2(&["--form"]).unwrap_err().0,
            "option '--form' is ambiguous; possibilities: '--format' '--formats'"
        );
        assert_eq!(
            parse2(&["--fo"]).unwrap_err().0,
            "option '--fo' is ambiguous; possibilities: '--follow' '--format' '--force' '--formats'"
        );
    }

    /// オペランドと、それが `--` より後ろにあったかを集める。
    fn operands_with_double_dash(args: &[&str], posixly_correct: bool) -> Vec<(String, bool)> {
        let mut parser = Parser::new(
            args.iter().map(OsString::from),
            SHORTS,
            LONGS,
            posixly_correct,
        );
        let mut seen = Vec::new();
        while let Some(arg) = parser.next() {
            if let Arg::Operand(s) = arg.unwrap() {
                seen.push((s.into_string().unwrap(), parser.after_double_dash()));
            }
        }
        seen
    }

    #[test]
    fn after_double_dash() {
        let own = |v: &[(&str, bool)]| -> Vec<(String, bool)> {
            v.iter().map(|&(s, b)| (s.to_owned(), b)).collect()
        };
        assert_eq!(
            operands_with_double_dash(&["+1", "-a", "x", "--", "+2", "--", "-b"], false),
            own(&[
                ("+1", false),
                ("x", false),
                ("+2", true),
                ("--", true),
                ("-b", true)
            ])
        );
        // オプションの引数の `--` は区切りではない
        assert_eq!(
            operands_with_double_dash(&["-n", "--", "+1", "--number", "--", "+2"], false),
            own(&[("+1", false), ("+2", false)])
        );
        // POSIXLY_CORRECT で最初のオペランド以降がオペランドになっても `--` は読んでいない
        assert_eq!(
            operands_with_double_dash(&["+1", "--", "+2"], true),
            own(&[("+1", false), ("--", false), ("+2", false)])
        );
        assert_eq!(
            operands_with_double_dash(&["-a", "--", "+1"], true),
            own(&[("+1", true)])
        );
        // 区切りの前はまだ偽
        let mut parser = Parser::new(["-a", "--"].map(OsString::from), SHORTS, LONGS, false);
        assert!(!parser.after_double_dash());
        assert_eq!(parser.next(), Some(Ok(opt(Id::A, None))));
        assert!(!parser.after_double_dash());
        assert_eq!(parser.next(), None);
        assert!(parser.after_double_dash());
    }

    #[cfg(unix)]
    #[test]
    fn non_ascii_short_option_is_escaped() {
        use std::os::unix::ffi::OsStringExt;
        let args = [OsString::from_vec(vec![b'-', 0xff])];
        let result: Result<Vec<_>, _> = Parser::new(args, SHORTS, LONGS, false).collect();
        assert_eq!(result.unwrap_err().0, "invalid option -- '\\377'");
    }

    /// 借りた要素では、オペランドもオプションの値も元の文字列の一部を指す (複製しない)。
    #[cfg(unix)]
    #[test]
    fn borrowed_values_point_into_arguments() {
        use std::os::unix::ffi::OsStrExt;
        let args: [&OsStr; 6] = [
            OsStr::from_bytes(b"-an\xff5"),
            OsStr::new("--number=\u{3042}"),
            OsStr::new("-n"),
            OsStr::new("x"),
            OsStr::from_bytes(b"f\xfe"),
            OsStr::new("--number"),
        ];
        let mut parser = Parser::new(args, SHORTS, LONGS, false);
        let within = |v: &OsStr, i: usize| {
            let r = args[i].as_bytes().as_ptr_range();
            r.contains(&v.as_bytes().as_ptr()) && v.as_bytes().as_ptr_range().end == r.end
        };
        assert_eq!(parser.next(), Some(Ok(Arg::Opt(Id::A, None))));
        let Some(Ok(Arg::Opt(Id::N, Some(v)))) = parser.next() else {
            panic!()
        };
        assert!(v.as_bytes() == b"\xff5" && within(v, 0));
        let Some(Ok(Arg::Opt(Id::Number, Some(v)))) = parser.next() else {
            panic!()
        };
        assert!(v == "\u{3042}" && within(v, 1));
        let Some(Ok(Arg::Opt(Id::N, Some(v)))) = parser.next() else {
            panic!()
        };
        assert!(within(v, 3));
        assert_eq!(parser.current_arg(), Some(OsStr::new("x")));
        let Some(Ok(Arg::Operand(v))) = parser.next() else {
            panic!()
        };
        assert!(within(v, 4));
        assert_eq!(
            parser.next(),
            Some(Err(UsageError(
                "option '--number' requires an argument".to_owned()
            )))
        );
        assert_eq!(parser.current_arg(), Some(OsStr::new("--number")));
        assert_eq!(parser.next(), None);
    }

    /// エラーを返した後も、そのオプションを含む要素を返す (未知の長いオプション等)。
    #[test]
    fn current_arg_after_errors() {
        for args in [
            ["--bogus=1", "x"].map(OsString::from),
            ["--num", "x"].map(OsString::from),
            ["--help=1", "x"].map(OsString::from),
            ["-aZ", "x"].map(OsString::from),
        ] {
            let mut parser = Parser::new(args.clone(), SHORTS, LONGS, false);
            while let Some(Ok(_)) = parser.next() {}
            assert_eq!(parser.current_arg(), Some(args[0].as_os_str()), "{args:?}");
            let mut parser =
                Parser::new(args.iter().map(OsString::as_os_str), SHORTS, LONGS, false);
            while let Some(Ok(_)) = parser.next() {}
            assert_eq!(parser.current_arg(), Some(args[0].as_os_str()), "{args:?}");
        }
    }
}
