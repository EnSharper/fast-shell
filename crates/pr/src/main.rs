//! `pr`: ファイルを印刷用にページ付け・段組みする (GNU coreutils 互換)。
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
mod pr;
mod reader;

use std::io;

use args::{ArgError, Command, Env};
use fsh_common::out::Out;
use fsh_common::{io_error_message, locale};
use pr::{Pr, Stop};

const PROG: &str = "pr";

const HELP: &str = r#"Usage: pr [OPTION]... [FILE]...
Paginate or columnate FILE(s) for printing.

With no FILE, or when FILE is -, read standard input.

Mandatory arguments to long options are mandatory for short options too.
  +FIRST_PAGE[:LAST_PAGE], --pages=FIRST_PAGE[:LAST_PAGE]
                    begin [stop] printing with page FIRST_[LAST_]PAGE
  -COLUMN, --columns=COLUMN
                    output COLUMN columns and print columns down,
                    unless -a is used. Balance number of lines in the
                    columns on each page
  -a, --across      print columns across rather than down, used together
                    with -COLUMN
  -c, --show-control-chars
                    use hat notation (^G) and octal backslash notation
  -d, --double-space
                    double space the output
  -D, --date-format=FORMAT
                    use FORMAT for the header date
  -e[CHAR[WIDTH]], --expand-tabs[=CHAR[WIDTH]]
                    expand input CHARs (TABs) to tab WIDTH (8)
  -F, -f, --form-feed
                    use form feeds instead of newlines to separate pages
                    (by a 3-line page header with -F or a 5-line header
                    and trailer without -F)
  -h, --header=HEADER
                    use a centered HEADER instead of filename in page header,
                    -h "" prints a blank line, don't use -h""
  -i[CHAR[WIDTH]], --output-tabs[=CHAR[WIDTH]]
                    replace spaces with CHARs (TABs) to tab WIDTH (8)
  -J, --join-lines  merge full lines, turns off -W line truncation, no column
                    alignment, --sep-string[=STRING] sets separators
  -l, --length=PAGE_LENGTH
                    set the page length to PAGE_LENGTH (66) lines
                    (default number of lines of text 56, and with -F 63).
                    implies -t if PAGE_LENGTH <= 10
  -m, --merge       print all files in parallel, one in each column,
                    truncate lines, but join lines of full length with -J
  -n[SEP[DIGITS]], --number-lines[=SEP[DIGITS]]
                    number lines, use DIGITS (5) digits, then SEP (TAB),
                    default counting starts with 1st line of input file
  -N, --first-line-number=NUMBER
                    start counting with NUMBER at 1st line of first
                    page printed (see +FIRST_PAGE)
  -o, --indent=MARGIN
                    offset each line with MARGIN (zero) spaces, do not
                    affect -w or -W, MARGIN will be added to PAGE_WIDTH
  -r, --no-file-warnings
                    omit warning when a file cannot be opened
  -s[CHAR], --separator[=CHAR]
                    separate columns by a single character, default for CHAR
                    is the <TAB> character without -w and 'no char' with -w.
                    -s[CHAR] turns off line truncation of all 3 column
                    options (-COLUMN|-a -COLUMN|-m) except -w is set
  -S[STRING], --sep-string[=STRING]
                    separate columns by STRING,
                    without -S: Default separator <TAB> with -J and <space>
                    otherwise (same as -S" "), no effect on column options
  -t, --omit-header  omit page headers and trailers;
                     implied if PAGE_LENGTH <= 10
  -T, --omit-pagination
                    omit page headers and trailers, eliminate any pagination
                    by form feeds set in input files
  -v, --show-nonprinting
                    use octal backslash notation
  -w, --width=PAGE_WIDTH
                    set page width to PAGE_WIDTH (72) characters for
                    multiple text-column output only, -s[char] turns off (72)
  -W, --page-width=PAGE_WIDTH
                    set page width to PAGE_WIDTH (72) characters always,
                    truncate lines, except -J option is set, no interference
                    with -S or -s
      --help        display this help and exit
      --version     output version information and exit

fast-shell: <https://github.com/EnSharper/fast-shell>
"#;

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
    run()
}

/// コマンドの入口。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    let env = Env {
        posixly_correct: std::env::var_os("POSIXLY_CORRECT").is_some(),
        hard_time_locale: hard_time_locale(),
        utf8: locale::ctype_is_utf8(),
    };
    let opts = match args::parse(std::env::args_os().skip(1), env) {
        Ok(Command::Run(opts)) => opts,
        Ok(Command::Help) => return write_stdout(HELP.as_bytes()),
        Ok(Command::Version) => return write_stdout(fsh_common::version_text(PROG).as_bytes()),
        Err(ArgError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
        Err(ArgError::Fatal(msg)) => {
            fsh_common::report_error_bytes(PROG, &msg);
            return 1;
        }
    };
    let out = match fsh_common::stdout_file() {
        Ok(file) => Out::new(PROG, file),
        Err(e) => {
            fsh_common::report_error(PROG, format!("standard output: {}", io_error_message(&e)));
            return 1;
        }
    };
    let mut pr = Pr::new(opts, out, env.utf8);
    match pr
        .run()
        .and_then(|ok| pr.out().flush().map(|()| ok).map_err(Stop::Write))
    {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(Stop::Write(e)) => write_failure(&e),
        Err(Stop::Fatal(msg)) => {
            // GNU の `error (EXIT_FAILURE, ...)` と同じく、出力を書き出してから表示する
            if let Err(e) = pr.out().flush() {
                return write_failure(&e);
            }
            fsh_common::report_error_bytes(PROG, &msg);
            1
        }
    }
}

/// gnulib の `hard_locale (LC_TIME)`: `LC_TIME` のロケールが C・POSIX 以外か。
///
/// `setlocale` は使わず、`LC_ALL` → `LC_TIME` → `LANG` の順に最初に設定されている値を見る
/// (`fsh_common::locale` と同じ方針)。
fn hard_time_locale() -> bool {
    for name in ["LC_ALL", "LC_TIME", "LANG"] {
        if let Some(value) = std::env::var_os(name) {
            if !value.is_empty() {
                return value != "C" && value != "POSIX";
            }
        }
    }
    false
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
