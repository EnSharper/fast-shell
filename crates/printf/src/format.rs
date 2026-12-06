//! 書式の解析と実行 (GNU printf の `print_formatted`・`print_direc`・`print_esc`)。
//!
//! 書式は最初に 1 回だけ解析して [`Item`] の列にし、引数が残っている間それを繰り返し実行する
//! (GNU は繰り返すたびに書式を読み直すが、結果は同じ)。解析中に見つけたエラー (不正な変換指定・
//! エスケープ) は、その位置に達したときに報告するため [`Item`] として残し、そこで解析を終える。

use fsh_common::f80::printf::{Flags as FloatFlags, Formatter, Piece, Rendered, Spec};
use fsh_common::f80::F80;
use fsh_common::quote::locale_quote_bytes;

use crate::args::Args;
use crate::number::{self, Warning};
use crate::output::Output;

/// `INT_MAX` (glibc の幅・精度の上限)。
const INT_MAX: i64 = i32::MAX as i64;

/// glibc の `printf` が 1 回の呼び出しで出力できる長さの上限 (この長さ以上は `EOVERFLOW`)。
const MAX_CONVERSION_LEN: usize = i32::MAX as usize - 1;

/// 処理を打ち切る理由。
#[derive(Debug, PartialEq, Eq)]
pub enum Exit {
    /// `\c`: 終了コード 0 で終了する。
    Stop,
    /// エラーで終了する (メッセージは表示済み)。
    Fatal,
}

/// 幅・精度の指定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Amount {
    None,
    /// 書式に書かれた値 (`INT_MAX` を超えたら `None` で、glibc は `EOVERFLOW` になる)。
    Literal(Option<u32>),
    /// `*` (引数から取る)。
    Star,
}

/// 変換指定。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Directive {
    left: bool,
    plus: bool,
    space: bool,
    alt: bool,
    zero: bool,
    width: Amount,
    precision: Amount,
    /// 変換文字。不正なら `valid` が偽。
    conv: u8,
    valid: bool,
    /// 変換指定の文字列 (`%` から変換文字まで。エラーメッセージ用)。
    text: Vec<u8>,
}

/// 解析した書式の要素。
#[derive(Clone, Debug, PartialEq, Eq)]
enum Item {
    /// そのまま出力するバイト列 (エスケープは解釈済み)。
    Literal(Vec<u8>),
    /// `\c`。
    Stop,
    /// エラー (表示するメッセージ)。
    Error(Vec<u8>),
    /// `%b`。
    Escaped,
    /// `%q`。
    Quoted,
    Directive(Box<Directive>),
}

/// 解析した書式。
#[derive(Debug)]
pub struct Format {
    items: Vec<Item>,
}

/// エスケープの解析の結果。
enum Escape {
    Bytes,
    Stop,
    Error(Vec<u8>),
}

fn hex_value(c: u8) -> Option<u32> {
    char::from(c).to_digit(16)
}

/// `\` で始まるエスケープ (`s[0] == b'\\'`) を解釈して `out` に追加し、
/// 読んだ長さ (バックスラッシュを含む) と結果を返す。`octal_0` は `%b` の形式
/// (`\0NNN`) か。
fn escape(s: &[u8], octal_0: bool, utf8: bool, out: &mut Vec<u8>) -> (usize, Escape) {
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let mut p = 1;
    let c = at(p);
    if c == b'x' {
        p += 1;
        let mut value = 0u32;
        let start = p;
        while p - start < 2 {
            match hex_value(at(p)) {
                Some(d) => value = value * 16 + d,
                None => break,
            }
            p += 1;
        }
        if p == start {
            return (
                p,
                Escape::Error(b"missing hexadecimal number in escape".to_vec()),
            );
        }
        out.push(value as u8);
    } else if (b'0'..=b'7').contains(&c) {
        if octal_0 && c == b'0' {
            p += 1;
        }
        let start = p;
        let mut value = 0u32;
        while p - start < 3 && (b'0'..=b'7').contains(&at(p)) {
            value = value * 8 + u32::from(at(p) - b'0');
            p += 1;
        }
        out.push(value as u8);
    } else if c != 0 && b"\"\\abcefnrtv".contains(&c) {
        p += 1;
        out.push(match c {
            b'a' => 0x07,
            b'b' => 0x08,
            b'c' => return (p, Escape::Stop),
            b'e' => 0x1b,
            b'f' => 0x0c,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'v' => 0x0b,
            other => other,
        });
    } else if c == b'u' || c == b'U' {
        let digits = if c == b'u' { 4 } else { 8 };
        p += 1;
        let mut value = 0u32;
        for _ in 0..digits {
            match hex_value(at(p)) {
                Some(d) => value = value.wrapping_mul(16).wrapping_add(d),
                None => {
                    return (
                        p,
                        Escape::Error(b"missing hexadecimal number in escape".to_vec()),
                    )
                }
            }
            p += 1;
        }
        if (0xd800..=0xdfff).contains(&value) {
            let msg = format!(
                "invalid universal character name \\{}{value:0digits$x}",
                char::from(c)
            );
            return (p, Escape::Error(msg.into_bytes()));
        }
        unicode_char(value, utf8, out);
    } else {
        out.push(b'\\');
        if c != 0 {
            out.push(c);
            p += 1;
        }
    }
    (p, Escape::Bytes)
}

