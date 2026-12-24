//! `tr`: 標準入力の文字を変換・削除・圧縮して標準出力に書き出す (GNU coreutils 互換)。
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
mod filter;
mod spec;

use std::ffi::OsString;
use std::io::{self, Write};

use args::{Command, Options};
use filter::Filter;
use fsh_common::pipegrow::InputPipe;
use fsh_common::quote::locale_quote_bytes;
use fsh_common::safeio::safe_read;
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr, IN_BUF_SIZE};
use spec::{Flags, Spec};

const PROG: &str = "tr";

const HELP: &str = "\
Usage: tr [OPTION]... STRING1 [STRING2]
Translate, squeeze, and/or delete characters from standard input,
writing to standard output.  STRING1 and STRING2 specify arrays of
characters ARRAY1 and ARRAY2 that control the action.

  -c, -C, --complement    use the complement of ARRAY1
  -d, --delete            delete characters in ARRAY1, do not translate
  -s, --squeeze-repeats   replace each sequence of a repeated character
                            that is listed in the last specified ARRAY,
                            with a single occurrence of that character
  -t, --truncate-set1     first truncate ARRAY1 to length of ARRAY2
      --help        display this help and exit
      --version     output version information and exit

ARRAYs are specified as strings of characters.  Most represent themselves.
Interpreted sequences are:

  \\NNN            character with octal value NNN (1 to 3 octal digits)
  \\\\              backslash
  \\a              audible BEL
  \\b              backspace
  \\f              form feed
  \\n              new line
  \\r              return
  \\t              horizontal tab
  \\v              vertical tab
  CHAR1-CHAR2     all characters from CHAR1 to CHAR2 in ascending order
  [CHAR*]         in ARRAY2, copies of CHAR until length of ARRAY1
  [CHAR*REPEAT]   REPEAT copies of CHAR, REPEAT octal if starting with 0
  [:alnum:]       all letters and digits
  [:alpha:]       all letters
  [:blank:]       all horizontal whitespace
  [:cntrl:]       all control characters
  [:digit:]       all digits
  [:graph:]       all printable characters, not including space
  [:lower:]       all lower case letters
  [:print:]       all printable characters, including space
  [:punct:]       all punctuation characters
  [:space:]       all horizontal or vertical whitespace
  [:upper:]       all upper case letters
  [:xdigit:]      all hexadecimal digits
  [=CHAR=]        all characters which are equivalent to CHAR

Translation occurs if -d is not given and both STRING1 and STRING2 appear.
-t is only significant when translating.  ARRAY2 is extended to length of
ARRAY1 by repeating its last character as necessary.  Excess characters
of ARRAY2 are ignored.  Character classes expand in unspecified order;
while translating, [:lower:] and [:upper:] may be used in pairs to
specify case conversion.  Squeezing occurs after translation or deletion.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// 処理を打ち切る出力のエラー。
enum Fatal {
    /// 読み手が終了した (静かに終了する)。
    BrokenPipe,
    /// それ以外の書き込みエラー。
    Write(io::Error),
}

