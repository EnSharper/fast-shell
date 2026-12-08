//! `test` / `[`: 条件式を評価し、結果を終了コードで返す (GNU coreutils 互換)。
//!
//! 2 つの実行ファイル (`test` と `[`) の本体。式の解析は GNU 9.4 の `src/test.c` を
//! そのまま移植している (POSIX の引数の個数による規則、`!`・`-a`・`-o`・括弧の優先順位、
//! `-l STRING`、エラーメッセージ)。ファイルの検査は [`files`] にある。

mod files;

use std::borrow::Cow;
use std::cmp::Ordering;
use std::ffi::{OsStr, OsString};

use fsh_common::quote::locale_quote_bytes;
use fsh_common::{io_error_message, is_broken_pipe, osstr};

/// 式が真のときの終了コード。
const TEST_TRUE: i32 = 0;
/// 式が偽のときの終了コード。
const TEST_FALSE: i32 = 1;
/// 構文エラー・書き込みエラーのときの終了コード (GNU の `TEST_FAILURE`)。
const TEST_FAILURE: i32 = 2;

/// どちらの実行ファイルとして動くか (GNU の `LBRACKET`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// `test EXPRESSION`。`--help`・`--version` も文字列として扱う。
    Test,
    /// `[ EXPRESSION ]`。最後の引数が `]` でなければエラー。
    Bracket,
}

impl Mode {
    /// エラーメッセージ・`--version` に使うプログラム名。
    fn prog(self) -> &'static str {
        match self {
            Mode::Test => "test",
            Mode::Bracket => "[",
        }
    }
}

