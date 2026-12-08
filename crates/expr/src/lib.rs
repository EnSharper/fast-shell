//! `expr`: 式を評価して結果を標準出力に書く (GNU coreutils 互換)。
//!
//! 式の解析と評価は GNU 9.4 の `src/expr.c` の再帰下降をそのまま移植している (構文木を作らずに
//! その場で評価し、`|` と `&` の右辺は評価が要らなければ `evaluate` を偽にして読み進める)。
//! 整数は任意精度 ([`num`])、`:`・`match` の正規表現は `fsh_common::regex`、UTF-8 ロケールでの
//! 文字の区切りは [`mb`] にある。

mod mb;
mod num;

use std::borrow::Cow;
use std::cmp::Ordering;
use std::ffi::OsString;

use fsh_common::quote::locale_quote_bytes;
use fsh_common::regex::{Regex, Syntax};
use fsh_common::{io_error_message, is_broken_pipe, osstr};

use num::Num;

const PROG: &str = "expr";

/// 式が空文字列・0 でないときの終了コード。
const EXIT_TRUE: i32 = 0;
/// 式が空文字列か 0 のときの終了コード。
const EXIT_NULL: i32 = 1;
/// 式が不正なときの終了コード (GNU の `EXPR_INVALID`)。
const EXPR_INVALID: i32 = 2;
/// 内部のエラー (正規表現の照合の失敗・書き込みエラー) の終了コード (GNU の `EXPR_FAILURE`)。
const EXPR_FAILURE: i32 = 3;

const HELP: &str = "\
Usage: expr EXPRESSION
  or:  expr OPTION

      --help        display this help and exit
      --version     output version information and exit

Print the value of EXPRESSION to standard output.  A blank line below
separates increasing precedence groups.  EXPRESSION may be:

  ARG1 | ARG2       ARG1 if it is neither null nor 0, otherwise ARG2

  ARG1 & ARG2       ARG1 if neither argument is null or 0, otherwise 0

  ARG1 < ARG2       ARG1 is less than ARG2
  ARG1 <= ARG2      ARG1 is less than or equal to ARG2
  ARG1 = ARG2       ARG1 is equal to ARG2
  ARG1 != ARG2      ARG1 is unequal to ARG2
  ARG1 >= ARG2      ARG1 is greater than or equal to ARG2
  ARG1 > ARG2       ARG1 is greater than ARG2

  ARG1 + ARG2       arithmetic sum of ARG1 and ARG2
  ARG1 - ARG2       arithmetic difference of ARG1 and ARG2

  ARG1 * ARG2       arithmetic product of ARG1 and ARG2
  ARG1 / ARG2       arithmetic quotient of ARG1 divided by ARG2
  ARG1 % ARG2       arithmetic remainder of ARG1 divided by ARG2

  STRING : REGEXP   anchored pattern match of REGEXP in STRING

  match STRING REGEXP        same as STRING : REGEXP
  substr STRING POS LENGTH   substring of STRING, POS counted from 1
  index STRING CHARS         index in STRING where any CHARS is found, or 0
  length STRING              length of STRING
  + TOKEN                    interpret TOKEN as a string, even if it is a
                               keyword like 'match' or an operator like '/'

  ( EXPRESSION )             value of EXPRESSION

Beware that many operators need to be escaped or quoted for shells.
Comparisons are arithmetic if both ARGs are numbers, else lexicographical.
Pattern matches return the string matched between \\( and \\) or null; if
\\( and \\) are not used, they return the number of characters matched or 0.

Exit status is 0 if EXPRESSION is neither null nor 0, 1 if EXPRESSION is null
or 0, 2 if EXPRESSION is syntactically invalid, and 3 if an error occurred.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// 引数がこれより多いときは、評価を大きなスタックのスレッドで行う (この数までの入れ子なら
/// 1 MiB のスタック (Windows の主スレッドの既定) でもデバッグビルドで足りる)。
const DEEP_ARGS: usize = 128;
/// 評価のスレッドのスタックの大きさの基本の部分。
const STACK_BASE: usize = 1 << 20;
/// 評価のスレッドのスタックの引数 1 つあたりの大きさ。入れ子の 1 段で使うスタックを計測した
/// 最悪の場合 (括弧の 1 段 (引数 2 つ) で、リリースビルドは約 1.5 KiB、デバッグビルドは約 7 KiB)
/// の 2 倍以上。
const STACK_PER_ARG: usize = if cfg!(debug_assertions) {
    8 << 10
} else {
    2 << 10
};

