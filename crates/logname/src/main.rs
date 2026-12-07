//! `logname`: ログイン名を出力する (GNU coreutils 互換)。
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

use std::io::Write;

use args::Command;
use fsh_common::{io_error_message, is_broken_pipe, locale};

const PROG: &str = "logname";

const HELP: &str = "\
Usage: logname [OPTION]
Print the user's login name.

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
    let parsed = args::parse(
        std::env::args_os().skip(1),
        posixly_correct,
        locale::ctype_is_utf8(),
    );
    let out = match parsed {
        Ok(Command::Help) => HELP.as_bytes().to_vec(),
        Ok(Command::Version) => {
            format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).into_bytes()
        }
        Ok(Command::Run) => match sys::login_name() {
            Some(mut name) => {
                name.push(b'\n');
                name
            }
            None => {
                fsh_common::report_error_bytes(PROG, b"no login name");
                return 1;
            }
        },
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    // GNU の close_stdout と同じく、書き込みに失敗したら終了コード 1
    match fsh_common::stdout_file().and_then(|mut f| f.write_all(&out)) {
        Ok(()) => 0,
        // 読み手が先に終了した場合は静かに終了する (SIGPIPE が無視されている場合だけ起きる)
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

#[cfg(unix)]
mod sys {
    use std::ffi::CStr;

    /// ログイン名 (GNU と同じく `getlogin`)。取得できなければ `None`。
    ///
    /// POSIX は `getlogin` (またはそれと同等の処理) を使い、代わりの手段 (`$LOGNAME` 等) に
    /// 頼らないことを求めている。
    pub fn login_name() -> Option<Vec<u8>> {
        // SAFETY: getlogin は引数を取らない。戻り値は NULL か、静的な領域の NUL で終わる文字列。
        let name = unsafe { libc::getlogin() };
        if name.is_null() {
            return None;
        }
        // SAFETY: NULL でないので NUL で終わる文字列を指す (他のスレッドは getlogin を呼ばない)。
        Some(unsafe { CStr::from_ptr(name) }.to_bytes().to_vec())
    }
}

#[cfg(windows)]
mod sys {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    use fsh_common::osstr;
    use windows_sys::Win32::System::WindowsProgramming::GetUserNameW;

    /// ログイン名。gnulib の Windows 向けの `getlogin` と同じく `GetUserNameW` の結果を使う
    /// (whoami と同じ値)。UTF-8 で返す。
    pub fn login_name() -> Option<Vec<u8>> {
        // UNLEN (256) + 終端の NUL
        let mut buf = [0u16; 257];
        let mut len = buf.len() as u32;
        // SAFETY: buf は len 要素の書き込み可能な領域。
        if unsafe { GetUserNameW(buf.as_mut_ptr(), &mut len) } == 0 {
            return None;
        }
        // len は終端の NUL を含む
        let len = (len as usize).saturating_sub(1).min(buf.len());
        let name = OsString::from_wide(&buf[..len]);
        Some(osstr::to_bytes(&name).into_owned())
    }
}
