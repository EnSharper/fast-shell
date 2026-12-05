//! コマンドライン引数の解析 (GNU coreutils 9.4 の env.c と同じ解釈)。
//!
//! GNU の短いオプションは `"+C:iS:u:v0"` に空白類の文字を加えたもの。`+` で始まるため、
//! `POSIXLY_CORRECT` に関わらず最初のオペランド以降はすべてオペランドになる。
//! `-S STRING` は STRING を分割した引数を残りの引数の前に置き、そこから解析をやり直す
//! (GNU が `optind = 0` で getopt を初期化し直すのと同じ)。

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::Write;
use std::rc::Rc;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;

use crate::signals::{InvalidSignal, Signals};

/// 解析済みのオプション。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// `-i`: 空の環境から始める。
    pub ignore_environment: bool,
    /// `-u NAME`: 削除する変数 (指定の順)。
    pub unset: Vec<OsString>,
    /// `-0`: 環境を出力するとき各行を NUL で終える。
    pub null: bool,
    /// `-C DIR`: コマンドを実行する前に移る作業ディレクトリ。
    pub chdir: Option<OsString>,
    /// `-v`: 処理の各段階を標準エラーに出力する。
    pub debug: bool,
    /// シグナルの処理とマスクの変更。
    pub signals: Signals,
    /// `--list-signal-handling`。
    pub list_signal_handling: bool,
    /// オプションの後ろの引数 (`-`・`NAME=VALUE`・COMMAND と ARG)。
    pub operands: Vec<OsString>,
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
pub enum Error {
    /// 各行を `env: ` に続けて表示し、`Try 'env --help' ...` を続ける。
    Usage(Vec<Vec<u8>>),
    /// `env: ` に続けて表示するだけのエラー (`-S` の文字列の誤り)。
    Fatal(Vec<u8>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Chdir,
    Ignore,
    Split,
    Unset,
    Debug,
    Null,
    /// 空白類の文字 (`#!/usr/bin/env -i cmd` のような誤ったシバン行の検出用)。
    Space(u8),
    DefaultSignal,
    IgnoreSignal,
    BlockSignal,
    ListSignalHandling,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の `"+C:iS:u:v0" C_ISSPACE_CHARS`。
const SHORT_OPTS: [ShortOpt<Opt>; 12] = [
    short(b'C', HasArg::Required, Opt::Chdir),
    short(b'i', HasArg::No, Opt::Ignore),
    short(b'S', HasArg::Required, Opt::Split),
    short(b'u', HasArg::Required, Opt::Unset),
    short(b'v', HasArg::No, Opt::Debug),
    short(b'0', HasArg::No, Opt::Null),
    short(b' ', HasArg::No, Opt::Space(b' ')),
    short(b'\t', HasArg::No, Opt::Space(b'\t')),
    short(b'\n', HasArg::No, Opt::Space(b'\n')),
    short(0x0b, HasArg::No, Opt::Space(0x0b)),
    short(0x0c, HasArg::No, Opt::Space(0x0c)),
    short(b'\r', HasArg::No, Opt::Space(b'\r')),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 12] = [
    long("ignore-environment", HasArg::No, Opt::Ignore),
    long("null", HasArg::No, Opt::Null),
    long("unset", HasArg::Required, Opt::Unset),
    long("chdir", HasArg::Required, Opt::Chdir),
    long("default-signal", HasArg::Optional, Opt::DefaultSignal),
    long("ignore-signal", HasArg::Optional, Opt::IgnoreSignal),
    long("block-signal", HasArg::Optional, Opt::BlockSignal),
    long("list-signal-handling", HasArg::No, Opt::ListSignalHandling),
    long("debug", HasArg::No, Opt::Debug),
    long("split-string", HasArg::Required, Opt::Split),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 解析中の状態 (`-v` の出力先とロケール)。
pub struct Context<'a, W: Write> {
    /// `-v` の出力先 (標準エラー)。
    pub log: &'a mut W,
    /// 引用符を UTF-8 ロケールのもの (‘…’) にするか。
    pub utf8: bool,
    /// `${VARNAME}` の値の取得 (元の環境の `getenv`)。
    pub getenv: &'a dyn Fn(&[u8]) -> Option<Vec<u8>>,
}

impl<W: Write> Context<'_, W> {
    fn devmsg(&mut self, enabled: bool, msg: &[u8]) {
        if enabled {
            let _ = self.log.write_all(msg);
        }
    }

    fn quote(&self, s: &[u8]) -> String {
        locale_quote_bytes(s, self.utf8)
    }
}

fn invalid_signal(e: InvalidSignal, utf8: bool) -> Error {
    let mut msg = locale_quote_bytes(&e.0, utf8).into_bytes();
    msg.extend_from_slice(b": invalid signal");
    Error::Usage(vec![msg])
}

/// 引数 (プログラム名を除く) を解析する。`-v` の出力 (`-S` の分割の様子) は `ctx.log` に書く。
pub fn parse<I, W>(args: I, ctx: &mut Context<'_, W>) -> Result<Command, Error>
where
    I: IntoIterator<Item = OsString>,
    W: Write,
{
    let queue: Rc<RefCell<VecDeque<OsString>>> = Rc::new(RefCell::new(args.into_iter().collect()));
    let mut opts = Options::default();
    'restart: loop {
        let q = Rc::clone(&queue);
        let parser = Parser::new(
            std::iter::from_fn(move || q.borrow_mut().pop_front()),
            &SHORT_OPTS,
            &LONG_OPTS,
            true,
        );
        for arg in parser {
            let (opt, value) = match arg {
                Ok(Arg::Opt(opt, value)) => (opt, value),
                Ok(Arg::Operand(first)) => {
                    // "+" なので最初のオペランド以降はすべてオペランド
                    opts.operands.push(first);
                    opts.operands.extend(queue.borrow_mut().drain(..));
                    break 'restart;
                }
                Err(e) => return Err(Error::Usage(vec![e.0.into_bytes()])),
            };
            let value = value.as_deref().map(osstr::to_bytes);
            let value = value.as_deref();
            match opt {
                Opt::Ignore => opts.ignore_environment = true,
                Opt::Unset => opts.unset.extend(value.map(osstr::from_bytes)),
                Opt::Debug => opts.debug = true,
                Opt::Null => opts.null = true,
                Opt::DefaultSignal => {
                    let utf8 = ctx.utf8;
                    opts.signals
                        .action(value, true)
                        .and_then(|()| opts.signals.block(value, false))
                        .map_err(|e| invalid_signal(e, utf8))?;
                }
                Opt::IgnoreSignal => opts
                    .signals
                    .action(value, false)
                    .map_err(|e| invalid_signal(e, ctx.utf8))?,
                Opt::BlockSignal => opts
                    .signals
                    .block(value, true)
                    .map_err(|e| invalid_signal(e, ctx.utf8))?,
                Opt::ListSignalHandling => opts.list_signal_handling = true,
                Opt::Chdir => opts.chdir = value.map(osstr::from_bytes),
                Opt::Split => {
                    let s = value.unwrap_or_default();
                    let words = split_string(s, opts.debug, ctx)?;
                    if opts.debug && !words.is_empty() {
                        let mut msg = format!("split -S:  {}\n", ctx.quote(s));
                        for (i, w) in words.iter().enumerate() {
                            let head = if i == 0 { " into:    " } else { "     &    " };
                            msg.push_str(head);
                            msg.push_str(&ctx.quote(w));
                            msg.push('\n');
                        }
                        ctx.devmsg(true, msg.as_bytes());
                    }
                    let mut q = queue.borrow_mut();
                    for w in words.into_iter().rev() {
                        q.push_front(osstr::from_bytes(&w));
                    }
                    continue 'restart;
                }
                Opt::Space(c) => {
                    return Err(Error::Usage(vec![
                        [&b"invalid option -- '"[..], &[c], b"'"].concat(),
                        b"use -[v]S to pass options in shebang lines".to_vec(),
                    ]));
                }
                Opt::Help => return Ok(Command::Help),
                Opt::Version => return Ok(Command::Version),
            }
        }
        break;
    }
    Ok(Command::Run(opts))
}

/// C ロケールの空白類 (`" \t\n\v\f\r"`)。
fn is_c_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// `-S` の文字列を引数に分割する (GNU の `build_argv`)。
///
/// - 空白類で区切る。`'…'`・`"…"` の中では区切らない (`''` は空の引数になる)。
/// - 引数の先頭の `#` 以降はコメント。
/// - `\"`・`\#`・`\$`・`\'`・`\\`・`\f`・`\n`・`\r`・`\t`・`\v`、`\_` (引用符の外では区切り、
///   `"…"` の中では空白)、`\c` (以降を無視する)。`'…'` の中では `\\` と `\'` だけ。
/// - `${VARNAME}` を (元の環境の) 値に展開する (`'…'` の中を除く)。
///   未定義の変数は何も追加しない (引数も始めない)。
fn split_string<W: Write>(
    s: &[u8],
    debug: bool,
    ctx: &mut Context<'_, W>,
) -> Result<Vec<Vec<u8>>, Error> {
    let mut args: Vec<Vec<u8>> = Vec::new();
    // 直前の文字が区切りだったか (次の文字で新しい引数を始める)
    let mut sep = true;
    let (mut sq, mut dq) = (false, false);
    let start_new_arg = |args: &mut Vec<Vec<u8>>, sep: &mut bool| {
        if *sep {
            args.push(Vec::new());
            *sep = false;
        }
    };
    let fatal = |msg: &[u8]| Err(Error::Fatal(msg.to_vec()));
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        let mut newc = c;
        match c {
            b'\'' if !dq => {
                sq = !sq;
                start_new_arg(&mut args, &mut sep);
                i += 1;
                continue;
            }
            b'"' if !sq => {
                dq = !dq;
                start_new_arg(&mut args, &mut sep);
                i += 1;
                continue;
            }
            c if is_c_space(c) && !sq && !dq => {
                sep = true;
                while i < s.len() && is_c_space(s[i]) {
                    i += 1;
                }
                continue;
            }
            // 引数の先頭の '#' 以降はコメント
            b'#' if sep => return Ok(args),
            // '…' の中のバックスラッシュは `\\` と `\'` 以外はそのまま
            b'\\' if !(sq && !matches!(s.get(i + 1), Some(b'\\' | b'\''))) => {
                i += 1;
                let Some(&next) = s.get(i) else {
                    return fatal(b"invalid backslash at end of string in -S");
                };
                newc = match next {
                    b'"' | b'#' | b'$' | b'\'' | b'\\' => next,
                    b'_' if !dq => {
                        // '"…"' の外の `\_` は区切り
                        i += 1;
                        sep = true;
                        continue;
                    }
                    b'_' => b' ',
                    b'c' if dq => {
                        return fatal(b"'\\c' must not appear in double-quoted -S string");
                    }
                    b'c' => return Ok(args),
                    b'f' => 0x0c,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'v' => 0x0b,
                    other => {
                        return fatal(
                            &[&b"invalid sequence '\\"[..], &[other], b"' in -S"].concat(),
                        );
                    }
                };
            }
            b'$' if !sq => {
                let Some(name) = scan_varname(&s[i..]) else {
                    let mut msg = b"only ${VARNAME} expansion is supported, error at: ".to_vec();
                    msg.extend_from_slice(&s[i..]);
                    return Err(Error::Fatal(msg));
                };
                match (ctx.getenv)(name) {
                    Some(value) => {
                        start_new_arg(&mut args, &mut sep);
                        let mut msg = b"expanding ${".to_vec();
                        msg.extend_from_slice(name);
                        msg.extend_from_slice(b"} into ");
                        msg.extend_from_slice(ctx.quote(&value).as_bytes());
                        msg.push(b'\n');
                        ctx.devmsg(debug, &msg);
                        if let Some(last) = args.last_mut() {
                            last.extend_from_slice(&value);
                        }
                    }
                    None => {
                        let mut msg = b"replacing ${".to_vec();
                        msg.extend_from_slice(name);
                        msg.extend_from_slice(b"} with null string\n");
                        ctx.devmsg(debug, &msg);
                    }
                }
                // `${` と名前と `}`
                i += name.len() + 3;
                continue;
            }
            _ => {}
        }
        start_new_arg(&mut args, &mut sep);
        if let Some(last) = args.last_mut() {
            last.push(newc);
        }
        i += 1;
    }
    if sq || dq {
        return fatal(b"no terminating quote in -S string");
    }
    Ok(args)
}