/// コマンド本体。プロセスの引数を評価して終了コードを返す。
pub fn run() -> i32 {
    // GNU の initialize_exit_failure: 標準エラーへの書き込みに失敗したときの終了コード
    fsh_common::closeout::set_exit_failure(EXPR_FAILURE);
    let argv: Vec<OsString> = std::env::args_os().collect();
    let args: Vec<Cow<'_, [u8]>> = argv.iter().skip(1).map(|a| osstr::to_bytes(a)).collect();
    let utf8 = fsh_common::locale::ctype_is_utf8();
    if args.len() <= DEEP_ARGS {
        return run_args(&args, utf8);
    }
    // 括弧や length 等の入れ子は引数の数だけ深くなりうるので、引数の数に比例した大きさの
    // スタックで評価する (GNU は主スレッドのスタックがあふれると異常終了する)。スレッドを
    // 作れなければ (アドレス空間が足りない 32 ビット等) 主スレッドで評価する
    let stack = args
        .len()
        .saturating_mul(STACK_PER_ARG)
        .saturating_add(STACK_BASE);
    std::thread::scope(|scope| {
        match std::thread::Builder::new()
            .stack_size(stack)
            .spawn_scoped(scope, || run_args(&args, utf8))
        {
            Ok(handle) => handle.join().unwrap_or(EXPR_FAILURE),
            Err(_) => run_args(&args, utf8),
        }
    })
}

/// 引数を評価して結果を書き、終了コードを返す。
fn run_args(args: &[Cow<'_, [u8]>], utf8: bool) -> i32 {
    match evaluate(args, utf8) {
        Ok(Outcome::Value(v)) => {
            let mut out = Vec::new();
            v.push_to(&mut out);
            out.push(b'\n');
            let status = if v.is_null() { EXIT_NULL } else { EXIT_TRUE };
            write_output(&out, status)
        }
        Ok(Outcome::Help) => write_output(HELP.as_bytes(), EXIT_TRUE),
        Ok(Outcome::Version) => write_output(
            format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes(),
            EXIT_TRUE,
        ),
        Err(Error::MissingOperand) => {
            fsh_common::getopt::report_usage_error(
                PROG,
                &fsh_common::getopt::UsageError("missing operand".to_owned()),
            );
            EXPR_INVALID
        }
        Err(Error::Invalid(msg)) => {
            fsh_common::report_error_bytes(PROG, msg.as_bytes());
            EXPR_INVALID
        }
        Err(Error::Failure(msg)) => {
            fsh_common::report_error_bytes(PROG, msg.as_bytes());
            EXPR_FAILURE
        }
    }
}

/// 標準出力に書き、終了コードを返す。
fn write_output(data: &[u8], status: i32) -> i32 {
    // 読み手が先に終了した場合は、シグナルで終了せずに静かに終了する
    fsh_common::signal::ignore_sigpipe();
    match fsh_common::write_stdout(data) {
        Ok(()) => status,
        Err(e) if is_broken_pipe(&e) => status,
        // GNU は initialize_exit_failure (EXPR_FAILURE) により close_stdout の失敗を 3 で終了する
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            EXPR_FAILURE
        }
    }
}

/// 評価の結果。
#[derive(Debug, PartialEq, Eq)]
enum Outcome<'a> {
    Value(Value<'a>),
    Help,
    Version,
}

/// エラー。メッセージはプログラム名を含まない。
#[derive(Debug, PartialEq, Eq)]
enum Error {
    /// 引数が無い (`missing operand` と `Try ...` の 2 行。終了コード 2)。
    MissingOperand,
    /// 式が不正 (終了コード 2)。
    Invalid(String),
    /// 内部のエラー (終了コード 3)。
    Failure(String),
}

type Result<T> = std::result::Result<T, Error>;

