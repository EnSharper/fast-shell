//! `factor`: 整数を素因数分解する (GNU coreutils 互換)。
//!
//! 起動時間を短くするため、Rust の標準の起動処理 (`lang_start`) を省いて `#![no_main]` で
//! C の `main` を直接定義する (`true` と同じ。理由は true の README を参照)。

#![cfg_attr(not(test), no_main)]

// `#![no_main]` のとき std が引数を受け取れるのは、glibc の Linux (`.init_array`) と
// Apple (`_NSGetArgv`) と Windows (`GetCommandLineW`) だけ。それ以外の Unix (musl の Linux 等) では
// `args_os()` が黙って空になるため、ビルドを止める
#[cfg(all(
    unix,
    not(target_vendor = "apple"),
    not(all(target_os = "linux", target_env = "gnu"))
))]
compile_error!("#![no_main] で引数を受け取れるのは glibc の Linux・Apple・Windows だけ");

mod args;
mod big;
mod fmt;
mod num128;
mod num64;
mod primes;
mod sieve;

use std::fs::File;
use std::io::{self, IsTerminal, Write};

use args::{Command, Config};
use fsh_common::quote::locale_quote_bytes;
use fsh_common::safeio::safe_read;
use fsh_common::OutFile;
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};

const PROG: &str = "factor";

const HELP: &str = "\
Usage: factor [OPTION] [NUMBER]...
Print the prime factors of each specified integer NUMBER.  If none
are specified on the command line, read them from standard input.

  -h, --exponents   print repeated factors in form p^e unless e is 1
      --help        display this help and exit
      --version     output version information and exit

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// GNU の出力用の行バッファ (`lbuf`) が書き出す単位。
const FACTOR_PIPE_BUF: usize = 512;

/// 標準入力のトークンの区切り (GNU の `DELIM`)。
const fn is_delim(b: u8) -> bool {
    matches!(b, b'\n' | b'\t' | b' ')
}

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    fsh_common::closeout::close_stdout_at_exit(PROG);
    // 標準の起動処理が行っていた SIGPIPE の無視を自分で行う (読み手が終了したら EPIPE で静かに終了する)
    fsh_common::signal::ignore_sigpipe();
    start()
}

/// コマンドの入口。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn start() -> i32 {
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let cmd = match args::parse(std::env::args_os().skip(1), posixly_correct) {
        Ok(cmd) => cmd,
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    let text = match cmd {
        Command::Help => HELP.to_owned(),
        Command::Version => fsh_common::version_text(PROG),
        Command::Run(config) => return run(&config),
    };
    if fsh_common::write_info(PROG, text.as_bytes()) {
        0
    } else {
        1
    }
}

fn run(config: &Config) -> i32 {
    let file = match fsh_common::stdout_file() {
        Ok(file) => file,
        Err(e) => {
            fsh_common::report_write_error(PROG, &e);
            return 1;
        }
    };
    let stdin = fsh_common::stdin_file();
    // GNU は標準入力か標準出力が端末なら 1 行ごとに書き出す
    let line_buffered = file.is_terminal() || stdin.as_ref().is_ok_and(|f| f.is_terminal());
    let mut f = Factorer {
        out: Output::new(file, line_buffered),
        exponents: config.exponents,
        debug: config.debug,
        utf8: locale::ctype_is_utf8(),
        factors: Vec::with_capacity(128),
        line: Vec::new(),
        prime_table: None,
        small_count: 0,
    };
    let mut ok = true;
    if config.numbers.is_empty() {
        let result = match stdin {
            Ok(stdin) => f.read_stdin(stdin),
            Err(e) => Err(e),
        };
        match result {
            Ok(r) => ok = r,
            Err(e) => {
                // GNU の error (EXIT_FAILURE, ...) と、終了時の lbuf_flush の順序
                f.out.before_error();
                fsh_common::report_error(
                    PROG,
                    format!("error reading input: {}", io_error_message(&e)),
                );
                let _ = f.out.finish();
                return 1;
            }
        }
    } else {
        for arg in &config.numbers {
            ok &= f.factor_token(&osstr::to_bytes(arg));
        }
    }
    if !f.out.finish() {
        return 1;
    }
    if ok {
        0
    } else {
        1
    }
}