/// gnulib の `print_unicode_char (stdout, code, 0)`。
///
/// UTF-8 のロケールでは UTF-8 にする。それ以外 (C ロケール) では glibc の `iconv` で ASCII に
/// 変換できるもの (U+0000〜U+007F) だけを出力し、タグ文字 (U+E0000〜U+E007F) は何も出さない。
/// 変換できなければ `\uXXXX` / `\UXXXXXXXX` (大文字の 16 進数) を出力する。
fn unicode_char(code: u32, utf8: bool, out: &mut Vec<u8>) {
    if utf8 {
        if let Some(c) = char::from_u32(code) {
            let mut buf = [0; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            return;
        }
    } else if code < 0x80 {
        out.push(code as u8);
        return;
    } else if (0xe0000..=0xe007f).contains(&code) {
        return;
    }
    let s = if code < 0x10000 {
        format!("\\u{code:04X}")
    } else {
        format!("\\U{code:08X}")
    };
    out.extend_from_slice(s.as_bytes());
}

/// 書式に書かれた 10 進数 (幅・精度)。`INT_MAX` を超えたら `None`。
fn literal_amount(s: &[u8], i: &mut usize) -> Option<u32> {
    let mut v: Option<u32> = Some(0);
    while let Some(&c) = s.get(*i).filter(|c| c.is_ascii_digit()) {
        v = v
            .and_then(|v| v.checked_mul(10))
            .and_then(|v| v.checked_add(u32::from(c - b'0')))
            .filter(|&v| i64::from(v) <= INT_MAX);
        *i += 1;
    }
    v
}

impl Format {
    /// 書式を解析する。
    pub fn parse(fmt: &[u8], utf8: bool) -> Format {
        let at = |i: usize| fmt.get(i).copied().unwrap_or(0);
        let mut items = Vec::new();
        let mut lit = Vec::new();
        let mut i = 0;
        while i < fmt.len() {
            match fmt[i] {
                b'%' => {
                    let start = i;
                    i += 1;
                    match at(i) {
                        b'%' => {
                            lit.push(b'%');
                            i += 1;
                            continue;
                        }
                        b'b' | b'q' => {
                            flush_literal(&mut lit, &mut items);
                            items.push(if at(i) == b'b' {
                                Item::Escaped
                            } else {
                                Item::Quoted
                            });
                            i += 1;
                            continue;
                        }
                        _ => {}
                    }
                    flush_literal(&mut lit, &mut items);
                    let d = parse_directive(fmt, start, &mut i);
                    let valid = d.valid;
                    items.push(Item::Directive(Box::new(d)));
                    if !valid {
                        break;
                    }
                }
                b'\\' => {
                    let (len, r) = escape(&fmt[i..], false, utf8, &mut lit);
                    i += len;
                    match r {
                        Escape::Bytes => {}
                        Escape::Stop => {
                            flush_literal(&mut lit, &mut items);
                            items.push(Item::Stop);
                            break;
                        }
                        Escape::Error(msg) => {
                            flush_literal(&mut lit, &mut items);
                            items.push(Item::Error(msg));
                            break;
                        }
                    }
                }
                _ => {
                    // 次の特殊文字までをまとめて追加する
                    let end = fmt[i..]
                        .iter()
                        .position(|&c| c == b'%' || c == b'\\')
                        .map_or(fmt.len(), |k| i + k);
                    lit.extend_from_slice(&fmt[i..end]);
                    i = end;
                }
            }
        }
        flush_literal(&mut lit, &mut items);
        Format { items }
    }
}

fn flush_literal(lit: &mut Vec<u8>, items: &mut Vec<Item>) {
    if !lit.is_empty() {
        items.push(Item::Literal(std::mem::take(lit)));
    }
}

/// `%` (位置 `start`) に続く変換指定を解析する。`i` は `%` の次を指し、変換文字の次まで進める。
fn parse_directive(fmt: &[u8], start: usize, i: &mut usize) -> Directive {
    let at = |i: usize| fmt.get(i).copied().unwrap_or(0);
    // ok[c]: 変換文字 c を許すか (GNU の `ok` 配列)
    let mut ok = *b"aAcdeEfFgGiosuxX";
    let mut forbid = |chars: &[u8]| {
        for c in &mut ok {
            if chars.contains(c) {
                *c = 0;
            }
        }
    };
    let mut d = Directive {
        left: false,
        plus: false,
        space: false,
        alt: false,
        zero: false,
        width: Amount::None,
        precision: Amount::None,
        conv: 0,
        valid: false,
        text: Vec::new(),
    };
    loop {
        match at(*i) {
            b'I' | b'\'' => forbid(b"aAceEosxX"),
            b'-' => d.left = true,
            b'+' => d.plus = true,
            b' ' => d.space = true,
            b'#' => {
                d.alt = true;
                forbid(b"cdisu");
            }
            b'0' => {
                d.zero = true;
                forbid(b"cs");
            }
            _ => break,
        }
        *i += 1;
    }
    if at(*i) == b'*' {
        *i += 1;
        d.width = Amount::Star;
    } else if at(*i).is_ascii_digit() {
        d.width = Amount::Literal(literal_amount(fmt, i));
    }
    if at(*i) == b'.' {
        *i += 1;
        forbid(b"c");
        if at(*i) == b'*' {
            *i += 1;
            d.precision = Amount::Star;
        } else {
            d.precision = Amount::Literal(literal_amount(fmt, i));
        }
    }
    while matches!(at(*i), b'l' | b'L' | b'h' | b'j' | b't' | b'z') {
        *i += 1;
    }
    d.conv = at(*i);
    d.valid = d.conv != 0 && ok.contains(&d.conv);
    let end = (*i + 1).min(fmt.len());
    d.text = fmt[start..end].to_vec();
    *i = end;
    d
}

/// 書式を実行する状態。
pub struct Printer<'o> {
    pub out: &'o mut Output,
    pub utf8: bool,
    pub posixly_correct: bool,
    /// 終了コード。
    pub status: i32,
    /// 浮動小数点数の書式化 (作業用のバッファを使い回す)。
    float: Option<Box<(Formatter, Rendered)>>,
}