/// 値 (GNU の `VALUE`)。
#[derive(Clone, Debug, PartialEq, Eq)]
enum Value<'a> {
    Int(Num),
    Str(Cow<'a, [u8]>),
}

impl<'a> Value<'a> {
    fn int(v: i64) -> Self {
        Value::Int(Num::Small(v))
    }

    /// 空文字列か 0 か (GNU の `null`)。文字列は `-?0*` (空でない) の形なら 0 とみなす。
    fn is_null(&self) -> bool {
        match self {
            Value::Int(n) => n.is_zero(),
            Value::Str(s) => {
                if s.is_empty() {
                    return true;
                }
                let rest = s.strip_prefix(b"-").unwrap_or(s);
                !rest.is_empty() && rest.iter().all(|&b| b == b'0')
            }
        }
    }

    fn push_to(&self, out: &mut Vec<u8>) {
        match self {
            Value::Int(n) => n.push_decimal(out),
            Value::Str(s) => out.extend_from_slice(s),
        }
    }

    /// 文字列にする (GNU の `tostring`)。
    fn into_bytes(self) -> Cow<'a, [u8]> {
        match self {
            Value::Int(n) => {
                let mut out = Vec::new();
                n.push_decimal(&mut out);
                Cow::Owned(out)
            }
            Value::Str(s) => s,
        }
    }

    /// 整数にする (GNU の `toarith`)。整数の形でなければ `None`。
    fn to_num(&self) -> Option<Num> {
        match self {
            Value::Int(n) => Some(n.clone()),
            Value::Str(s) => looks_like_integer(s).then(|| Num::parse(s)),
        }
    }
}

/// `-?[0-9]+` の形か (GNU の `looks_like_integer`)。
fn looks_like_integer(s: &[u8]) -> bool {
    let digits = s.strip_prefix(b"-").unwrap_or(s);
    !digits.is_empty() && digits.iter().all(u8::is_ascii_digit)
}

/// 整数の形の 2 つの文字列を数として比べる (gnulib の `strintcmp`)。
fn strintcmp(a: &[u8], b: &[u8]) -> Ordering {
    fn split(s: &[u8]) -> (bool, &[u8]) {
        let (neg, d) = match s.strip_prefix(b"-") {
            Some(d) => (true, d),
            None => (false, s),
        };
        let start = d.iter().position(|&c| c != b'0').unwrap_or(d.len());
        let d = &d[start..];
        // -0 は 0 と等しい
        (neg && !d.is_empty(), d)
    }
    let (an, ad) = split(a);
    let (bn, bd) = split(b);
    let mag = || ad.len().cmp(&bd.len()).then_with(|| ad.cmp(bd));
    match (an, bn) {
        (false, false) => mag(),
        (true, true) => mag().reverse(),
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
    }
}

/// プログラム名を除いた引数を評価する (GNU の `main` から `printv` の前まで)。
fn evaluate<'a>(args: &'a [Cow<'a, [u8]>], utf8: bool) -> Result<Outcome<'a>> {
    // GNU の parse_long_options: 引数が 1 つのときだけ --help・--version (一意な省略形を含む) を
    // 解釈する。`=値` 付きや不明なオプションは黙って無視する
    if let [arg] = args {
        if let Some(name) = arg.strip_prefix(b"--") {
            if !name.is_empty() && !name.contains(&b'=') {
                if b"help".starts_with(name) {
                    return Ok(Outcome::Help);
                }
                if b"version".starts_with(name) {
                    return Ok(Outcome::Version);
                }
            }
        }
    }
    // getopt を他に呼ばないので、先頭の `--` はここで取り除く
    let args = match args.split_first() {
        Some((first, rest)) if &**first == b"--" => rest,
        _ => args,
    };
    if args.is_empty() {
        return Err(Error::MissingOperand);
    }
    let mut parser = Parser { args, pos: 0, utf8 };
    let v = parser.eval(true)?;
    if let Some(arg) = parser.peek() {
        return Err(Error::Invalid(format!(
            "syntax error: unexpected argument {}",
            parser.quote(arg)
        )));
    }
    Ok(Outcome::Value(v))
}

/// GNU の expr.c の再帰下降の評価器。
struct Parser<'a> {
    args: &'a [Cow<'a, [u8]>],
    /// 次に読む引数の位置。
    pos: usize,
    /// UTF-8 ロケールか (文字単位で数えるか、引用符を ‘…’ にするか)。
    utf8: bool,
}