/// 数の解析の結果。
enum Number<'a> {
    /// 64 ビットに収まる数。
    U64(u64),
    /// 128 ビットに収まる数 (2^64 以上)。
    U128(u128),
    /// 2^128 以上の数 (先頭の 0 を除いた 10 進の数字)。
    Big(&'a [u8]),
}

struct Factorer {
    out: Output,
    exponents: bool,
    debug: bool,
    utf8: bool,
    /// 素因数 (小さい順)。
    factors: Vec<u128>,
    /// 2^127 以上の数の行を組み立てる作業領域。
    line: Vec<u8>,
    /// 小さな数の素数表 (小さな数を多く分解してから作る)。
    prime_table: Option<sieve::PrimeTable>,
    /// 表を作る前に分解した小さな数の個数。
    small_count: u32,
}

impl Factorer {
    /// 標準入力のトークンを順に分解する。すべて正しい数なら `Ok(true)`。
    fn read_stdin(&mut self, mut file: File) -> io::Result<bool> {
        let mut ok = true;
        let mut buf = vec![0u8; fsh_common::IN_BUF_SIZE];
        // buf[..len] が読み込み済みで、そのうち buf[..start] は処理済み
        let mut len = 0;
        loop {
            let n = match safe_read(&mut file, &mut buf[len..]) {
                Ok(n) => n,
                Err(e) => {
                    // 読めた部分のトークンを処理してからエラーにする
                    for tok in buf[..len].split(|&b| is_delim(b)) {
                        if !tok.is_empty() {
                            self.factor_token(tok);
                        }
                    }
                    return Err(e);
                }
            };
            let eof = n == 0;
            len += n;
            let mut pos = 0;
            let data = &buf[..len];
            loop {
                while pos < len && is_delim(data[pos]) {
                    pos += 1;
                }
                let start = pos;
                while pos < len && !is_delim(data[pos]) {
                    pos += 1;
                }
                if pos == start {
                    break;
                }
                if pos == len && !eof {
                    // 途中で切れているかもしれないので次の読み込みに回す
                    pos = start;
                    break;
                }
                ok &= self.factor_token(&buf[start..pos]);
            }
            if eof {
                return Ok(ok);
            }
            buf.copy_within(pos..len, 0);
            len -= pos;
            if len == buf.len() {
                // 1 つのトークンがバッファより長い
                buf.resize(buf.len() * 2, 0);
            }
        }
    }

    /// 1 つの数 (コマンドラインの引数か標準入力のトークン) を分解して出力する。
    /// 正しい数でなければエラーを表示して `false` を返す。
    fn factor_token(&mut self, input: &[u8]) -> bool {
        // GNU は C の文字列として扱うので NUL より後ろは無視される
        let input = match input.iter().position(|&b| b == 0) {
            Some(i) => &input[..i],
            None => input,
        };
        let Some(digits) = number_digits(input) else {
            self.out.before_error();
            let mut msg = locale_quote_bytes(input, self.utf8).into_bytes();
            msg.extend_from_slice(b" is not a valid positive integer");
            fsh_common::report_error_bytes(PROG, &msg);
            return false;
        };
        let number = parse_number(digits);
        // GNU は 2^127 未満を 2 語の整数で、それ以上を GMP で分解し、出力の経路が異なる
        let single = match number {
            Number::U64(_) => true,
            Number::U128(v) => v >> 127 == 0,
            Number::Big(_) => false,
        };
        if self.debug {
            debug_message(if single {
                "[using single-precision arithmetic] "
            } else {
                "[using arbitrary-precision arithmetic] "
            });
        }
        self.factors.clear();
        match number {
            Number::U64(v) if v < sieve::LIMIT => match &mut self.prime_table {
                Some(t) => t.factor(v, &mut self.factors),
                None => {
                    num64::factor(v, &mut self.factors);
                    self.small_count += 1;
                    if self.small_count >= sieve::BUILD_AFTER {
                        self.prime_table = Some(sieve::PrimeTable::new());
                    }
                }
            },
            Number::U64(v) => num64::factor(v, &mut self.factors),
            Number::U128(v) => num128::factor(v, &mut self.factors),
            Number::Big(d) => {
                let factors = big::factor(big::Big::from_digits(d));
                self.line.clear();
                self.line.extend_from_slice(d);
                self.line.push(b':');
                let mut decimal = Vec::with_capacity(factors.len());
                for p in &factors {
                    let mut s = Vec::new();
                    p.push_decimal(&mut s);
                    decimal.push(s);
                }
                let mut i = 0;
                while i < decimal.len() {
                    let mut e = 1;
                    while i + e < decimal.len() && decimal[i + e] == decimal[i] {
                        e += 1;
                    }
                    let reps = if self.exponents { 1 } else { e };
                    for _ in 0..reps {
                        self.line.push(b' ');
                        self.line.extend_from_slice(&decimal[i]);
                    }
                    if self.exponents && e > 1 {
                        self.line.push(b'^');
                        fmt::push_u64(&mut self.line, e as u64);
                    }
                    i += e;
                }
                self.line.push(b'\n');
                self.out.unbuffered_line(&self.line);
                return true;
            }
        }
        let line = if single {
            &mut self.out.buf
        } else {
            self.line.clear();
            &mut self.line
        };
        line.extend_from_slice(digits);
        line.push(b':');
        write_factors(line, &self.factors, self.exponents);
        line.push(b'\n');
        if single {
            self.out.buffered_line();
        } else {
            self.out.unbuffered_line(&self.line);
        }
        true
    }
}

