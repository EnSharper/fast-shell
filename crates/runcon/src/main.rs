//! `runcon`: 別の SELinux のセキュリティコンテキストでコマンドを実行する (GNU coreutils 互換)。
//!
//! SELinux の処理 (libselinux の代わり) は chcon のライブラリ (`chcon::selinux`) と共有する。
//! 起動時間を短くするため、Rust の標準の起動処理 (`lang_start`) を省いて `#![no_main]` で
//! C の `main` を直接定義する (`true` と同じ。理由は true の README を参照)。標準の起動処理は
//! SIGPIPE を無視に変えてしまい、それが `exec` したコマンドに引き継がれる点でも都合が悪い。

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
mod diag;

use std::ffi::OsString;
use std::io;

use args::{Command, Options, ParseError};
use chcon::selinux::{self, Context};
use fsh_common::quote::{locale_quote_bytes, shell_quote_os, Style};
use fsh_common::{is_broken_pipe, locale, osstr};

const PROG: &str = "runcon";

/// runcon 自体のエラー (GNU の `EXIT_CANCELED`)。
const EXIT_CANCELED: i32 = 125;
/// コマンドが見つかったが実行できない (`EXIT_CANNOT_INVOKE`)。
const EXIT_CANNOT_INVOKE: i32 = 126;
/// コマンドが見つからない (`EXIT_ENOENT`)。
const EXIT_ENOENT: i32 = 127;

const HELP: &str = "\
Usage: runcon CONTEXT COMMAND [args]
  or:  runcon [ -c ] [-u USER] [-r ROLE] [-t TYPE] [-l RANGE] COMMAND [args]
Run a program in a different SELinux security context.
With neither CONTEXT nor COMMAND, print the current security context.

Mandatory arguments to long options are mandatory for short options too.
  CONTEXT            Complete security context
  -c, --compute      compute process transition context before modifying
  -t, --type=TYPE    type (for same role as parent)
  -u, --user=USER    user identity
  -r, --role=ROLE    role
  -l, --range=RANGE  levelrange
      --help        display this help and exit
      --version     output version information and exit

Exit status:
  125  if the runcon command itself fails
  126  if COMMAND is found but cannot be invoked
  127  if COMMAND cannot be found
  -    the exit status of COMMAND otherwise

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    let status = run();
    // GNU の close_stdout と同じく、標準エラーへの書き込みに失敗していたら EXIT_CANCELED
    if diag::failed() {
        EXIT_CANCELED
    } else {
        status
    }
}

/// `prog: msg: <errno の説明>` を表示して `EXIT_CANCELED` を返す (GNU の
/// `error (EXIT_CANCELED, errno, ...)`)。
fn fail(msg: &str, err: &io::Error) -> i32 {
    diag::error_with(PROG, msg.as_bytes(), err);
    EXIT_CANCELED
}

/// コマンド本体。終了コードを返す (コマンドを実行できたら戻らない)。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    // GNU は起動時に setlocale するため、引用符はロケールで決まる
    let utf8 = locale::ctype_is_utf8();
    let opts = match args::parse(std::env::args_os().skip(1)) {
        Ok(Command::Run(opts)) => opts,
        Ok(Command::Help) => return write_stdout(HELP.as_bytes()),
        Ok(Command::Version) => {
            let v = format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION"));
            return write_stdout(v.as_bytes());
        }
        Err(ParseError::Usage(e)) => return diag::usage_error(PROG, &e.0, EXIT_CANCELED),
        Err(ParseError::Fatal(msg)) => {
            diag::error(PROG, msg.as_bytes());
            return EXIT_CANCELED;
        }
    };

    if opts.operands.is_empty() {
        return match current_context() {
            Ok(mut context) => {
                context.push(b'\n');
                write_stdout(&context)
            }
            Err(e) => fail("failed to get current context", &e),
        };
    }

    let any_component = opts.user.is_some()
        || opts.role.is_some()
        || opts.type_.is_some()
        || opts.range.is_some()
        || opts.compute;
    let mut operands = opts.operands.iter();
    let context = if any_component { None } else { operands.next() };
    let command: Vec<OsString> = operands.cloned().collect();
    if command.is_empty() {
        return diag::usage_error(PROG, "no command specified", EXIT_CANCELED);
    }
    if !selinux::is_enabled() {
        diag::error(
            PROG,
            format!("{PROG} may be used only on a SELinux kernel").as_bytes(),
        );
        return EXIT_CANCELED;
    }

    let context = match context {
        Some(c) => {
            let c = osstr::to_bytes(c);
            match Context::new(&c) {
                Ok(con) => con,
                Err(e) => {
                    let msg = format!(
                        "failed to create security context: {}",
                        locale_quote_bytes(&c, utf8)
                    );
                    return fail(&msg, &e);
                }
            }
        }
        None => match derived_context(&opts, &command[0], utf8) {
            Ok(con) => con,
            Err(status) => return status,
        },
    };
    let context = context.to_bytes();
    let quoted = locale_quote_bytes(&context, utf8);
    if let Err(e) = selinux::check_context(&context) {
        return fail(&format!("invalid context: {quoted}"), &e);
    }
    if let Err(e) = selinux::setexeccon(&context) {
        return fail(&format!("unable to set security context {quoted}"), &e);
    }
    // -c では PATH を探さない (GNU は execv)
    let err = sys::exec(&command, !opts.compute);
    let status = if err.kind() == io::ErrorKind::NotFound {
        EXIT_ENOENT
    } else {
        EXIT_CANNOT_INVOKE
    };
    let name = locale_quote_bytes(&osstr::to_bytes(&command[0]), utf8);
    diag::error_with(PROG, name.as_bytes(), &err);
    status
}