impl<'a> Parser<'a> {
    fn quote(&self, s: &[u8]) -> String {
        locale_quote_bytes(s, self.utf8)
    }

    fn peek(&self) -> Option<&'a [u8]> {
        self.args.get(self.pos).map(|a| &**a)
    }

    /// 次の引数が `s` ならそれを読んで真 (GNU の `nextarg`)。
    fn next_is(&mut self, s: &[u8]) -> bool {
        let r = self.peek() == Some(s);
        self.pos += usize::from(r);
        r
    }

    /// 引数が残っていなければ `missing argument after` のエラー (GNU の `require_more_args`)。
    fn require_more_args(&self) -> Result<()> {
        if self.peek().is_none() {
            return Err(self.missing_argument());
        }
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn missing_argument(&self) -> Error {
        Error::Invalid(format!(
            "syntax error: missing argument after {}",
            self.quote(&self.args[self.pos - 1])
        ))
    }

    /// 括弧の中の式の後に `)` が無い場合のエラー。
    #[cold]
    #[inline(never)]
    fn expecting_rparen(&self) -> Error {
        Error::Invalid(match self.peek() {
            None => format!(
                "syntax error: expecting ')' after {}",
                self.quote(&self.args[self.pos - 1])
            ),
            Some(arg) => format!("syntax error: expecting ')' instead of {}", self.quote(arg)),
        })
    }

    /// 次の引数を文字列の値として読む。
    fn take_str(&mut self) -> Value<'a> {
        let s = &self.args[self.pos];
        self.pos += 1;
        Value::Str(Cow::Borrowed(&**s))
    }

    /// 被演算子と括弧 (GNU の `eval7`)。
    fn eval7(&mut self, evaluate: bool) -> Result<Value<'a>> {
        self.require_more_args()?;
        if self.next_is(b"(") {
            let v = self.eval(evaluate)?;
            if !self.next_is(b")") {
                return Err(self.expecting_rparen());
            }
            return Ok(v);
        }
        if self.next_is(b")") {
            return Err(invalid("syntax error: unexpected ')'"));
        }
        Ok(self.take_str())
    }

    /// `match`・`substr`・`index`・`length` と、引用の `+` (GNU の `eval6`)。
    fn eval6(&mut self, evaluate: bool) -> Result<Value<'a>> {
        if self.next_is(b"+") {
            self.require_more_args()?;
            Ok(self.take_str())
        } else if self.next_is(b"length") {
            let r = self.eval6(evaluate)?;
            Ok(self.length(r))
        } else if self.next_is(b"match") {
            let l = self.eval6(evaluate)?;
            let r = self.eval6(evaluate)?;
            if evaluate {
                self.docolon(l, r)
            } else {
                Ok(l)
            }
        } else if self.next_is(b"index") {
            let l = self.eval6(evaluate)?;
            let r = self.eval6(evaluate)?;
            Ok(self.index(l, r))
        } else if self.next_is(b"substr") {
            let l = self.eval6(evaluate)?;
            let i1 = self.eval6(evaluate)?;
            let i2 = self.eval6(evaluate)?;
            Ok(self.substr(l, i1, i2))
        } else {
            self.eval7(evaluate)
        }
    }

    /// `:` (GNU の `eval5`)。
    fn eval5(&mut self, evaluate: bool) -> Result<Value<'a>> {
        let mut l = self.eval6(evaluate)?;
        while self.next_is(b":") {
            let r = self.eval6(evaluate)?;
            if evaluate {
                l = self.docolon(l, r)?;
            }
        }
        Ok(l)
    }

    /// `*`・`/`・`%` (GNU の `eval4`)。
    fn eval4(&mut self, evaluate: bool) -> Result<Value<'a>> {
        let mut l = self.eval5(evaluate)?;
        loop {
            let op = if self.next_is(b"*") {
                b'*'
            } else if self.next_is(b"/") {
                b'/'
            } else if self.next_is(b"%") {
                b'%'
            } else {
                return Ok(l);
            };
            let r = self.eval5(evaluate)?;
            if evaluate {
                l = arith(op, &l, &r)?;
            }
        }
    }

    /// `+`・`-` (GNU の `eval3`)。
    fn eval3(&mut self, evaluate: bool) -> Result<Value<'a>> {
        let mut l = self.eval4(evaluate)?;
        loop {
            let op = if self.next_is(b"+") {
                b'+'
            } else if self.next_is(b"-") {
                b'-'
            } else {
                return Ok(l);
            };
            let r = self.eval4(evaluate)?;
            if evaluate {
                l = arith(op, &l, &r)?;
            }
        }
    }

    /// 比較 (GNU の `eval2`)。
    fn eval2(&mut self, evaluate: bool) -> Result<Value<'a>> {
        let mut l = self.eval3(evaluate)?;
        loop {
            let test: fn(Ordering) -> bool = if self.next_is(b"<") {
                Ordering::is_lt
            } else if self.next_is(b"<=") {
                Ordering::is_le
            } else if self.next_is(b"=") || self.next_is(b"==") {
                Ordering::is_eq
            } else if self.next_is(b"!=") {
                Ordering::is_ne
            } else if self.next_is(b">=") {
                Ordering::is_ge
            } else if self.next_is(b">") {
                Ordering::is_gt
            } else {
                return Ok(l);
            };
            let r = self.eval3(evaluate)?;
            let val = evaluate && test(compare(l, r));
            l = Value::int(i64::from(val));
        }
    }

    /// `&` (GNU の `eval1`)。
    fn eval1(&mut self, evaluate: bool) -> Result<Value<'a>> {
        let mut l = self.eval2(evaluate)?;
        while self.next_is(b"&") {
            let r = self.eval2(evaluate && !l.is_null())?;
            if l.is_null() || r.is_null() {
                l = Value::int(0);
            }
        }
        Ok(l)
    }

    /// `|` (GNU の `eval`)。
    fn eval(&mut self, evaluate: bool) -> Result<Value<'a>> {
        let mut l = self.eval1(evaluate)?;
        while self.next_is(b"|") {
            let r = self.eval1(evaluate && l.is_null())?;
            if l.is_null() {
                l = if r.is_null() { Value::int(0) } else { r };
            }
        }
        Ok(l)
    }

    /// `length STRING`。
    #[inline(never)]
    fn length(&self, v: Value<'a>) -> Value<'a> {
        let s = v.into_bytes();
        let len = if self.utf8 { mb::count(&s) } else { s.len() };
        Value::Int(usize_num(len))
    }

    /// `index STRING CHARS`。
    #[inline(never)]
    fn index(&self, l: Value<'a>, r: Value<'a>) -> Value<'a> {
        let pos = self.logical_cspn(&l.into_bytes(), &r.into_bytes());
        Value::Int(usize_num(pos))
    }

    /// `substr STRING POS LENGTH`。POS か LENGTH が整数でなければ空文字列。
    #[inline(never)]
    fn substr(&self, l: Value<'a>, i1: Value<'a>, i2: Value<'a>) -> Value<'a> {
        let l = l.into_bytes();
        let (Some(pos), Some(len)) = (i1.to_num(), i2.to_num()) else {
            return Value::Str(Cow::Borrowed(b""));
        };
        Value::Str(self.logical_substr(l, getsize(&pos), getsize(&len)))
    }

    /// `STRING : REGEXP` (GNU の `docolon`)。
    #[inline(never)]
    fn docolon(&self, sv: Value<'a>, pv: Value<'a>) -> Result<Value<'a>> {
        let s = sv.into_bytes();
        let p = pv.into_bytes();
        let mut re = Regex::new(&p, Syntax::POSIX_BASIC_LENIENT, self.utf8)
            .map_err(|e| Error::Invalid(e.to_string()))?;
        re.set_newline_anchor(false);
        // 照合の作業領域が上限を超えた場合で、GNU (glibc の re_match が -2 を返し errno が
        // ENOMEM) と同じく理由を付ける
        let matcher_error = |_| {
            Error::Failure(format!(
                "error in regular expression matcher: {}",
                io_error_message(&out_of_memory())
            ))
        };
        if re.group_count() > 0 {
            let caps = re.captures_at(&s, 0).map_err(matcher_error)?;
            let Some((start, end)) = caps.and_then(|c| c.get(1)) else {
                return Ok(Value::Str(Cow::Borrowed(b"")));
            };
            Ok(Value::Str(match s {
                Cow::Borrowed(b) => Cow::Borrowed(&b[start..end]),
                Cow::Owned(mut v) => {
                    v.truncate(end);
                    v.drain(..start);
                    Cow::Owned(v)
                }
            }))
        } else {
            let len = match re.match_at(&s, 0).map_err(matcher_error)? {
                Some(end) if self.utf8 => mb::offset_to_chars(&s, end),
                Some(end) => end,
                None => 0,
            };
            Ok(Value::Int(usize_num(len)))
        }
    }

    /// `s` の中で `accept` のいずれかの文字が最初に現れる位置 (1 から数えた文字の位置。
    /// 無ければ 0。GNU の `mbs_logical_cspn`)。
    fn logical_cspn(&self, s: &[u8], accept: &[u8]) -> usize {
        if accept.is_empty() {
            return 0;
        }
        if !self.utf8 {
            return s
                .iter()
                .position(|b| accept.contains(b))
                .map_or(0, |i| i + 1);
        }
        // 1 バイトの文字はバイトで、複数バイトの文字はバイト列で比べる (不正なバイトも
        // 1 バイトの文字として比べる。GNU の mbschr と mb_equal)
        let accept_chars: Vec<&[u8]> = mb::chars(accept).collect();
        mb::chars(s)
            .position(|c| accept_chars.contains(&c))
            .map_or(0, |i| i + 1)
    }

    /// 文字の位置 `pos` (1 から) から `len` 文字の部分文字列 (GNU の `mbs_logical_substr`)。
    fn logical_substr(&self, s: Cow<'a, [u8]>, pos: usize, len: usize) -> Cow<'a, [u8]> {
        let llen = if self.utf8 { mb::count(&s) } else { s.len() };
        if llen < pos || pos == 0 || len == 0 || len == usize::MAX {
            return Cow::Borrowed(b"");
        }
        let vlen = len.min(llen - pos + 1);
        let (start, end) = if self.utf8 && !s.is_ascii() {
            let mut start = 0;
            let mut end = 0;
            for (i, c) in mb::chars(&s).enumerate() {
                if i + 1 == pos {
                    start = end;
                }
                end += c.len();
                if i + 1 == pos + vlen - 1 {
                    break;
                }
            }
            (start, end)
        } else {
            (pos - 1, pos - 1 + vlen)
        };
        match s {
            Cow::Borrowed(b) => Cow::Borrowed(&b[start..end]),
            Cow::Owned(v) => Cow::Owned(v[start..end].to_vec()),
        }
    }
}

