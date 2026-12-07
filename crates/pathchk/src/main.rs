//! `pathchk`: ファイル名が有効か・移植可能かを検査する (GNU coreutils 互換)。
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
mod check;
mod sys;

use std::borrow::Cow;
use std::io::{self, Write};

use args::Command;
use fsh_common::{io_error_message, is_broken_pipe};

const PROG: &str = "pathchk";

const HELP: &str = "\
Usage: pathchk [OPTION]... NAME...
Diagnose invalid or non-portable file names.

  -p                  check for most POSIX systems
  -P                  check for empty names and leading \"-\"
      --portability   check for all POSIX systems (equivalent to -p -P)
      --help        display this help and exit
      --version     output version information and exit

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
        let names: Vec<&std::ffi::CStr> = raw
            .iter()
            .skip(1)
            // SAFETY: argv の各要素はプロセスの終了まで有効な NUL 終端の文字列を指す
            // (`argv[argc]` の NULL は含めていない)。
            .map(|&p| unsafe { std::ffi::CStr::from_ptr(p) })
            .collect();
        run(&names)
    }
    #[cfg(windows)]
    {
        // C ランタイムの argv は ANSI コードページなので使わない
        let _ = (argc, argv);
        let names: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
        run(&names)
    }
}

/// コマンドラインの引数 1 つ。Unix では argv を複製せずに参照する。
trait Name {
    /// 名前のバイト列 (Windows では UTF-8)。
    fn bytes(&self) -> Cow<'_, [u8]>;
    /// `lstat` が成功するか。
    fn lstat(&self) -> io::Result<()>;
}

#[cfg(unix)]
impl Name for &std::ffi::CStr {
    fn bytes(&self) -> Cow<'_, [u8]> {
        Cow::Borrowed(self.to_bytes())
    }

    fn lstat(&self) -> io::Result<()> {
        sys::lstat(self)
    }
}

#[cfg(not(unix))]
impl Name for std::ffi::OsString {
    fn bytes(&self) -> Cow<'_, [u8]> {
        fsh_common::osstr::to_bytes(self)
    }

    fn lstat(&self) -> io::Result<()> {
        std::fs::symlink_metadata(self).map(|_| ())
    }
}

/// コマンド本体。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run<N: Name>(args: &[N]) -> i32 {
    // 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    // オプションの部分だけを OsString にして解析し、残りの NAME は複製せずに検査する
    let n = args::option_count(args.iter().map(|a| a.bytes()));
    let opts_part = args[..n]
        .iter()
        .map(|a| fsh_common::osstr::from_bytes(&a.bytes()));
    let text = match args::parse(opts_part, n < args.len()) {
        Ok(Command::Help) => HELP.to_owned(),
        Ok(Command::Version) => format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")),
        Ok(Command::Run(opts)) => {
            let utf8 = fsh_common::locale::ctype_is_utf8();
            let mut ok = true;
            for name in &args[n..] {
                let file = name.bytes();
                if let Err(msg) =
                    check::validate(&file, opts.basic, opts.extra, utf8, || name.lstat())
                {
                    fsh_common::report_error(PROG, msg);
                    ok = false;
                }
            }
            return i32::from(!ok);
        }
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    // GNU の close_stdout と同じく、書き込みに失敗したら終了コード 1
    match fsh_common::stdout_file().and_then(|mut f| f.write_all(text.as_bytes())) {
        Ok(()) => 0,
        // 読み手が先に終了した場合は静かに終了する (SIGPIPE が無視されている場合だけ起きる)
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}
