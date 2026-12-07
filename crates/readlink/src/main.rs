//! `readlink`: シンボリックリンクの値か、正規化したファイル名を出力する (GNU coreutils 互換)。
//!
//! 正規化 (`-f`・`-e`・`-m`) は realpath のライブラリ ([`realpath::canon`]) を使う。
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

use std::ffi::OsStr;
use std::io;

use args::{Command, Options};
use fsh_common::out::StickyOut;
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};
use realpath::canon::{self, Canonicalizer, SysFs};

const PROG: &str = "readlink";

const HELP: &str = "\
Usage: readlink [OPTION]... FILE...
Print value of a symbolic link or canonical file name

  -f, --canonicalize            canonicalize by following every symlink in
                                every component of the given name recursively;
                                all but the last component must exist
  -e, --canonicalize-existing   canonicalize by following every symlink in
                                every component of the given name recursively,
                                all components must exist
  -m, --canonicalize-missing    canonicalize by following every symlink in
                                every component of the given name recursively,
                                without requirements on components existence
  -n, --no-newline              do not output the trailing delimiter
  -q, --quiet
  -s, --silent                  suppress most error messages (on by default)
  -v, --verbose                 report error messages
  -z, --zero                    end each output line with NUL, not newline
      --help        display this help and exit
      --version     output version information and exit

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    run()
}

/// コマンド本体。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    // 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let mut opts = match args::parse(std::env::args_os().skip(1), posixly_correct) {
        Ok(Command::Run(opts)) => opts,
        Ok(Command::Help) => return write_all(HELP.as_bytes()),
        Ok(Command::Version) => {
            return write_all(
                format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes(),
            )
        }
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    if opts.files.len() > 1 {
        if opts.no_newline {
            fsh_common::report_error(PROG, "ignoring --no-newline with multiple arguments");
        }
        opts.no_newline = false;
    }
    let mut out = match fsh_common::stdout_file() {
        Ok(file) => StickyOut::new(PROG, file),
        Err(e) => {
            fsh_common::report_error(PROG, format!("standard output: {}", io_error_message(&e)));
            return 1;
        }
    };
    let ok = process_all(&opts, &mut out);
    // GNU の close_stdout と同じく、書き込みに失敗したら終了コード 1
    match out.finish() {
        Ok(()) => i32::from(!ok),
        // 読み手が先に終了した場合は静かに終了する (SIGPIPE が無視されている場合だけ起きる)
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

/// `--help`・`--version` の出力。
fn write_all(data: &[u8]) -> i32 {
    match fsh_common::write_stdout(data) {
        Ok(()) => 0,
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

/// すべてのファイルを処理する。すべて成功したら `true`。
fn process_all(opts: &Options, out: &mut StickyOut) -> bool {
    let utf8 = locale::ctype_is_utf8();
    let mut canonicalizer = opts.mode.map(|_| Canonicalizer::new(SysFs::new()));
    let mut ok = true;
    let mut value = Vec::new();
    for name in &opts.files {
        let r = match (&mut canonicalizer, opts.mode) {
            (Some(c), Some(mode)) => c
                .canonicalize_into(&osstr::to_bytes(name), mode, false, &mut value)
                .map(|()| canon::to_native(&mut value)),
            _ => read_link(name).map(|v| value = v),
        };
        match r {
            Ok(()) => {
                if !opts.no_newline {
                    value.push(opts.line_end);
                }
                out.write(&value);
            }
            Err(e) => {
                ok = false;
                if opts.verbose {
                    out.report_error(format_args!(
                        "{}: {}",
                        shell_quote_os(name, Style::IfNeeded, utf8),
                        io_error_message(&e)
                    ));
                }
            }
        }
    }
    ok
}

/// シンボリックリンクの値 (`readlink`)。シンボリックリンクでなければ `EINVAL` で失敗する。
fn read_link(name: &OsStr) -> io::Result<Vec<u8>> {
    let target = std::fs::read_link(name)?;
    #[cfg(unix)]
    return Ok(target.into_os_string().into_encoded_bytes());
    #[cfg(not(unix))]
    return Ok(osstr::to_bytes(target.as_os_str()).into_owned());
}