impl From<io::Error> for Fatal {
    fn from(e: io::Error) -> Self {
        if is_broken_pipe(&e) {
            Fatal::BrokenPipe
        } else {
            Fatal::Write(e)
        }
    }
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
    let cmd = match args::parse(std::env::args_os().skip(1)) {
        Ok(cmd) => cmd,
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    let result = match cmd {
        Command::Help => write_stdout(HELP.as_bytes()).map(|()| true),
        Command::Version => write_stdout(fsh_common::version_text(PROG).as_bytes()).map(|()| true),
        Command::Run(opts) => {
            // -A は C ロケールにする (引用符が '…' になる)
            let utf8 = !opts.c_locale && locale::ctype_is_utf8();
            run(&opts, utf8)
        }
    };
    match result {
        Ok(true) => 0,
        Ok(false) => 1,
        // `tr ... | head` のように読み手が先に終了した場合は静かに終了する
        Err(Fatal::BrokenPipe) => 0,
        Err(Fatal::Write(e)) => {
            fsh_common::report_write_error(PROG, &e);
            1
        }
    }
}

fn write_stdout(data: &[u8]) -> Result<(), Fatal> {
    fsh_common::write_stdout(data)?;
    Ok(())
}

/// 引数のエラーを表示する。`note` は 2 行目の説明 (`tr: ` を付けない)。
fn usage_error(msg: &str, note: Option<&str>) {
    fsh_common::report_error(PROG, msg);
    if let Some(note) = note {
        fsh_common::closeout::write_stderr(format!("{note}\n").as_bytes());
    }
    fsh_common::report_try_help(PROG);
}

fn quote(s: &OsString, utf8: bool) -> String {
    locale_quote_bytes(&osstr::to_bytes(s), utf8)
}

/// オペランドの個数を検査する (GNU の `main` と同じ判定)。
fn check_operands(opts: &Options, utf8: bool) -> bool {
    let n = opts.operands.len();
    let min = 1 + usize::from(opts.delete == opts.squeeze);
    let max = 1 + usize::from(opts.delete <= opts.squeeze);
    if n < min {
        match opts.operands.last() {
            None => usage_error("missing operand", None),
            Some(last) => usage_error(
                &format!("missing operand after {}", quote(last, utf8)),
                Some(if opts.squeeze {
                    "Two strings must be given when both deleting and squeezing repeats."
                } else {
                    "Two strings must be given when translating."
                }),
            ),
        }
        return false;
    }
    if max < n {
        usage_error(
            &format!("extra operand {}", quote(&opts.operands[max], utf8)),
            (n == 2)
                .then_some("Only one string may be given when deleting without squeezing repeats."),
        );
        return false;
    }
    true
}

/// コマンド本体。正常に終わったら `Ok(true)`。
fn run(opts: &Options, utf8: bool) -> Result<bool, Fatal> {
    if !check_operands(opts, utf8) {
        return Ok(false);
    }
    let mut warn = |msg: String| fsh_common::report_error(PROG, msg);
    let parse =
        |s: &OsString, warn: &mut dyn FnMut(String)| Spec::parse(&osstr::to_bytes(s), utf8, warn);
    let s1 = parse(&opts.operands[0], &mut warn);
    let s1 = match s1 {
        Ok(s) => s,
        Err(e) => return report(&e),
    };
    let s2 = match opts.operands.get(1).map(|s| parse(s, &mut warn)) {
        None => None,
        Some(Ok(s)) => Some(s),
        Some(Err(e)) => return report(&e),
    };
    let flags = Flags {
        complement: opts.complement,
        delete: opts.delete,
        squeeze: opts.squeeze,
        truncate_set1: opts.truncate_set1,
    };
    let plan = match spec::plan(s1, s2, flags) {
        Ok(plan) => plan,
        Err(e) => return report(&e),
    };
    filter_stdin(Filter::new(plan))
}

fn report(e: &spec::Error) -> Result<bool, Fatal> {
    fsh_common::report_error(PROG, &e.0);
    Ok(false)
}

/// 標準入力を読み、処理して標準出力に書き出す。読み込むたびに書き出す。
fn filter_stdin(mut filter: Filter) -> Result<bool, Fatal> {
    let (input, mut out) = match (fsh_common::stdin_file(), fsh_common::stdout_file()) {
        (Ok(i), Ok(mut o)) => {
            // GNU の書き込みの単位 (BUFSIZ)
            o.set_message_size(8192);
            (i, o)
        }
        (Err(e), _) => {
            fsh_common::report_error(PROG, format!("read error: {}", io_error_message(&e)));
            return Ok(false);
        }
        (_, Err(e)) => return Err(Fatal::Write(e)),
    };
    let mut input = InputPipe::new(&input);
    let mut buf = vec![0u8; IN_BUF_SIZE];
    loop {
        let n = match safe_read(&mut input, &mut buf) {
            Ok(0) => return Ok(true),
            Ok(n) => n,
            Err(e) => {
                fsh_common::report_error(PROG, format!("read error: {}", io_error_message(&e)));
                return Ok(false);
            }
        };
        let len = filter.process(&mut buf[..n]);
        if len > 0 {
            out.write_all(&buf[..len])?;
        }
    }
}