/// `s` (`$` で始まる) が `${VARNAME}` (英字か `_` で始まり、英数字か `_` が続く) なら VARNAME。
fn scan_varname(s: &[u8]) -> Option<&[u8]> {
    let rest = s.strip_prefix(b"${")?;
    let first = *rest.first()?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    let len = rest
        .iter()
        .take_while(|&&b| b.is_ascii_alphanumeric() || b == b'_')
        .count();
    (rest.get(len) == Some(&b'}')).then_some(&rest[..len])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn getenv(name: &[u8]) -> Option<Vec<u8>> {
        match name {
            b"A" => Some(b"x y".to_vec()),
            b"E" => Some(Vec::new()),
            _ => None,
        }
    }

    fn run(args: &[&str]) -> (Result<Command, Error>, String) {
        let mut log = Vec::new();
        let mut ctx = Context {
            log: &mut log,
            utf8: false,
            getenv: &getenv,
        };
        let r = parse(args.iter().map(OsString::from), &mut ctx);
        (r, String::from_utf8(log).unwrap())
    }

    fn opts(args: &[&str]) -> Options {
        match run(args).0 {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn operands(args: &[&str]) -> Vec<OsString> {
        opts(args).operands
    }

    fn split(s: &str) -> Result<Vec<String>, Error> {
        let mut log = Vec::new();
        let mut ctx = Context {
            log: &mut log,
            utf8: false,
            getenv: &getenv,
        };
        split_string(s.as_bytes(), false, &mut ctx).map(|v| {
            v.into_iter()
                .map(|w| String::from_utf8(w).unwrap())
                .collect()
        })
    }

    fn fatal(s: &str) -> String {
        match split(s) {
            Err(Error::Fatal(m)) => String::from_utf8(m).unwrap(),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn basic_options() {
        let o = opts(&["-i0v", "-u", "A", "--unset=B", "-C/tmp", "X=1", "cmd", "-i"]);
        assert!(o.ignore_environment && o.null && o.debug);
        assert_eq!(o.unset, ["A", "B"]);
        assert_eq!(o.chdir.as_deref(), Some("/tmp".as_ref()));
        assert_eq!(o.operands, ["X=1", "cmd", "-i"]);
        assert_eq!(operands(&["--", "-", "-i"]), ["-", "-i"]);
        assert_eq!(run(&["--he", "-x"]).0, Ok(Command::Help));
        assert_eq!(run(&["--vers"]).0, Ok(Command::Version));
    }

    #[test]
    fn usage_errors() {
        assert_eq!(
            run(&["-x"]).0,
            Err(Error::Usage(vec![b"invalid option -- 'x'".to_vec()]))
        );
        assert_eq!(
            run(&["-i cmd"]).0,
            Err(Error::Usage(vec![
                b"invalid option -- ' '".to_vec(),
                b"use -[v]S to pass options in shebang lines".to_vec()
            ]))
        );
        assert_eq!(
            run(&["--default-signal=INT,nope"]).0,
            Err(Error::Usage(vec![b"'nope': invalid signal".to_vec()]))
        );
    }

    #[test]
    fn split_string_restarts_parsing() {
        assert_eq!(
            operands(&["-S", "-i A=1 cmd", "arg"]),
            ["A=1", "cmd", "arg"]
        );
        let o = opts(&["-vS-i  -u X", "-S", "-0"]);
        assert!(o.ignore_environment && o.null);
        assert_eq!(o.unset, ["X"]);
        let (r, log) = run(&["-vS", "a 'b c'"]);
        assert!(matches!(r, Ok(Command::Run(_))));
        assert_eq!(
            log,
            "split -S:  'a \\'b c\\''\n into:    'a'\n     &    'b c'\n"
        );
        // 分割の結果が空なら何も出力しない
        assert_eq!(run(&["-vS", "#x"]).1, "");
    }

    #[test]
    fn split_quotes_and_escapes() {
        assert_eq!(split("a  b\tc").unwrap(), ["a", "b", "c"]);
        assert_eq!(split("'' \"\" x").unwrap(), ["", "", "x"]);
        assert_eq!(split("'a b'\"c d\"e").unwrap(), ["a bc de"]);
        assert_eq!(split(r"'\\ \' \n'").unwrap(), [r"\ ' \n"]);
        assert_eq!(split(r#""\_\n\t\"" a\_b"#).unwrap(), [" \n\t\"", "a", "b"]);
        assert_eq!(split(r"a\cb c").unwrap(), ["a"]);
        assert_eq!(split("a #b c").unwrap(), ["a"]);
        assert_eq!(split("a#b").unwrap(), ["a#b"]);
        assert_eq!(split(r"\#a").unwrap(), ["#a"]);
        assert_eq!(split("").unwrap(), Vec::<String>::new());
    }

    #[test]
    fn split_variables() {
        assert_eq!(split("${A}").unwrap(), ["x y"]);
        assert_eq!(split("p${A}s").unwrap(), ["px ys"]);
        assert_eq!(split("a ${N} b").unwrap(), ["a", "b"]);
        assert_eq!(split("${N}").unwrap(), Vec::<String>::new());
        assert_eq!(split("${E}").unwrap(), [""]);
        assert_eq!(split("'${A}'").unwrap(), ["${A}"]);
        assert_eq!(split("\"${A}\"").unwrap(), ["x y"]);
        assert_eq!(
            fatal("a $A b"),
            "only ${VARNAME} expansion is supported, error at: $A b"
        );
        assert_eq!(
            fatal("${1x}"),
            "only ${VARNAME} expansion is supported, error at: ${1x}"
        );
    }

    #[test]
    fn split_errors() {
        assert_eq!(fatal("'a"), "no terminating quote in -S string");
        assert_eq!(fatal("\"a"), "no terminating quote in -S string");
        assert_eq!(fatal("a\\"), "invalid backslash at end of string in -S");
        assert_eq!(fatal("\\q"), "invalid sequence '\\q' in -S");
        assert_eq!(
            fatal("\"\\c\""),
            "'\\c' must not appear in double-quoted -S string"
        );
        // `\c` の後ろの閉じていない引用符は確認しない
        assert_eq!(split("'a' \\c '").unwrap(), ["a"]);
    }
}