const HELP: &str = "\
Usage: test EXPRESSION
  or:  test
  or:  [ EXPRESSION ]
  or:  [ ]
  or:  [ OPTION
Exit with the status determined by EXPRESSION.

      --help        display this help and exit
      --version     output version information and exit

An omitted EXPRESSION defaults to false.  Otherwise,
EXPRESSION is true or false and sets exit status.  It is one of:

  ( EXPRESSION )               EXPRESSION is true
  ! EXPRESSION                 EXPRESSION is false
  EXPRESSION1 -a EXPRESSION2   both EXPRESSION1 and EXPRESSION2 are true
  EXPRESSION1 -o EXPRESSION2   either EXPRESSION1 or EXPRESSION2 is true

  -n STRING            the length of STRING is nonzero
  STRING               equivalent to -n STRING
  -z STRING            the length of STRING is zero
  STRING1 = STRING2    the strings are equal
  STRING1 != STRING2   the strings are not equal

  INTEGER1 -eq INTEGER2   INTEGER1 is equal to INTEGER2
  INTEGER1 -ge INTEGER2   INTEGER1 is greater than or equal to INTEGER2
  INTEGER1 -gt INTEGER2   INTEGER1 is greater than INTEGER2
  INTEGER1 -le INTEGER2   INTEGER1 is less than or equal to INTEGER2
  INTEGER1 -lt INTEGER2   INTEGER1 is less than INTEGER2
  INTEGER1 -ne INTEGER2   INTEGER1 is not equal to INTEGER2

  FILE1 -ef FILE2   FILE1 and FILE2 have the same device and inode numbers
  FILE1 -nt FILE2   FILE1 is newer (modification date) than FILE2
  FILE1 -ot FILE2   FILE1 is older than FILE2

  -b FILE     FILE exists and is block special
  -c FILE     FILE exists and is character special
  -d FILE     FILE exists and is a directory
  -e FILE     FILE exists
  -f FILE     FILE exists and is a regular file
  -g FILE     FILE exists and is set-group-ID
  -G FILE     FILE exists and is owned by the effective group ID
  -h FILE     FILE exists and is a symbolic link (same as -L)
  -k FILE     FILE exists and has its sticky bit set
  -L FILE     FILE exists and is a symbolic link (same as -h)
  -N FILE     FILE exists and has been modified since it was last read
  -O FILE     FILE exists and is owned by the effective user ID
  -p FILE     FILE exists and is a named pipe
  -r FILE     FILE exists and the user has read access
  -s FILE     FILE exists and has a size greater than zero
  -S FILE     FILE exists and is a socket
  -t FD       file descriptor FD is opened on a terminal
  -u FILE     FILE exists and its set-user-ID bit is set
  -w FILE     FILE exists and the user has write access
  -x FILE     FILE exists and the user has execute (or search) access

Except for -h and -L, all FILE-related tests dereference symbolic links.
Beware that parentheses need to be escaped (e.g., by backslashes) for shells.
INTEGER may also be -l STRING, which evaluates to the length of STRING.

NOTE: Binary -a and -o are inherently ambiguous.  Use 'test EXPR1 && test
EXPR2' or 'test EXPR1 || test EXPR2' instead.

NOTE: [ honors the --help and --version options, but test does not.
test treats each of those as it treats any other nonempty STRING.

NOTE: your shell may have its own version of test and/or [, which usually supersedes
the version described here.  Please refer to your shell's documentation
for details about the options it supports.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// コマンド本体。プロセスの引数を評価して終了コードを返す。
pub fn run(mode: Mode) -> i32 {
    // GNU の initialize_exit_failure: 標準エラーへの書き込みに失敗したときの終了コード
    fsh_common::closeout::set_exit_failure(TEST_FAILURE);
    let argv: Vec<OsString> = std::env::args_os().collect();
    let utf8 = fsh_common::locale::ctype_is_utf8();
    match evaluate(mode, &argv, utf8) {
        Ok(Outcome::Value(true)) => TEST_TRUE,
        Ok(Outcome::Value(false)) => TEST_FALSE,
        Ok(Outcome::Help) => write_info(mode, HELP.as_bytes()),
        Ok(Outcome::Version) => write_info(
            mode,
            format!(
                "{} (fast-shell) {}\n",
                mode.prog(),
                env!("CARGO_PKG_VERSION")
            )
            .as_bytes(),
        ),
        Err(SyntaxError(msg)) => {
            fsh_common::report_error_bytes(mode.prog(), msg.as_bytes());
            TEST_FAILURE
        }
    }
}

/// `--help`・`--version` の出力を書く。
fn write_info(mode: Mode, text: &[u8]) -> i32 {
    // 書くときだけ設定する (式を評価する通常の場合にシステムコールを増やさない)
    fsh_common::signal::ignore_sigpipe();
    match fsh_common::write_stdout(text) {
        Ok(()) => TEST_TRUE,
        // 読み手が先に終了した場合は静かに終了する (SIGPIPE が無視されている場合だけ起きる)
        Err(e) if is_broken_pipe(&e) => TEST_TRUE,
        // GNU は initialize_exit_failure (TEST_FAILURE) により close_stdout の失敗も 2 で終了する
        Err(e) => {
            fsh_common::report_error(
                mode.prog(),
                format!("write error: {}", io_error_message(&e)),
            );
            TEST_FAILURE
        }
    }
}

/// 評価の結果。
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Value(bool),
    Help,
    Version,
}

/// 構文エラー (GNU の `test_syntax_error`)。メッセージはプログラム名を含まない。
#[derive(Debug, PartialEq, Eq)]
struct SyntaxError(String);

type Result<T> = std::result::Result<T, SyntaxError>;

/// プログラム名を含む引数 `argv` (GNU の `margv`) を評価する。
fn evaluate(mode: Mode, argv: &[OsString], utf8: bool) -> Result<Outcome> {
    let bytes: Vec<Cow<'_, [u8]>> = argv.iter().map(|a| osstr::to_bytes(a)).collect();
    let mut argc = argv.len();
    if mode == Mode::Bracket {
        // `[` の形のときだけ、引数が 1 つなら --help・--version を解釈する (省略形は受け付けない)
        if argc == 2 {
            match &*bytes[1] {
                b"--help" => return Ok(Outcome::Help),
                b"--version" => return Ok(Outcome::Version),
                _ => {}
            }
        }
        if argc < 2 || &*bytes[argc - 1] != b"]" {
            return Err(SyntaxError(format!(
                "missing {}",
                locale_quote_bytes(b"]", utf8)
            )));
        }
        argc -= 1;
    }

    let mut parser = Parser {
        argv,
        bytes: &bytes,
        argc,
        rbracket: mode == Mode::Bracket,
        pos: 1,
        utf8,
    };
    if parser.pos >= argc {
        return Ok(Outcome::Value(false));
    }
    let value = parser.posixtest(argc - 1)?;
    if parser.pos != argc {
        return Err(parser.error(format_args!(
            "extra argument {}",
            parser.quote(parser.arg(parser.pos))
        )));
    }
    Ok(Outcome::Value(value))
}

/// GNU の test.c の再帰下降の解析器。添字は GNU と同じく `argv[0]` (プログラム名) を含めて数える。
struct Parser<'a> {
    /// 引数 (ファイルの検査に渡す)。
    argv: &'a [OsString],
    /// 引数のバイト列 (文字列の比較に使う)。
    bytes: &'a [Cow<'a, [u8]>],
    /// 式の終わり (`[` では最後の `]` を除いた数)。
    argc: usize,
    /// `argv[argc]` が `]` か (`[` の形)。`test` では `argv[argc]` は無い (NULL)。
    rbracket: bool,
    /// 次に読む引数の位置。
    pos: usize,
    /// 引用符を UTF-8 の ‘…’ にするか。
    utf8: bool,
}

