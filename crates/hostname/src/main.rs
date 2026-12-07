//! `hostname`: ホスト名を表示・設定する (GNU coreutils 互換)。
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
use fsh_common::quote::locale_quote_bytes;
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};

const PROG: &str = "hostname";

const HELP: &str = "\
Usage: hostname [NAME]
  or:  hostname OPTION
Print or set the hostname of the current system.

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
    let utf8 = locale::ctype_is_utf8();
    let parsed = args::parse(std::env::args_os().skip(1), posixly_correct, utf8);
    let out = match parsed {
        Ok(Command::Help) => HELP.as_bytes().to_vec(),
        Ok(Command::Version) => {
            format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).into_bytes()
        }
        Ok(Command::Print) => match sys::get_hostname() {
            Ok(mut name) => {
                name.push(b'\n');
                name
            }
            Err(e) => {
                fsh_common::report_error(
                    PROG,
                    format!("cannot determine hostname: {}", io_error_message(&e)),
                );
                return 1;
            }
        },
        Ok(Command::Set(name)) => {
            if let Err(e) = sys::set_hostname(&name) {
                fsh_common::report_error(
                    PROG,
                    format!(
                        "cannot set name to {}: {}",
                        locale_quote_bytes(&osstr::to_bytes(&name), utf8),
                        io_error_message(&e)
                    ),
                );
                return 1;
            }
            return 0;
        }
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
    use std::ffi::{c_char, c_int, OsStr};
    use std::io;
    use std::os::unix::ffi::OsStrExt;

    /// 最初に試すバッファの大きさ (GNU の xgethostname と同じ)。
    const INITIAL_SIZE: usize = 100;

    /// ホスト名 (GNU の `xgethostname`)。
    ///
    /// `gethostname` が切り詰めた可能性があれば (結果が `size - 2` バイト以上)、バッファを
    /// 広げて取り直す。`ENAMETOOLONG`・`EINVAL`・`ENOMEM` (macOS) も小さすぎるとみなす。
    pub fn get_hostname() -> io::Result<Vec<u8>> {
        let mut size = INITIAL_SIZE;
        loop {
            let mut buf = vec![0u8; size];
            // 終端の NUL を必ず残すため、1 バイト少なく渡す
            let size_1 = size - 1;
            // SAFETY: buf は size_1 + 1 バイトの書き込み可能な領域。
            let ret = unsafe { libc::gethostname(buf.as_mut_ptr().cast::<c_char>(), size_1) };
            if ret == 0 {
                let len = buf.iter().position(|&b| b == 0).unwrap_or(size_1);
                // 切り詰められていなければ (NUL の後ろに 1 バイト以上の余裕があれば) 確定
                if len + 1 < size_1 {
                    buf.truncate(len);
                    return Ok(buf);
                }
            } else {
                let err = io::Error::last_os_error();
                if !matches!(
                    err.raw_os_error(),
                    Some(libc::ENAMETOOLONG | libc::EINVAL | libc::ENOMEM)
                ) {
                    return Err(err);
                }
            }
            // xpalloc と同じく 1.5 倍に広げる
            size = size
                .checked_add(size / 2 + 1)
                .ok_or_else(|| io::Error::from_raw_os_error(libc::ENOMEM))?;
        }
    }

    /// ホスト名を設定する (`sethostname`)。
    pub fn set_hostname(name: &OsStr) -> io::Result<()> {
        let bytes = name.as_bytes();
        // Linux は size_t、macOS は int で長さを受け取る。int に収まらない長さは EINVAL
        // (コマンドライン引数の長さの上限があるため実際には起きない)
        #[cfg(target_vendor = "apple")]
        let len =
            c_int::try_from(bytes.len()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
        #[cfg(not(target_vendor = "apple"))]
        let len = bytes.len();
        // SAFETY: bytes は len バイトの読み取り可能な領域 (NUL 終端は不要)。
        let ret: c_int = unsafe { libc::sethostname(bytes.as_ptr().cast::<c_char>(), len) };
        if ret == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(windows)]
mod sys {
    use std::ffi::{OsStr, OsString};
    use std::io;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    use fsh_common::osstr;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_MORE_DATA};
    use windows_sys::Win32::System::SystemInformation::{
        ComputerNameDnsHostname, ComputerNamePhysicalDnsHostname, GetComputerNameExW,
        SetComputerNameExW,
    };

    /// ホスト名 (`GetComputerNameExW` の `ComputerNameDnsHostname`。ドメインを含まない DNS のホスト名)。
    ///
    /// UTF-8 にして返す (他のコマンドと同じく、表示は UTF-8)。
    pub fn get_hostname() -> io::Result<Vec<u8>> {
        let mut buf = vec![0u16; 256];
        loop {
            let mut len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
            // SAFETY: buf は len 要素の書き込み可能な領域。
            if unsafe { GetComputerNameExW(ComputerNameDnsHostname, buf.as_mut_ptr(), &mut len) }
                != 0
            {
                // 成功時の len は終端の NUL を含まない
                buf.truncate((len as usize).min(buf.len()));
                return Ok(osstr::to_bytes(&OsString::from_wide(&buf)).into_owned());
            }
            // SAFETY: 引数を取らない。
            let code = unsafe { GetLastError() };
            // 失敗時の len は終端の NUL を含む必要な大きさ
            if code != ERROR_MORE_DATA || len as usize <= buf.len() {
                return Err(io::Error::from_raw_os_error(code as i32));
            }
            buf.resize(len as usize, 0);
        }
    }

    /// ホスト名を設定する (`SetComputerNameExW` の `ComputerNamePhysicalDnsHostname`)。
    ///
    /// 管理者の権限が要り、反映されるのは再起動の後。
    pub fn set_hostname(name: &OsStr) -> io::Result<()> {
        let wide: Vec<u16> = name.encode_wide().chain(Some(0)).collect();
        // SAFETY: wide は NUL で終わる UTF-16 の文字列。
        if unsafe { SetComputerNameExW(ComputerNamePhysicalDnsHostname, wide.as_ptr()) } != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}