impl<'o> Printer<'o> {
    pub fn new(out: &'o mut Output, utf8: bool, posixly_correct: bool) -> Self {
        Printer {
            out,
            utf8,
            posixly_correct,
            status: 0,
            float: None,
        }
    }

    /// `prog: msg` を標準エラーに出す (GNU の `error` と同じく、先に標準出力を書き出す)。
    pub fn error(&mut self, msg: &[u8]) {
        self.out.flush();
        fsh_common::report_error_bytes(crate::PROG, msg);
    }

    fn quote(&self, s: &[u8]) -> String {
        locale_quote_bytes(s, self.utf8)
    }

    /// 数値の解釈の警告を表示する。
    fn warn(&mut self, arg: &[u8], w: Option<Warning<'_>>) {
        let Some(w) = w else { return };
        let msg = match w {
            Warning::TrailingChars(rest) => {
                let mut m = b"warning: ".to_vec();
                m.extend_from_slice(rest);
                m.extend_from_slice(
                    b": character(s) following character constant have been ignored",
                );
                m
            }
            Warning::Range => {
                format!("{}: Numerical result out of range", self.quote(arg)).into_bytes()
            }
            Warning::NotNumeric => {
                format!("{}: expected a numeric value", self.quote(arg)).into_bytes()
            }
            Warning::Partial => {
                format!("{}: value not completely converted", self.quote(arg)).into_bytes()
            }
        };
        if w.is_error() {
            self.status = 1;
        }
        self.error(&msg);
    }