impl<'a> Parser<'a> {
    fn arg(&self, i: usize) -> &'a [u8] {
        &self.bytes[i]
    }

    fn os(&self, i: usize) -> &'a OsStr {
        &self.argv[i]
    }

    /// GNU の `argv[i]` (`i == argc` では `[` の `]`、`test` では NULL)。
    fn argv_at(&self, i: usize) -> Option<&'a [u8]> {
        if i < self.argc {
            Some(self.arg(i))
        } else if i == self.argc && self.rbracket {
            Some(b"]")
        } else {
            None
        }
    }

    fn quote(&self, s: &[u8]) -> String {
        locale_quote_bytes(s, self.utf8)
    }

    fn error(&self, msg: std::fmt::Arguments<'_>) -> SyntaxError {
        SyntaxError(msg.to_string())
    }

    /// 引数の終わりを越えたときのエラー (GNU の `beyond`)。
    fn beyond(&self) -> SyntaxError {
        self.error(format_args!(
            "missing argument after {}",
            self.quote(self.arg(self.argc - 1))
        ))
    }

    /// 次の引数に進む。`check` が真なら引数の終わりを越えたときにエラーにする。
    fn advance(&mut self, check: bool) -> Result<()> {
        self.pos += 1;
        if check && self.pos >= self.argc {
            return Err(self.beyond());
        }
        Ok(())
    }

    /// 単項演算子とその被演算子を読み飛ばす。被演算子は `pos - 1` にある。
    fn unary_advance(&mut self) -> Result<()> {
        self.advance(true)?;
        self.pos += 1;
        Ok(())
    }

    /// 整数の比較の被演算子 (GNU の `find_int`)。前後の空白と `+` を除いた部分を返す。
    fn find_int(&self, s: &'a [u8]) -> Result<&'a [u8]> {
        find_int(s).ok_or_else(|| self.error(format_args!("invalid integer {}", self.quote(s))))
    }

    /// term ::= `!`* (`(` expr `)` | 二項演算 | 単項演算 | 文字列)
    fn term(&mut self) -> Result<bool> {
        let mut negated = false;
        while self.pos < self.argc && self.arg(self.pos) == b"!" {
            self.advance(true)?;
            negated = !negated;
        }
        if self.pos >= self.argc {
            return Err(self.beyond());
        }

        let a = self.arg(self.pos);
        let value = if a == b"(" {
            self.advance(true)?;
            // 対応する `)` までの引数の数 (4 を超えたら残りすべて)
            let mut nargs = 1;
            while self.pos + nargs < self.argc && self.arg(self.pos + nargs) != b")" {
                if nargs == 4 {
                    nargs = self.argc - self.pos;
                    break;
                }
                nargs += 1;
            }
            let value = self.posixtest(nargs)?;
            match self.argv_at(self.pos) {
                None => {
                    return Err(self.error(format_args!("{} expected", self.quote(b")"))));
                }
                Some(found) if found != b")" => {
                    return Err(self.error(format_args!(
                        "{} expected, found {}",
                        self.quote(b")"),
                        self.quote(found)
                    )));
                }
                Some(_) => {}
            }
            self.advance(false)?;
            value
        } else if self.argc - self.pos >= 4 && a == b"-l" && binop(self.arg(self.pos + 2)) {
            self.binary_operator(true)?
        } else if self.argc - self.pos >= 3 && binop(self.arg(self.pos + 1)) {
            self.binary_operator(false)?
        } else if is_unary_form(a) {
            self.unary_operator()?
        } else {
            self.advance(false)?;
            !a.is_empty()
        };
        Ok(negated ^ value)
    }

    /// 二項演算子 (`argv[pos + 1]`) を評価する。`l_is_l` なら左辺は `-l STRING`。
    fn binary_operator(&mut self, l_is_l: bool) -> Result<bool> {
        if l_is_l {
            self.advance(false)?;
        }
        let op = self.pos + 1;
        // 右辺が `-l STRING` か
        let r_is_l = if op + 2 < self.argc && self.arg(op + 1) == b"-l" {
            self.advance(false)?;
            true
        } else {
            false
        };
        let opb = self.arg(op);

        if opb.first() == Some(&b'-') {
            if let [_, kind @ (b'l' | b'g' | b'e' | b'n'), suffix] = *opb {
                if matches!(
                    (kind, suffix),
                    (b'l' | b'g', b'e' | b't') | (b'e', b'q') | (b'n', b'e')
                ) {
                    let left = self.int_operand(op - 1, l_is_l)?;
                    let right = self.int_operand(op + 1 + usize::from(r_is_l), r_is_l)?;
                    let cmp = strintcmp(&left, &right);
                    self.pos += 3;
                    let or_equal = suffix == b'e';
                    return Ok(match kind {
                        b'l' => cmp.is_lt() || (or_equal && cmp.is_eq()),
                        b'g' => cmp.is_gt() || (or_equal && cmp.is_eq()),
                        // -eq は等しいとき、-ne は等しくないとき真 (GNU と同じく 3 文字目が `e` かで分ける)
                        _ => cmp.is_ne() == or_equal,
                    });
                }
            }
            let (left, right) = (self.os(op - 1), self.os(op + 1));
            match opb {
                b"-nt" | b"-ot" => {
                    self.pos += 3;
                    if l_is_l || r_is_l {
                        return Err(self.error(format_args!(
                            "{} does not accept -l",
                            String::from_utf8_lossy(opb)
                        )));
                    }
                    let lt = files::mtime(left);
                    let rt = files::mtime(right);
                    return Ok(if opb == b"-nt" {
                        // 右辺が無ければ、左辺があれば真
                        match (lt, rt) {
                            (Some(l), Some(r)) => l > r,
                            (Some(_), None) => true,
                            (None, _) => false,
                        }
                    } else {
                        match (lt, rt) {
                            (Some(l), Some(r)) => l < r,
                            (None, Some(_)) => true,
                            (_, None) => false,
                        }
                    });
                }
                b"-ef" => {
                    self.pos += 3;
                    if l_is_l || r_is_l {
                        return Err(self.error(format_args!("-ef does not accept -l")));
                    }
                    return Ok(files::same_file(left, right));
                }
                _ => {}
            }
            return Err(self.error(format_args!("{}: unknown binary operator", self.quote(opb))));
        }

        // `=`・`==`・`!=`。GNU と同じく `argv[pos]` と `argv[pos + 2]` を比べる
        // (`-l` を読み飛ばした分 `pos` がずれていてもそのまま比べる)
        let equal = self.arg(self.pos) == self.arg(self.pos + 2);
        self.pos += 3;
        match opb {
            b"=" | b"==" => Ok(equal),
            b"!=" => Ok(!equal),
            _ => unreachable!("binop で確認済みの演算子"),
        }
    }

    /// 整数の比較の被演算子 `argv[i]` (`is_l` なら `-l` に続く文字列の長さ)。
    fn int_operand(&self, i: usize, is_l: bool) -> Result<Cow<'a, [u8]>> {
        if is_l {
            Ok(Cow::Owned(self.arg(i).len().to_string().into_bytes()))
        } else {
            self.find_int(self.arg(i)).map(Cow::Borrowed)
        }
    }

    /// 単項演算子 (`-X` の形の `argv[pos]`) を評価する。
    fn unary_operator(&mut self) -> Result<bool> {
        let a = self.arg(self.pos);
        let test = match a[1] {
            b'e' => files::Test::Exists,
            b'r' => files::Test::Readable,
            b'w' => files::Test::Writable,
            b'x' => files::Test::Executable,
            b'N' => files::Test::ModifiedSinceRead,
            b'O' => files::Test::OwnedByEuid,
            b'G' => files::Test::OwnedByEgid,
            b'f' => files::Test::Regular,
            b'd' => files::Test::Directory,
            b's' => files::Test::NonEmpty,
            b'S' => files::Test::Socket,
            b'c' => files::Test::CharDevice,
            b'b' => files::Test::BlockDevice,
            b'p' => files::Test::Fifo,
            b'L' | b'h' => files::Test::Symlink,
            b'u' => files::Test::SetUid,
            b'g' => files::Test::SetGid,
            b'k' => files::Test::Sticky,
            b't' => {
                self.unary_advance()?;
                let arg = self.find_int(self.arg(self.pos - 1))?;
                return Ok(fd_from_int(arg).is_some_and(files::isatty));
            }
            b'n' => {
                self.unary_advance()?;
                return Ok(!self.arg(self.pos - 1).is_empty());
            }
            b'z' => {
                self.unary_advance()?;
                return Ok(self.arg(self.pos - 1).is_empty());
            }
            _ => {
                return Err(self.error(format_args!("{}: unary operator expected", self.quote(a))));
            }
        };
        self.unary_advance()?;
        Ok(files::check(test, self.os(self.pos - 1)))
    }

    /// and ::= term (`-a` and)*。GNU と同じく短絡評価しない (後の項のエラーも報告する)。
    fn and(&mut self) -> Result<bool> {
        let mut value = true;
        loop {
            value &= self.term()?;
            if !(self.pos < self.argc && self.arg(self.pos) == b"-a") {
                return Ok(value);
            }
            self.advance(false)?;
        }
    }

    /// or ::= and (`-o` or)*
    fn or(&mut self) -> Result<bool> {
        let mut value = false;
        loop {
            value |= self.and()?;
            if !(self.pos < self.argc && self.arg(self.pos) == b"-o") {
                return Ok(value);
            }
            self.advance(false)?;
        }
    }

    fn expr(&mut self) -> Result<bool> {
        if self.pos >= self.argc {
            return Err(self.beyond());
        }
        self.or()
    }

    fn one_argument(&mut self) -> bool {
        let value = !self.arg(self.pos).is_empty();
        self.pos += 1;
        value
    }

    fn two_arguments(&mut self) -> Result<bool> {
        let a = self.arg(self.pos);
        if a == b"!" {
            self.advance(false)?;
            Ok(!self.one_argument())
        } else if is_unary_form(a) {
            self.unary_operator()
        } else {
            Err(self.beyond())
        }
    }

    fn three_arguments(&mut self) -> Result<bool> {
        if binop(self.arg(self.pos + 1)) {
            self.binary_operator(false)
        } else if self.arg(self.pos) == b"!" {
            self.advance(true)?;
            Ok(!self.two_arguments()?)
        } else if self.arg(self.pos) == b"(" && self.arg(self.pos + 2) == b")" {
            self.advance(false)?;
            let value = self.one_argument();
            self.advance(false)?;
            Ok(value)
        } else if matches!(self.arg(self.pos + 1), b"-a" | b"-o") {
            self.expr()
        } else {
            Err(self.error(format_args!(
                "{}: binary operator expected",
                self.quote(self.arg(self.pos + 1))
            )))
        }
    }

    /// 引数の個数による POSIX の規則 (GNU の `posixtest`)。
    fn posixtest(&mut self, nargs: usize) -> Result<bool> {
        match nargs {
            1 => Ok(self.one_argument()),
            2 => self.two_arguments(),
            3 => self.three_arguments(),
            4 if self.arg(self.pos) == b"!" => {
                self.advance(true)?;
                Ok(!self.three_arguments()?)
            }
            4 if self.arg(self.pos) == b"(" && self.arg(self.pos + 3) == b")" => {
                self.advance(false)?;
                let value = self.two_arguments()?;
                self.advance(false)?;
                Ok(value)
            }
            _ => self.expr(),
        }
    }
}