/// 自分のコンテキスト (`getcon`)。
///
/// libselinux は属性が空なら NULL を返して成功し、GNU はそれを `fputs` に渡して異常終了する。
/// ここでは `EINVAL` の失敗として扱う (README の「GNU との差異」)。
fn current_context() -> io::Result<Vec<u8>> {
    selinux::getcon()?.ok_or_else(invalid_argument)
}

/// `EINVAL`。
fn invalid_argument() -> io::Error {
    #[cfg(unix)]
    {
        io::Error::from_raw_os_error(libc::EINVAL)
    }
    #[cfg(not(unix))]
    {
        io::Error::new(io::ErrorKind::InvalidInput, "Invalid argument")
    }
}

/// `-u`・`-r`・`-t`・`-l`・`-c` から新しいコンテキストを作る (GNU の main の `else` の部分)。
/// 失敗したらエラーを表示して終了コードを返す。
fn derived_context(opts: &Options, command: &OsString, utf8: bool) -> Result<Context, i32> {
    let mut current = match current_context() {
        Ok(c) => c,
        Err(e) => return Err(fail("failed to get current context", &e)),
    };
    if opts.compute {
        // 実行するファイルのコンテキストから、遷移した後のコンテキストを計算する
        let file_context = match selinux::getfilecon(command) {
            Ok(c) => c,
            Err(e) => {
                let msg = format!(
                    "failed to get security context of {}",
                    shell_quote_os(command, Style::Always, utf8)
                );
                return Err(fail(&msg, &e));
            }
        };
        current = match selinux::compute_process_context(&current, &file_context) {
            Ok(c) => c,
            Err(e) => return Err(fail("failed to compute a new context", &e)),
        };
    }
    let mut con = match Context::new(&current) {
        Ok(con) => con,
        Err(e) => {
            let msg = format!(
                "failed to create security context: {}",
                locale_quote_bytes(&current, utf8)
            );
            return Err(fail(&msg, &e));
        }
    };
    // GNU と同じ順 (user, type, range, role) に変え、最初の失敗で終了する
    let sets: [(&str, &Option<Vec<u8>>, selinux::Setter); 4] = [
        ("user", &opts.user, Context::set_user),
        ("type", &opts.type_, Context::set_type),
        ("range", &opts.range, Context::set_range),
        ("role", &opts.role, Context::set_role),
    ];
    for (what, value, set) in sets {
        let Some(value) = value else { continue };
        if let Err(e) = set(&mut con, value) {
            let msg = format!(
                "failed to set new {what}: {}",
                locale_quote_bytes(value, utf8)
            );
            return Err(fail(&msg, &e));
        }
    }
    Ok(con)
}

/// 標準出力に `data` を書く。GNU の close_stdout と同じく、失敗したら終了コード 125。
fn write_stdout(data: &[u8]) -> i32 {
    match fsh_common::write_stdout(data) {
        Ok(()) => 0,
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            diag::error_with(PROG, b"write error", &e);
            EXIT_CANCELED
        }
    }
}

#[cfg(unix)]
mod sys {
    use std::ffi::{c_char, CString, OsString};
    use std::io;
    use std::os::unix::ffi::OsStrExt;

    /// コマンドに置き換わる (`search_path` なら `execvp`、偽なら `execv`)。戻るのは失敗したときだけ。
    pub fn exec(command: &[OsString], search_path: bool) -> io::Error {
        let args = match command
            .iter()
            .map(|a| CString::new(a.as_bytes()))
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(args) => args,
            Err(_) => return io::Error::from_raw_os_error(libc::EINVAL),
        };
        let mut argv: Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
        argv.push(std::ptr::null());
        // 起動時に閉じていた標準入出力は、GNU と同じく閉じたままコマンドに渡す
        // SAFETY: runcon は fd 0〜2 を所有する値を作らず (書き込みは複製した fd に行う)、
        // この直後に exec する。
        unsafe { fsh_common::stdfds::reclose() };
        // SAFETY: argv は NUL 終端の文字列へのポインタの、ヌルポインタで終わる配列で、
        // 呼び出しの間は `args` が保持する。
        unsafe {
            if search_path {
                libc::execvp(argv[0], argv.as_ptr());
            } else {
                libc::execv(argv[0], argv.as_ptr());
            }
        }
        io::Error::last_os_error()
    }
}

#[cfg(windows)]
mod sys {
    use std::ffi::OsString;
    use std::io;

    /// Windows には SELinux が無く、この前で必ず終了する (GNU を libselinux 無しでビルドした場合と
    /// 同じく `may be used only on a SELinux kernel`)。
    pub fn exec(_command: &[OsString], _search_path: bool) -> io::Error {
        chcon::selinux::not_supported()
    }
}