/// 素因数の列 (小さい順) を ` p` (`exponents` なら重複を `p^e`) の形で加える。
#[inline]
fn write_factors(line: &mut Vec<u8>, factors: &[u128], exponents: bool) {
    if !exponents {
        for &p in factors {
            fmt::push_space_u128(line, p);
        }
        return;
    }
    let mut i = 0;
    while i < factors.len() {
        let p = factors[i];
        let mut e = 1;
        while i + e < factors.len() && factors[i + e] == p {
            e += 1;
        }
        fmt::push_space_u128(line, p);
        if e > 1 {
            line.push(b'^');
            fmt::push_u64(line, e as u64);
        }
        i += e;
    }
}

/// GNU の `devmsg` (標準エラーにそのまま書く)。
fn debug_message(msg: &str) {
    fsh_common::closeout::write_stderr(msg.as_bytes());
}

/// 先頭の空白と `+` 1 つを除き、数字だけから成れば先頭の 0 を除いた数字の列を返す
/// (すべて 0 なら `"0"`)。
#[inline]
fn number_digits(input: &[u8]) -> Option<&[u8]> {
    let mut s = input;
    while let [b' ', rest @ ..] = s {
        s = rest;
    }
    if let [b'+', rest @ ..] = s {
        s = rest;
    }
    if s.is_empty() || !s.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let zeros = s.iter().take_while(|&&b| b == b'0').count();
    Some(if zeros == s.len() {
        &s[s.len() - 1..]
    } else {
        &s[zeros..]
    })
}

/// 先頭の 0 を除いた数字の列を数にする。
#[inline]
fn parse_number(digits: &[u8]) -> Number<'_> {
    if digits.len() <= 19 {
        let mut v = 0u64;
        for &d in digits {
            v = v * 10 + u64::from(d - b'0');
        }
        return Number::U64(v);
    }
    if digits.len() <= 39 {
        let mut v = 0u128;
        let mut overflow = false;
        for &d in digits {
            match v
                .checked_mul(10)
                .and_then(|v| v.checked_add(u128::from(d - b'0')))
            {
                Some(n) => v = n,
                None => {
                    overflow = true;
                    break;
                }
            }
        }
        if !overflow {
            return match u64::try_from(v) {
                Ok(v) => Number::U64(v),
                Err(_) => Number::U128(v),
            };
        }
    }
    Number::Big(digits)
}

/// 標準出力。GNU の出力の順序を再現する。
///
/// GNU は 2^127 未満の数の行を独自の行バッファ (`lbuf`) に溜め、512 バイト以上溜まったら
/// 先頭の 512 バイトに収まる行までを書き出す (端末なら 1 行ごと)。2^127 以上の数の行は
/// `stdio` で書いてすぐ `fflush` するため、`lbuf` に残っている行より先に出力される。
/// 本実装は大きなバッファ `buf` に溜め、`buf[..pend]` を GNU が書き出し済みの部分、
/// `buf[pend..]` を GNU の `lbuf` に残っている部分として扱う。
struct Output {
    file: OutFile,
    buf: Vec<u8>,
    pend: usize,
    line_buffered: bool,
    /// `buf[..pend]` に GNU の `lbuf` から書き出す部分が含まれるか。
    has_lbuf: bool,
    /// `stdio` で書く行 (2^127 以上の数の行) の書き込みに失敗したか。
    stdio_failed: bool,
}

