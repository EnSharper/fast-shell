//! `numfmt`: 数値を人間が読みやすい形式に変換する (GNU coreutils 互換)。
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
mod convert;
mod fast;
mod fields;

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

use args::{ArgError, Command, Invalid, Options};
use convert::{Converter, Stop};
use fsh_common::out::Out;
use fsh_common::safeio::safe_read;
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr, IN_BUF_SIZE};

const PROG: &str = "numfmt";

const HELP: &str = "\
Usage: numfmt [OPTION]... [NUMBER]...
Reformat NUMBER(s), or the numbers from standard input if none are specified.

Mandatory arguments to long options are mandatory for short options too.
      --debug          print warnings about invalid input
  -d, --delimiter=X    use X instead of whitespace for field delimiter
      --field=FIELDS   replace the numbers in these input fields (default=1);
                         see FIELDS below
      --format=FORMAT  use printf style floating-point FORMAT;
                         see FORMAT below for details
      --from=UNIT      auto-scale input numbers to UNITs; default is 'none';
                         see UNIT below
      --from-unit=N    specify the input unit size (instead of the default 1)
      --grouping       use locale-defined grouping of digits, e.g. 1,000,000
                         (which means it has no effect in the C/POSIX locale)
      --header[=N]     print (without converting) the first N header lines;
                         N defaults to 1 if not specified
      --invalid=MODE   failure mode for invalid numbers: MODE can be:
                         abort (default), fail, warn, ignore
      --padding=N      pad the output to N characters; positive N will
                         right-align; negative N will left-align;
                         padding is ignored if the output is wider than N;
                         the default is to automatically pad if a whitespace
                         is found
      --round=METHOD   use METHOD for rounding when scaling; METHOD can be:
                         up, down, from-zero (default), towards-zero, nearest
      --suffix=SUFFIX  add SUFFIX to output numbers, and accept optional
                         SUFFIX in input numbers
      --to=UNIT        auto-scale output numbers to UNITs; see UNIT below
      --to-unit=N      the output unit size (instead of the default 1)
  -z, --zero-terminated    line delimiter is NUL, not newline
      --help        display this help and exit
      --version     output version information and exit

UNIT options:
  none       no auto-scaling is done; suffixes will trigger an error
  auto       accept optional single/two letter suffix:
               1K = 1000,
               1Ki = 1024,
               1M = 1000000,
               1Mi = 1048576,
  si         accept optional single letter suffix:
               1K = 1000,
               1M = 1000000,
               ...
  iec        accept optional single letter suffix:
               1K = 1024,
               1M = 1048576,
               ...
  iec-i      accept optional two-letter suffix:
               1Ki = 1024,
               1Mi = 1048576,
               ...

FIELDS supports cut(1) style field ranges:
  N    N'th field, counted from 1
  N-   from N'th field, to end of line
  N-M  from N'th to M'th field (inclusive)
  -M   from first to M'th field (inclusive)
  -    all fields
Multiple fields/ranges can be separated with commas