    fn imax(&mut self, arg: &[u8]) -> i64 {
        let (v, w) = number::to_imax(arg, self.utf8, self.posixly_correct);
        self.warn(arg, w);
        v
    }

    /// 書式を 1 回実行し、使った引数の数を返す (GNU の `print_formatted`)。
    pub fn run_once(&mut self, fmt: &Format, args: Args<'_>) -> Result<usize, Exit> {
        let mut used = 0;
        let next = |used: &mut usize| -> Option<&[u8]> {
            let a = args.get(*used);
            if a.is_some() {
                *used += 1;
            }
            a
        };
        for item in &fmt.items {
            match item {
                Item::Literal(s) => {
                    self.out.buf.extend_from_slice(s);
                    self.out.maybe_flush();
                }
                Item::Stop => return Err(Exit::Stop),
                Item::Error(msg) => {
                    self.error(msg);
                    return Err(Exit::Fatal);
                }
                Item::Escaped => {
                    if let Some(a) = next(&mut used) {
                        self.escaped(a)?;
                    }
                }
                Item::Quoted => {
                    if let Some(a) = next(&mut used) {
                        self.quoted(a);
                    }
                }
                Item::Directive(d) => {
                    let width = match d.width {
                        Amount::None => None,
                        Amount::Literal(w) => Some(w.map(i64::from)),
                        Amount::Star => Some(match next(&mut used) {
                            Some(a) => {
                                let w = self.imax(a);
                                if !(i64::from(i32::MIN)..=INT_MAX).contains(&w) {
                                    let msg = format!("invalid field width: {}", self.quote(a));
                                    self.error(msg.as_bytes());
                                    return Err(Exit::Fatal);
                                }
                                // glibc は INT_MIN の符号を反転できず EOVERFLOW になる
                                (w != i64::from(i32::MIN)).then_some(w)
                            }
                            None => Some(0),
                        }),
                    };
                    let precision = match d.precision {
                        Amount::None => None,
                        Amount::Literal(p) => Some(p.map(i64::from)),
                        Amount::Star => Some(Some(match next(&mut used) {
                            Some(a) => {
                                let p = self.imax(a);
                                if p > INT_MAX {
                                    let msg = format!("invalid precision: {}", self.quote(a));
                                    self.error(msg.as_bytes());
                                    return Err(Exit::Fatal);
                                }
                                p.max(-1)
                            }
                            None => 0,
                        })),
                    };
                    if !d.valid {
                        let mut msg = d.text.clone();
                        msg.extend_from_slice(b": invalid conversion specification");
                        self.error(&msg);
                        return Err(Exit::Fatal);
                    }
                    let arg = next(&mut used).unwrap_or(b"");
                    self.directive(d, width, precision, arg);
                }
            }
        }
        Ok(used)
    }

    /// `%b`: 引数のエスケープを解釈して出力する。
    fn escaped(&mut self, arg: &[u8]) -> Result<(), Exit> {
        let mut i = 0;
        while i < arg.len() {
            let end = arg[i..]
                .iter()
                .position(|&c| c == b'\\')
                .map_or(arg.len(), |k| i + k);
            self.out.buf.extend_from_slice(&arg[i..end]);
            i = end;
            if i == arg.len() {
                break;
            }
            let (len, r) = escape(&arg[i..], true, self.utf8, &mut self.out.buf);
            i += len;
            match r {
                Escape::Bytes => {}
                Escape::Stop => return Err(Exit::Stop),
                Escape::Error(msg) => {
                    self.error(&msg);
                    return Err(Exit::Fatal);
                }
            }
            self.out.maybe_flush();
        }
        self.out.maybe_flush();
        Ok(())
    }