impl Output {
    fn new(file: OutFile, line_buffered: bool) -> Self {
        Output {
            file,
            buf: Vec::with_capacity(fsh_common::OUT_BUF_SIZE + 4096),
            pend: 0,
            line_buffered,
            has_lbuf: false,
            stdio_failed: false,
        }
    }

    /// `lbuf` に相当する行 (`buf` の末尾に加えたもの) を書き終えた。
    #[inline]
    fn buffered_line(&mut self) {
        if self.line_buffered {
            self.pend = self.buf.len();
            self.has_lbuf = true;
            self.write_out();
            return;
        }
        if self.buf.len() - self.pend >= FACTOR_PIPE_BUF {
            let window = &self.buf[self.pend..self.pend + FACTOR_PIPE_BUF];
            // 行の長さは 512 バイト未満なので必ず見つかる
            if let Some(i) = window.iter().rposition(|&b| b == b'\n') {
                self.pend += i + 1;
                self.has_lbuf = true;
            }
            if self.pend >= fsh_common::OUT_BUF_SIZE {
                self.write_out();
            }
        }
    }

    /// GNU が `stdio` で書いてすぐ書き出す行。
    fn unbuffered_line(&mut self, line: &[u8]) {
        if self.line_buffered {
            self.buf.extend_from_slice(line);
            self.pend = self.buf.len();
        } else {
            self.buf.splice(self.pend..self.pend, line.iter().copied());
            self.pend += line.len();
        }
        if self.line_buffered || self.pend >= fsh_common::OUT_BUF_SIZE {
            self.write_out();
        }
    }

    /// GNU が書き出し済みの部分 (`buf[..pend]`) を書き出す。
    ///
    /// 書き込みに失敗したら、GNU と同じく `lbuf` の書き出しの失敗ならその場で
    /// `write error: 原因` を表示して終了する。`stdio` で書く行だけなら失敗を覚えて続け、
    /// 終了時に原因を付けずに `write error` を表示する (GNU の `close_stdout`)。
    /// EPIPE なら静かに終了する。
    fn write_out(&mut self) {
        if self.pend == 0 {
            return;
        }
        if let Err(e) = self.file.write_all(&self.buf[..self.pend]) {
            if is_broken_pipe(&e) {
                fsh_common::closeout::exit(0);
            }
            if self.has_lbuf {
                fsh_common::report_write_error(PROG, &e);
                fsh_common::closeout::exit(1);
            }
            self.stdio_failed = true;
        }
        self.buf.drain(..self.pend);
        self.pend = 0;
        self.has_lbuf = false;
    }

    /// エラーメッセージの表示の前に呼ぶ (GNU の `lbuf` に残っている部分は書き出さない)。
    fn before_error(&mut self) {
        self.write_out();
    }

    /// 残りをすべて書き出す。書き込みに失敗していれば `false`。
    fn finish(&mut self) -> bool {
        if self.pend < self.buf.len() {
            self.pend = self.buf.len();
            self.has_lbuf = true;
        }
        self.write_out();
        if self.stdio_failed {
            fsh_common::report_close_stdout_write_error(PROG);
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits() {
        assert_eq!(number_digits(b"12"), Some(&b"12"[..]));
        assert_eq!(number_digits(b"  +0012"), Some(&b"12"[..]));
        assert_eq!(number_digits(b"000"), Some(&b"0"[..]));
        assert_eq!(number_digits(b"+"), None);
        assert_eq!(number_digits(b""), None);
        assert_eq!(number_digits(b"+ 1"), None);
        assert_eq!(number_digits(b"++1"), None);
        assert_eq!(number_digits(b"\t1"), None);
        assert_eq!(number_digits(b"1 "), None);
        assert_eq!(number_digits(b"-1"), None);
    }

    #[test]
    fn numbers() {
        assert!(matches!(
            parse_number(b"18446744073709551615"),
            Number::U64(u64::MAX)
        ));
        assert!(matches!(
            parse_number(b"18446744073709551616"),
            Number::U128(v) if v == 1 << 64
        ));
        assert!(matches!(
            parse_number(b"340282366920938463463374607431768211455"),
            Number::U128(u128::MAX)
        ));
        assert!(matches!(
            parse_number(b"340282366920938463463374607431768211456"),
            Number::Big(_)
        ));
    }
}