FORMAT must be suitable for printing one floating-point argument '%f'.
Optional quote (%'f) will enable --grouping (if supported by current locale).
Optional width value (%10f) will pad output. Optional zero (%010f) width
will zero pad the number. Optional negative values (%-10f) will left align.
Optional precision (%.1f) will override the input determined precision.

Exit status is 0 if all input numbers were successfully converted.
By default, numfmt will stop at the first conversion error with exit status 2.
With --invalid='fail' a warning is printed for each conversion error
and the exit status is 2.  With --invalid='warn' each conversion error is
diagnosed, but the exit status is 0.  With --invalid='ignore' conversion
errors are not diagnosed and the exit status is 0.

Examples:
  $ numfmt --to=si 1000
            -> \"1.0K\"
  $ numfmt --to=iec 2048
           -> \"2.0K\"
  $ numfmt --to=iec-i 4096
           -> \"4.0Ki\"
  $ echo 1K | numfmt --from=si
           -> \"1000\"
  $ echo 1K | numfmt --from=iec
           -> \"1024\"
  $ df -B1 | numfmt --header --field 2-4 --to=si
  $ ls -l  | numfmt --header --field 5 --to=iec
  $ ls -lh | numfmt --header --field 5 --from=iec --padding=10
  $ ls -lh | numfmt --header --field 5 --from=iec --format %10f

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// 変換に失敗した数値があった場合の終了コード。
const EXIT_CONVERSION_WARNINGS: u8 = 2;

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
    let utf8 = locale::ctype_is_utf8();
    let opts = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(Command::Run(opts)) => opts,
        Ok(Command::Help) => return write_stdout(HELP.as_bytes()),
        Ok(Command::Version) => return write_stdout(fsh_common::version_text(PROG).as_bytes()),
        Err(ArgError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
        Err(ArgError::Fatal { warnings, msg }) => {
            for w in warnings {
                fsh_common::report_error(PROG, w);
            }
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };
    for w in &opts.warnings {
        fsh_common::report_error(PROG, w);
    }
    let mut out = match fsh_common::stdout_file() {
        Ok(file) => Out::new(PROG, file),
        Err(e) => {
            fsh_common::report_error(PROG, format!("standard output: {}", io_error_message(&e)));
            return 1;
        }
    };
    let result = run(&opts, &mut out, utf8);
    let flushed = out.flush();
    match result {
        Ok(valid) => {
            if let Err(e) = flushed {
                return write_failure(&e);
            }
            if opts.debug && !valid {
                fsh_common::report_error(PROG, "failed to convert some of the input numbers");
            }
            if !valid && !matches!(opts.invalid, Invalid::Warn | Invalid::Ignore) {
                i32::from(EXIT_CONVERSION_WARNINGS)
            } else {
                0
            }
        }
        Err(Stop::Exit(code)) => match flushed {
            Err(e) if !is_broken_pipe(&e) => write_failure(&e),
            _ => i32::from(code),
        },
        Err(Stop::Write(e)) => write_failure(&e),
    }
}

/// コマンド本体。全ての数値を変換できたら `Ok(true)`。
fn run(opts: &Options, out: &mut Out, utf8: bool) -> Result<bool, Stop> {
    let mut conv = Converter::new(opts, utf8);
    conv.reserve_padding(out)?;
    let mut valid = true;
    let mut line = Vec::new();
    if !opts.operands.is_empty() {
        for arg in &opts.operands {
            line.clear();
            line.extend_from_slice(&osstr::to_bytes(arg));
            line.extend_from_slice(&[0, 0]);
            valid &= conv.process_line(&mut line, true, out)?;
        }
        return Ok(valid);
    }

    let mut input = match fsh_common::stdin_file() {
        Ok(f) => f,
        Err(e) => return Err(read_error(out, &e)),
    };
    // パイプや端末からの入力では、入力を待つ前に出力を書き出す
    let interactive = !matches!(fsh_common::regular_file_metadata(&input), Ok(Some(_)));
    let mut reader = LineReader::new(opts.line_delim, interactive);
    let mut header = opts.header;
    while header > 0 {
        header -= 1;
        match reader.next_line(&mut input, out) {
            Ok(Some(l)) => {
                // fputs: NUL より前だけを出力する
                let n = l.iter().position(|&b| b == 0).unwrap_or(l.len());
                out.write(&l[..n])?;
            }
            Ok(None) => break,
            Err(e) => return Err(e),
        }
    }
    loop {
        while let Some(n) = conv.fast_line(reader.buffered(), out)? {
            reader.consume(n);
        }
        let n = conv.text_lines(reader.buffered());
        if n > 0 {
            out.write(&reader.buffered()[..n])?;
            reader.consume(n);
            valid = false;
            continue;
        }
        let l = match reader.next_line(&mut input, out) {
            Ok(Some(l)) => l,
            Ok(None) => break,
            Err(e) => return Err(e),
        };
        let newline = l.last() == Some(&opts.line_delim);
        line.clear();
        line.extend_from_slice(if newline { &l[..l.len() - 1] } else { l });
        line.extend_from_slice(&[0, 0]);
        match conv.process_line(&mut line, newline, out) {
            Ok(v) => valid &= v,
            Err(stop) => {
                // 書き込みエラー (EPIPE・ENOSPC 等) では GNU は位置を戻さない
                // (EPIPE は SIGPIPE で終わり、ENOSPC は最後まで読んでから `_exit` で終わる)
                if matches!(stop, Stop::Exit(_)) {
                    reader.unread(&mut input);
                }
                return Err(stop);
            }
        }
    }
    Ok(valid)
}

fn read_error(out: &mut Out, e: &io::Error) -> Stop {
    out.report_error(format_args!("error reading input: {}", io_error_message(e)));
    Stop::Exit(1)
}

/// 区切り文字ごとに入力を返す (GNU の `getdelim`)。
struct LineReader {
    delim: u8,
    buf: Vec<u8>,
    /// `buf` の未処理の部分の先頭と終わり。
    start: usize,
    end: usize,
    eof: bool,
    /// 読み込みの前に出力を書き出すか。
    flush_before_read: bool,
}

impl LineReader {
    fn new(delim: u8, flush_before_read: bool) -> Self {
        LineReader {
            flush_before_read,
            delim,
            buf: vec![0; IN_BUF_SIZE],
            start: 0,
            end: 0,
            eof: false,
        }
    }

    /// 読み込んだがまだ処理していない部分。
    #[inline(always)]
    fn buffered(&self) -> &[u8] {
        &self.buf[self.start..self.end]
    }

    /// [`LineReader::buffered`] の先頭の `n` バイトを処理済みにする。
    #[inline(always)]
    fn consume(&mut self, n: usize) {
        debug_assert!(n <= self.end - self.start);
        self.start += n;
    }

    /// 読み込んだがまだ処理していない部分の分だけ、入力の位置を戻す。
    ///
    /// 途中で終了するときに呼ぶ。GNU は `exit` で glibc が標準入力を `fflush` し、
    /// シークできる入力なら読み過ぎた分の位置を戻す (`{ numfmt; cat; } < file` で
    /// 残りが `cat` に渡る)。シークできない入力では何もしない。
    fn unread(&self, input: &mut File) {
        let rest = self.end - self.start;
        if rest == 0 {
            return;
        }
        if let Ok(rest) = i64::try_from(rest) {
            // パイプなどシークできない入力では失敗するので、結果は無視する
            let _ = input.seek(SeekFrom::Current(-rest));
        }
    }

    /// 次の行 (区切り文字を含む)。入力の終わりなら `None`。
    fn next_line(&mut self, input: &mut impl Read, out: &mut Out) -> Result<Option<&[u8]>, Stop> {
        let mut scanned = self.start;
        loop {
            if let Some(i) = fsh_common::scan::find(self.delim, &self.buf[scanned..self.end]) {
                let s = self.start;
                let e = scanned + i + 1;
                self.start = e;
                return Ok(Some(&self.buf[s..e]));
            }
            if self.eof {
                if self.start == self.end {
                    return Ok(None);
                }
                let s = self.start;
                self.start = self.end;
                return Ok(Some(&self.buf[s..self.end]));
            }
            // 未処理の部分を先頭に寄せ、足りなければ広げる
            if self.start > 0 {
                self.buf.copy_within(self.start..self.end, 0);
                self.end -= self.start;
                self.start = 0;
            }
            scanned = self.end;
            if self.end == self.buf.len() {
                let add = self.buf.len();
                if self.buf.try_reserve_exact(add).is_err() {
                    out.report_error("memory exhausted");
                    return Err(Stop::Exit(1));
                }
                self.buf.resize(self.buf.len() + add, 0);
            }
            if self.flush_before_read {
                out.flush()?;
            }
            let n = match safe_read(input, &mut self.buf[self.end..]) {
                Ok(n) => n,
                Err(e) => return Err(read_error(out, &e)),
            };
            if n == 0 {
                self.eof = true;
            }
            self.end += n;
        }
    }
}

fn write_stdout(data: &[u8]) -> i32 {
    match fsh_common::write_stdout(data) {
        Ok(()) => 0,
        Err(e) => write_failure(&e),
    }
}

/// 書き込みエラーの終了処理 (GNU の `close_stdout`)。
fn write_failure(e: &io::Error) -> i32 {
    if fsh_common::report_write_failure(PROG, e) {
        1
    } else {
        0
    }
}
