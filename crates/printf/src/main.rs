//! `printf`: 書式に従って引数を書式化して出力する (GNU coreutils 互換)。
//!
//! 起動時間を短くするため、Rust の標準の起動処理 (`lang_start`) を省いて `#![no_main]` で
//! C の `main` を直接定義する (`true`・`echo` と同じ。理由は true の README を参照)。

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
mod bignum;
mod f80;
mod float;
mod format;
mod number;
mod output;
mod printable;
mod shquote;

use crate::args::Args;
#[cfg(all(unix, not(test)))]
use crate::args::RawArgs;
use crate::format::{Exit, Format, Printer};
use crate::output::{Finish, Output};

pub const PROG: &str = "printf";

const HELP: &str = "\
Usage: printf FORMAT [ARGUMENT]...
  or:  printf OPTION
Print ARGUMENT(s) according to FORMAT, or execute according to OPTION:

      --help        display this help and exit
      --version     output version information and exit

FORMAT controls the output as in C printf.  Interpreted sequences are:

  \\\"      double quote
  \\\\      backslash
  \\a      alert (BEL)
  \\b      backspace
  \\c      produce no further output
  \\e      escape
  \\f      form feed
  \\n      new line
  \\r      carriage return
  \\t      horizontal tab
  \\v      vertical tab
  \\NNN    byte with octal value NNN (1 to 3 digits)
  \\xHH    byte with hexadecimal value HH (1 to 2 digits)
  \\uHHHH  Unicode (ISO/IEC 10646) character with hex value HHHH (4 digits)
  \\UHHHHHHHH  Unicode character with hex value HHHHHHHH (8 digits)
  %%      a single %
  %b      ARGUMENT as a string with '\\' escapes interpreted,
          except that octal escapes are of the form \\0 or \\0NNN
  %q      ARGUMENT is printed in a format that can be reused as shell input,
          escaping non-printable characters with the proposed POSIX $'' syntax.

and all C format specifications ending with one of diouxXfeEgGcs, with
ARGUMENTs converted to proper type first.  Variable widths are handled.

NOTE: your shell may have its own version of printf, which usually supersedes
the version described here.  Please refer to your shell's documentation
for details about the options it supports.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// C の `main`。標準の起動処理を経ずに呼ばれる。
///
/// # Safety
///
/// C の起動処理から、`argc` 個の有効な NUL 終端の文字列へのポインタを持つ `argv` を渡して
/// 呼ばれること (Windows では引数を使わない)。
#[cfg(not(test))]
#[no_mangle]
pub unsafe extern "C" fn main(
    argc: std::ffi::c_int,
    argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    #[cfg(unix)]
    {
        let argc = usize::try_from(argc).unwrap_or(0);
        let raw: &[*const std::ffi::c_char] = if argv.is_null() || argc == 0 {
            &[]
        } else {
            // SAFETY: C の起動処理が渡す argv は argc 個の有効なポインタを持ち、
            // プロセスの終了まで変更されない。
            unsafe { std::slice::from_raw_parts(argv, argc) }
        };
        // SAFETY: argv の各要素はプロセスの終了まで有効な NUL 終端の文字列を指す
        // (`argv[argc]` の NULL は含めていない)。
        run(Args::Raw(unsafe { RawArgs::new(raw) }).skip(1))
    }
    #[cfg(windows)]
    {
        // C ランタイムの argv は ANSI コードページなので使わない
        let _ = (argc, argv);
        let owned: Vec<Vec<u8>> = std::env::args_os()
            .skip(1)
            .map(|a| fsh_common::osstr::to_bytes(&a).into_owned())
            .collect();
        run(Args::Owned(&owned))
    }
}

/// 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する。
fn ignore_sigpipe() {
    #[cfg(unix)]
    // SAFETY: SIGPIPE の処理を SIG_IGN (無視) にするだけで、ハンドラは登録しない。
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
}

/// コマンド本体。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run(args: Args<'_>) -> i32 {
    ignore_sigpipe();
    let mut out = Output::new();

    // getopt を使わず、`--help` / `--version` は引数がちょうど 1 つのときだけ (省略形は不可)
    if args.len() == 1 {
        match args.get(0).unwrap_or_default() {
            b"--help" => {
                out.buf.extend_from_slice(HELP.as_bytes());
                return finish(&mut out, 0);
            }
            b"--version" => {
                let v = format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION"));
                out.buf.extend_from_slice(v.as_bytes());
                return finish(&mut out, 0);
            }
            _ => {}
        }
    }
    let mut rest = args;
    if rest.get(0) == Some(b"--") {
        rest = rest.skip(1);
    }
    let Some(format) = rest.get(0) else {
        fsh_common::report_error(PROG, "missing operand");
        eprintln!("Try '{PROG} --help' for more information.");
        return 1;
    };
    let rest = rest.skip(1);

    let utf8 = fsh_common::locale::ctype_is_utf8();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let format = Format::parse(format, utf8);
    let mut printer = Printer::new(&mut out, utf8, posixly_correct);
    let result = print_all(&mut printer, &format, rest);
    let status = match result {
        Ok(()) => printer.status,
        Err(Exit::Stop) => 0,
        Err(Exit::Fatal) => 1,
    };
    finish(&mut out, status)
}

/// 引数がなくなるまで書式を繰り返し実行する (GNU の `main` のループ)。
fn print_all(printer: &mut Printer<'_>, format: &Format, args: Args<'_>) -> Result<(), Exit> {
    let mut args = args;
    loop {
        let used = printer.run_once(format, args)?;
        args = args.skip(used);
        if used == 0 || args.is_empty() {
            break;
        }
    }
    if let Some(first) = args.get(0) {
        let msg = format!(
            "warning: ignoring excess arguments, starting with {}",
            fsh_common::quote::locale_quote_bytes(first, printer.utf8)
        );
        printer.error(msg.as_bytes());
    }
    Ok(())
}

/// 出力を書き出して終了コードを返す (GNU の `close_stdout`)。
fn finish(out: &mut Output, status: i32) -> i32 {
    match out.finish() {
        Finish::Ok | Finish::BrokenPipe => status,
        Finish::Error(detail) => {
            match detail {
                Some(d) => fsh_common::report_error(PROG, format!("write error: {d}")),
                None => fsh_common::report_close_stdout_write_error(PROG),
            }
            1
        }
    }
}
