//! `mktemp`: 一時ファイル・ディレクトリを安全に作り、その名前を出力する (GNU coreutils 互換)。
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
mod template;
mod tempname;

use std::io::Write;

use args::{Command, Options};
use fsh_common::quote::locale_quote_bytes;
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};
use tempname::Kind;

const PROG: &str = "mktemp";

const HELP: &str = "\
Usage: mktemp [OPTION]... [TEMPLATE]
Create a temporary file or directory, safely, and print its name.
TEMPLATE must contain at least 3 consecutive 'X's in last component.
If TEMPLATE is not specified, use tmp.XXXXXXXXXX, and --tmpdir is implied.
Files are created u+rw, and directories u+rwx, minus umask restrictions.

  -d, --directory     create a directory, not a file
  -u, --dry-run       do not create anything; merely print a name (unsafe)
  -q, --quiet         suppress diagnostics about file/dir-creation failure
      --suffix=SUFF   append SUFF to TEMPLATE; SUFF must not contain a slash.
                        This option is implied if TEMPLATE does not end in X
  -p DIR, --tmpdir[=DIR]  interpret TEMPLATE relative to DIR; if DIR is not
                        specified, use $TMPDIR if set, else /tmp.  With
                        this option, TEMPLATE must not be an absolute name;
                        unlike with -t, TEMPLATE may contain slashes, but
                        mktemp creates only the final component
  -t                  interpret TEMPLATE as a single file name component,
                        relative to a directory: $TMPDIR, if set; else the
                        directory specified via -p; else /tmp [deprecated]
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
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let text = match args::parse(std::env::args_os().skip(1), posixly_correct) {
        Ok(Command::Run(opts)) => return mktemp(&opts),
        Ok(Command::Help) => HELP.to_owned(),
        Ok(Command::Version) => format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")),
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    fsh_common::signal::ignore_sigpipe();
    // GNU の close_stdout と同じく、書き込みに失敗したら終了コード 1
    match fsh_common::write_stdout(text.as_bytes()) {
        Ok(()) => 0,
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

/// 雛形を組み立てて作成し、名前を出力する。終了コードを返す。
fn mktemp(opts: &Options) -> i32 {
    let utf8 = locale::ctype_is_utf8();
    let tmpdir_env = std::env::var_os("TMPDIR");
    let tmpl = match template::build(opts, tmpdir_env.as_deref(), utf8) {
        Ok(t) => t,
        Err(msg) => {
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };
    let kind = match (opts.dry_run, opts.directory) {
        (true, _) => Kind::NoCreate,
        (false, true) => Kind::Dir,
        (false, false) => Kind::File,
    };
    let name = match tempname::generate(&tmpl.name, tmpl.x_len, tmpl.suffix_len, kind) {
        Ok(name) => name,
        Err(e) => {
            if !opts.quiet {
                let what = if opts.directory { "directory" } else { "file" };
                fsh_common::report_error(
                    PROG,
                    format!(
                        "failed to create {what} via template {}: {}",
                        locale_quote_bytes(&tmpl.name, utf8),
                        io_error_message(&e)
                    ),
                );
            }
            return 1;
        }
    };

    // SIGPIPE は GNU と同じく既定の扱いのまま (読み手が終了していれば終了させられる)
    let mut line = osstr::to_bytes(&name).into_owned();
    line.push(b'\n');
    let written = fsh_common::stdout_file().and_then(|mut f| f.write_all(&line));
    let Err(e) = written else {
        return 0;
    };
    if opts.dry_run {
        // GNU は終了時の close_stdout で報告する (-q でも表示する)
        fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
    } else {
        // 名前を伝えられなかったので、作ったものを消す
        let _ = if opts.directory {
            std::fs::remove_dir(&name)
        } else {
            std::fs::remove_file(&name)
        };
        if !opts.quiet {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
        }
    }
    1
}