    /// `%q`: シェルの入力として使える形で出力する (gnulib の `shell_escape_quoting_style`)。
    fn quoted(&mut self, arg: &[u8]) {
        if crate::shquote::is_plain(arg) {
            self.out.buf.extend_from_slice(arg);
        } else {
            let q = crate::shquote::shell_escape(arg, self.utf8);
            self.out.buf.extend_from_slice(&q);
        }
        self.out.maybe_flush();
    }

    /// 変換指定を 1 つ実行する (GNU の `print_direc`)。`width`・`precision` は
    /// 指定があれば `Some` で、書式の値が `INT_MAX` を超えていれば `Some(None)`。
    fn directive(
        &mut self,
        d: &Directive,
        width: Option<Option<i64>>,
        precision: Option<Option<i64>>,
        arg: &[u8],
    ) {
        enum Value {
            Signed(i64),
            Unsigned(u64),
            Float(F80),
            Char(u8),
            Str,
        }
        // 引数の解釈 (警告) は書式化の失敗より先
        let value = match d.conv {
            b'd' | b'i' => Value::Signed(self.imax(arg)),
            b'o' | b'u' | b'x' | b'X' => {
                let (v, w) = number::to_umax(arg, self.utf8, self.posixly_correct);
                self.warn(arg, w);
                Value::Unsigned(v)
            }
            b'c' => Value::Char(arg.first().copied().unwrap_or(0)),
            b's' => Value::Str,
            _ => {
                let (v, w) = number::to_long_double(arg, self.utf8, self.posixly_correct);
                self.warn(arg, w);
                Value::Float(v)
            }
        };
        // 書式の幅・精度が INT_MAX を超えていると glibc は EOVERFLOW で何も出力しない
        let (Some(width), Some(precision)) = (
            width.map_or(Some(None), |w| w.map(Some)),
            precision.map_or(Some(None), |p| p.map(Some)),
        ) else {
            self.out.overflow = true;
            return;
        };
        let mut left = d.left;
        let width = match width {
            Some(w) if w < 0 => {
                left = true;
                w.unsigned_abs()
            }
            Some(w) => w.unsigned_abs(),
            None => 0,
        };
        // 負の精度は指定なし
        let precision = precision.filter(|&p| p >= 0).map(|p| p.unsigned_abs());
        let width = usize::try_from(width).unwrap_or(usize::MAX);
        let precision = precision.map(|p| usize::try_from(p).unwrap_or(usize::MAX));
        match value {
            Value::Signed(v) => {
                let sign: &[u8] = if v < 0 {
                    b"-"
                } else if d.plus {
                    b"+"
                } else if d.space {
                    b" "
                } else {
                    b""
                };
                self.integer(
                    sign,
                    b"",
                    v.unsigned_abs(),
                    10,
                    false,
                    left,
                    d.zero,
                    width,
                    precision,
                );
            }
            Value::Unsigned(v) => {
                let (base, upper, prefix): (u64, bool, &[u8]) = match d.conv {
                    b'o' => (8, false, b""),
                    b'u' => (10, false, b""),
                    b'x' => (16, false, if d.alt && v != 0 { b"0x" } else { b"" }),
                    _ => (16, true, if d.alt && v != 0 { b"0X" } else { b"" }),
                };
                let octal_alt = d.conv == b'o' && d.alt;
                let prefix: &[u8] = if octal_alt { b"o" } else { prefix };
                self.integer(b"", prefix, v, base, upper, left, d.zero, width, precision);
            }
            Value::Char(c) => self.padded(&[c], width, left),
            Value::Str => {
                let s = match precision {
                    Some(p) if p < arg.len() => &arg[..p],
                    _ => arg,
                };
                self.padded(s, width, left);
            }
            Value::Float(v) => {
                let spec = Spec {
                    prefix: Vec::new(),
                    suffix: Vec::new(),
                    flags: FloatFlags {
                        left,
                        plus: d.plus,
                        space: d.space,
                        alt: d.alt,
                        zero: d.zero,
                    },
                    width,
                    precision,
                    conv: d.conv,
                };
                let fr = self.float.get_or_insert_with(|| {
                    Box::new((Formatter::new(spec.clone()), Rendered::default()))
                });
                let (f, r) = &mut **fr;
                f.spec = spec;
                f.render(v, r);
                // `self.too_long` は `self.float` の借用と重なるため、フィールドを直接扱う
                if r.len() >= MAX_CONVERSION_LEN {
                    self.out.overflow = true;
                } else {
                    if let Some(bytes) = r.as_contiguous() {
                        self.out.buf.extend_from_slice(bytes);
                    } else {
                        for p in r.pieces() {
                            match p {
                                Piece::Bytes(s) => self.out.buf.extend_from_slice(s),
                                Piece::Run(b, n) => self.out.repeat(b, n),
                            }
                        }
                    }
                    self.out.maybe_flush();
                }
            }
        }
    }