/// `-X` の形 (2 文字で `-` で始まる) か。単項演算子の候補。
fn is_unary_form(a: &[u8]) -> bool {
    a.len() == 2 && a[0] == b'-'
}

/// 二項演算子か (GNU の `binop`)。
fn binop(s: &[u8]) -> bool {
    matches!(
        s,
        b"=" | b"!="
            | b"=="
            | b"-nt"
            | b"-ot"
            | b"-ef"
            | b"-eq"
            | b"-ne"
            | b"-lt"
            | b"-le"
            | b"-gt"
            | b"-ge"
    )
}

/// 空白 (`isblank`: 空白とタブ)。
fn is_blank(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

/// GNU の `find_int`。`[空白]* [+|-]? 数字+ [空白]*` なら、先頭の空白と `+` を除いた
/// 部分 (`-` は含む) を返す。それ以外は `None`。
fn find_int(s: &[u8]) -> Option<&[u8]> {
    let mut p = s.iter().take_while(|&&c| is_blank(c)).count();
    let start = if s.get(p) == Some(&b'+') {
        p += 1;
        p
    } else {
        let start = p;
        if s.get(p) == Some(&b'-') {
            p += 1;
        }
        start
    };
    let digits = s[p..].iter().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    p += digits;
    if s[p..].iter().all(|&c| is_blank(c)) {
        Some(&s[start..])
    } else {
        None
    }
}

/// [`find_int`] が返した整数の文字列を比べる (gnulib の `strintcmp`)。任意の桁数を扱える。
fn strintcmp(a: &[u8], b: &[u8]) -> Ordering {
    let (a_neg, a_digits) = split_int(a);
    let (b_neg, b_digits) = split_int(b);
    // 0 は符号を無視する (`-0` と `0` は等しい)
    let a_neg = a_neg && !a_digits.is_empty();
    let b_neg = b_neg && !b_digits.is_empty();
    let magnitude = a_digits
        .len()
        .cmp(&b_digits.len())
        .then_with(|| a_digits.cmp(b_digits));
    match (a_neg, b_neg) {
        (false, false) => magnitude,
        (true, true) => magnitude.reverse(),
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
    }
}

/// 整数の文字列を符号と、先頭の 0 を除いた数字の列に分ける (末尾の空白は含めない)。
fn split_int(s: &[u8]) -> (bool, &[u8]) {
    let (neg, rest) = match s {
        [b'-', rest @ ..] => (true, rest),
        _ => (false, s),
    };
    let len = rest.iter().take_while(|c| c.is_ascii_digit()).count();
    let digits = &rest[..len];
    let zeros = digits.iter().take_while(|&&c| c == b'0').count();
    (neg, &digits[zeros..])
}

/// `-t` の被演算子を fd にする。GNU は `strtol` で読み、範囲外 (`ERANGE`) や
/// 負の値、`INT_MAX` を超える値は偽にする。
fn fd_from_int(s: &[u8]) -> Option<i32> {
    let (neg, digits) = split_int(s);
    if neg && !digits.is_empty() {
        return None;
    }
    if digits.len() > 10 {
        return None;
    }
    std::str::from_utf8(digits).ok().and_then(|d| {
        if d.is_empty() {
            Some(0)
        } else {
            d.parse().ok()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(mode: Mode, args: &[&str]) -> Result<Outcome> {
        let mut argv = vec![OsString::from(mode.prog())];
        argv.extend(args.iter().map(OsString::from));
        evaluate(mode, &argv, false)
    }

    fn t(args: &[&str]) -> Result<Outcome> {
        eval(Mode::Test, args)
    }

    fn err(msg: &str) -> Result<Outcome> {
        Err(SyntaxError(msg.to_owned()))
    }

    const T: Result<Outcome> = Ok(Outcome::Value(true));
    const F: Result<Outcome> = Ok(Outcome::Value(false));

    #[test]
    fn strings() {
        assert_eq!(t(&[]), F);
        assert_eq!(t(&[""]), F);
        assert_eq!(t(&["x"]), T);
        assert_eq!(t(&["--help"]), T);
        assert_eq!(t(&["-n", ""]), F);
        assert_eq!(t(&["-z", ""]), T);
        assert_eq!(t(&["a", "=", "a"]), T);
        assert_eq!(t(&["a", "==", "b"]), F);
        assert_eq!(t(&["a", "!=", "b"]), T);
        assert_eq!(t(&["!", "a"]), F);
        assert_eq!(t(&["!", "!", "a"]), T);
        assert_eq!(t(&["(", "a", ")"]), T);
        assert_eq!(t(&["(", "", ")"]), F);
        assert_eq!(t(&["-a"]), T);
        assert_eq!(t(&["!", "-a", "x"]), err("'-a': unary operator expected"));
        assert_eq!(t(&["!", "x", "y"]), err("missing argument after 'y'"));
    }

    #[test]
    fn integers() {
        assert_eq!(t(&["1", "-eq", "01"]), T);
        assert_eq!(t(&["-0", "-eq", "+0"]), T);
        assert_eq!(t(&[" 5 ", "-gt", "\t-7"]), T);
        assert_eq!(t(&["-5", "-lt", "-7"]), F);
        assert_eq!(
            t(&[
                "123456789012345678901234567890",
                "-gt",
                "123456789012345678901234567889"
            ]),
            T
        );
        assert_eq!(t(&["-l", "abc", "-eq", "3"]), T);
        assert_eq!(t(&["3", "-le", "-l", "abc"]), T);
        assert_eq!(t(&["1", "-eq", "a"]), err("invalid integer 'a'"));
        assert_eq!(t(&["1", "-eq", "1x"]), err("invalid integer '1x'"));
        assert_eq!(t(&["+", "-eq", "1"]), err("invalid integer '+'"));
        assert_eq!(t(&["-l", "a", "-nt", "b"]), err("-nt does not accept -l"));
    }

    #[test]
    fn find_int_and_compare() {
        assert_eq!(find_int(b"  +12 "), Some(&b"12 "[..]));
        assert_eq!(find_int(b"-3"), Some(&b"-3"[..]));
        assert_eq!(find_int(b"+-3"), None);
        assert_eq!(find_int(b""), None);
        assert_eq!(strintcmp(b"-10", b"-9"), Ordering::Less);
        assert_eq!(strintcmp(b"-00", b"0"), Ordering::Equal);
        assert_eq!(strintcmp(b"100", b"99 "), Ordering::Greater);
        assert_eq!(fd_from_int(b"-0"), Some(0));
        assert_eq!(fd_from_int(b"2147483647"), Some(i32::MAX));
        assert_eq!(fd_from_int(b"2147483648"), None);
        assert_eq!(fd_from_int(b"-1"), None);
    }

    #[test]
    fn syntax_errors() {
        assert_eq!(t(&["a", "b"]), err("missing argument after 'b'"));
        assert_eq!(t(&["-q", "x"]), err("'-q': unary operator expected"));
        assert_eq!(t(&["a", "b", "c"]), err("'b': binary operator expected"));
        assert_eq!(t(&["a", "=", "b", "c"]), err("extra argument 'c'"));
        assert_eq!(t(&["(", "a", "b"]), err("'a': binary operator expected"));
        assert_eq!(t(&["(", "a", "-a", "b"]), err("')' expected"));
        assert_eq!(t(&["-e"]), T);
    }

    #[test]
    fn bracket() {
        let b = |args: &[&str]| eval(Mode::Bracket, args);
        assert_eq!(b(&[]), err("missing ']'"));
        assert_eq!(b(&["]"]), F);
        assert_eq!(b(&["x", "]"]), T);
        assert_eq!(b(&["--help"]), Ok(Outcome::Help));
        assert_eq!(b(&["--version"]), Ok(Outcome::Version));
        assert_eq!(b(&["--help", "]"]), T);
        assert_eq!(b(&["--hel"]), err("missing ']'"));
        assert_eq!(
            b(&["(", "a", "-a", "b", "]"]),
            err("')' expected, found ']'")
        );
    }
}