/// 式が不正なエラー。
#[cold]
#[inline(never)]
fn invalid(msg: &str) -> Error {
    Error::Invalid(msg.to_owned())
}

/// 算術演算 `l op r` (`op` は `+ - * / %`)。どちらかが整数でなければ `non-integer argument`。
///
/// 再帰する評価の関数のスタックのフレームを小さくするため、別の関数にしてインライン展開しない
/// (以下の `compare` 等も同じ)。
#[inline(never)]
fn arith<'a>(op: u8, l: &Value<'_>, r: &Value<'_>) -> Result<Value<'a>> {
    let (Some(a), Some(b)) = (l.to_num(), r.to_num()) else {
        return Err(invalid("non-integer argument"));
    };
    if matches!(op, b'/' | b'%') && b.is_zero() {
        return Err(invalid("division by zero"));
    }
    Ok(Value::Int(match op {
        b'+' => a.add(&b),
        b'-' => a.sub(&b),
        b'*' => a.mul(&b),
        b'/' => a.div_rem(&b).0,
        _ => a.div_rem(&b).1,
    }))
}

/// 比較。両方が整数の形なら数として、それ以外はバイト列として比べる (GNU は strcoll)。
#[inline(never)]
fn compare(l: Value<'_>, r: Value<'_>) -> Ordering {
    let a = l.into_bytes();
    let b = r.into_bytes();
    if looks_like_integer(&a) && looks_like_integer(&b) {
        strintcmp(&a, &b)
    } else {
        a.cmp(&b)
    }
}