    /// 1 つの変換の出力が `len` バイトになるとき、glibc の `printf` が失敗する長さか。
    ///
    /// glibc 2.39 は 1 回の呼び出しの出力が `INT_MAX - 1` バイト以上になると `EOVERFLOW` で
    /// 何も出力しない (GNU はその変換を捨てて続け、最後に `write error`)。その場合は
    /// overflow を記録して真を返す。
    fn too_long(&mut self, len: usize) -> bool {
        if len >= MAX_CONVERSION_LEN {
            self.out.overflow = true;
            return true;
        }
        false
    }

    /// `s` を幅 `width` に空白で埋めて出力する。
    fn padded(&mut self, s: &[u8], width: usize, left: bool) {
        if self.too_long(s.len().max(width)) {
            return;
        }
        let pad = width.saturating_sub(s.len());
        if !left {
            self.out.repeat(b' ', pad);
        }
        self.out.buf.extend_from_slice(s);
        if left {
            self.out.repeat(b' ', pad);
        }
        self.out.maybe_flush();
    }

    /// 整数を glibc の `printf` と同じ規則で出力する。`prefix` が `b"o"` なら `%#o`
    /// (先頭が 0 でなければ 0 を付ける)。
    #[expect(clippy::too_many_arguments, reason = "printf の変換指定の各要素")]
    fn integer(
        &mut self,
        sign: &[u8],
        prefix: &[u8],
        v: u64,
        base: u64,
        upper: bool,
        left: bool,
        zero: bool,
        width: usize,
        precision: Option<usize>,
    ) {
        let mut buf = [0u8; 64];
        let mut n = buf.len();
        let digits: &[u8] = if upper {
            b"0123456789ABCDEF"
        } else {
            b"0123456789abcdef"
        };
        let mut x = v;
        if !(v == 0 && precision == Some(0)) {
            loop {
                n -= 1;
                buf[n] = digits[(x % base) as usize];
                x /= base;
                if x == 0 {
                    break;
                }
            }
        }
        let body = &buf[n..];
        let mut zeros = precision.map_or(0, |p| p.saturating_sub(body.len()));
        let prefix: &[u8] = if prefix == b"o" {
            if zeros == 0 && body.first() != Some(&b'0') {
                zeros = 1;
            }
            b""
        } else {
            prefix
        };
        let len = sign.len() + prefix.len() + zeros + body.len();
        if self.too_long(len.max(width)) {
            return;
        }
        let pad = width.saturating_sub(len);
        if left {
            self.out.buf.extend_from_slice(sign);
            self.out.buf.extend_from_slice(prefix);
            self.out.repeat(b'0', zeros);
            self.out.buf.extend_from_slice(body);
            self.out.repeat(b' ', pad);
        } else if zero && precision.is_none() {
            self.out.buf.extend_from_slice(sign);
            self.out.buf.extend_from_slice(prefix);
            self.out.repeat(b'0', pad + zeros);
            self.out.buf.extend_from_slice(body);
        } else {
            self.out.repeat(b' ', pad);
            self.out.buf.extend_from_slice(sign);
            self.out.buf.extend_from_slice(prefix);
            self.out.repeat(b'0', zeros);
            self.out.buf.extend_from_slice(body);
        }
        self.out.maybe_flush();
    }
}
