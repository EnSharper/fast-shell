//! `whoami`: 実効ユーザー ID に対応するユーザー名を出力する (GNU coreutils 互換)。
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

const PROG: &str = "whoami";

const HELP: &str = "\
Usage: whoami [OPTION]...
Print the user name associated with the current effective user ID.
Same as id -un.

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
        Ok(Command::Run) => match sys::user_name() {
            Ok(mut name) => {
                name.push(b'\n');
                name
            }
            Err(msg) => {
                fsh_common::report_error_bytes(PROG, msg.as_bytes());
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
    use std::io;

    use fsh_common::io_error_message;

    /// 実効ユーザー ID のユーザー名 (GNU の `getpwuid (geteuid ())`)。
    ///
    /// 見つからなければ GNU と同じ `cannot find name for user ID N` (`getpwuid` が
    /// エラー番号を返したら `: 理由` を付ける) を返す。
    pub fn user_name() -> Result<Vec<u8>, String> {
        // SAFETY: geteuid は引数を取らず、常に成功する。
        let uid = unsafe { libc::geteuid() };
        let mut buf = vec![0u8; 1024];
        loop {
            // SAFETY: passwd は C の構造体で、すべて 0 のビット列は有効な値 (ポインタは NULL)。
            let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
            let mut result: *mut libc::passwd = std::ptr::null_mut();
            // SAFETY: pwd・result は有効な書き込み先で、buf は buf.len() バイトの書き込み可能な領域。
            let rc = unsafe {
                libc::getpwuid_r(
                    uid,
                    &mut pwd,
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                    &mut result,
                )
            };
            if rc == libc::ERANGE && buf.len() < (1 << 20) {
                buf.resize(buf.len() * 2, 0);
                continue;
            }
            if result.is_null() {
                let mut msg = format!("cannot find name for user ID {uid}");
                if rc != 0 {
                    msg.push_str(": ");
                    msg.push_str(&io_error_message(&io::Error::from_raw_os_error(rc)));
                }
                return Err(msg);
            }
            // SAFETY: 成功したので pw_name は buf の中の NUL で終わる文字列を指す (buf は生きている)。
            return Ok(unsafe { CStr::from_ptr(pwd.pw_name) }.to_bytes().to_vec());
        }
    }
}

#[cfg(windows)]
mod sys {
    use std::ffi::OsString;
    use std::io;
    use std::os::windows::ffi::OsStringExt;

    use fsh_common::{io_error_message, osstr};
    use windows_sys::Win32::System::WindowsProgramming::GetUserNameW;

    /// 現在のスレッドのユーザー名 (`GetUserNameW`)。UTF-8 で返す。
    pub fn user_name() -> Result<Vec<u8>, String> {
        // UNLEN (256) + 終端の NUL
        let mut buf = [0u16; 257];
        let mut len = buf.len() as u32;
        // SAFETY: buf は len 要素の書き込み可能な領域。
        if unsafe { GetUserNameW(buf.as_mut_ptr(), &mut len) } == 0 {
            let err = io::Error::last_os_error();
            return Err(format!(
                "cannot find name for the current user: {}",
                io_error_message(&err)
            ));
        }
        // len は終端の NUL を含む
        let len = (len as usize).saturating_sub(1).min(buf.len());
        let name = OsString::from_wide(&buf[..len]);
        Ok(osstr::to_bytes(&name).into_owned())
    }
}