/// メモリ不足の OS のエラー (`ENOMEM`、Windows では `ERROR_NOT_ENOUGH_MEMORY`)。
fn out_of_memory() -> std::io::Error {
    // ENOMEM は Linux・macOS とも 12
    #[cfg(unix)]
    const CODE: i32 = 12;
    #[cfg(not(unix))]
    const CODE: i32 = 8;
    std::io::Error::from_raw_os_error(CODE)
}

/// 整数を `usize` にする (GNU の `getsize`)。負なら `usize::MAX`、大きすぎれば `usize::MAX - 1`。
fn getsize(n: &Num) -> usize {
    if n.is_negative() {
        return usize::MAX;
    }
    match n.to_u64().and_then(|v| usize::try_from(v).ok()) {
        Some(v) if v < usize::MAX => v,
        _ => usize::MAX - 1,
    }
}

fn usize_num(v: usize) -> Num {
    // usize は 64 ビット以下で、文字数は i64 に収まる
    Num::Small(i64::try_from(v).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval_strs(args: &[&str]) -> std::result::Result<(String, bool), Error> {
        let args: Vec<Cow<'_, [u8]>> = args.iter().map(|a| Cow::Borrowed(a.as_bytes())).collect();
        match evaluate(&args, true)? {
            Outcome::Value(v) => {
                let mut out = Vec::new();
                v.push_to(&mut out);
                Ok((String::from_utf8(out).unwrap(), v.is_null()))
            }
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn values() {
        for (args, want, null) in [
            (&["1", "+", "2", "*", "3"][..], "7", false),
            (&["(", "1", "+", "2", ")", "*", "3"], "9", false),
            (&["a", "&", "b"], "a", false),
            (&["", "|", "0"], "0", true),
            (&["0", "|", "b"], "b", false),
            (&["-00"], "-00", true),
            (&["-"], "-", false),
            (&["10", "<", "9"], "0", true),
            (&["a", "<", "b"], "1", false),
            (&["-0", "=", "0"], "1", false),
            (&["abc", ":", "a\\(.\\)"], "b", false),
            (&["héllo", ":", ".*"], "5", false),
            (&["length", "héllo"], "5", false),
            (&["substr", "héllo", "2", "3"], "éll", false),
            (&["index", "héllo", "lé"], "2", false),
            (&["0", "&", "1", "/", "0"], "0", true),
            (&["1", "|", "a", ":", "\\("], "1", false),
            (&["+", "match"], "match", false),
            (&["--", "--"], "--", false),
        ] {
            assert_eq!(eval_strs(args), Ok((want.to_owned(), null)), "{args:?}");
        }
    }

    #[test]
    fn errors() {
        let inv = |s: &str| Err(Error::Invalid(s.to_owned()));
        assert_eq!(eval_strs(&["1", "/", "0"]), inv("division by zero"));
        assert_eq!(eval_strs(&["a", "+", "1"]), inv("non-integer argument"));
        assert_eq!(
            eval_strs(&["1", "2"]),
            inv("syntax error: unexpected argument ‘2’")
        );
        assert_eq!(
            eval_strs(&["length"]),
            inv("syntax error: missing argument after ‘length’")
        );
        assert_eq!(eval_strs(&["--"]), Err(Error::MissingOperand));
        assert_eq!(eval_strs(&["a", ":", "\\("]), inv("Unmatched ( or \\("));
    }

    #[test]
    fn long_options() {
        let outcome = |a: &str| {
            let args = [Cow::Borrowed(a.as_bytes())];
            matches!(evaluate(&args, false), Ok(Outcome::Help | Outcome::Version))
        };
        assert!(outcome("--help"));
        assert!(outcome("--he"));
        assert!(outcome("--v"));
        assert!(!outcome("--help=x"));
        assert!(!outcome("--"));
        assert!(!outcome("-h"));
    }
}
