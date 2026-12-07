//! `hostid`: ホストの数値の識別子を 16 進数 8 桁で出力する (GNU coreutils 互換)。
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

const PROG: &str = "hostid";

const HELP: &str = "\
Usage: hostid [OPTION]
Print the numeric identifier (in hexadecimal) for the current host.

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
        Ok(Command::Run) => format!("{:08x}\n", sys::host_id()).into_bytes(),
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
    /// ホストの識別子 (`gethostid`)。
    ///
    /// POSIX は「32 ビットの識別子」とだけ定め、符号拡張するかは決めていないため、
    /// GNU と同じく下位 32 ビットだけを使う。
    pub fn host_id() -> u32 {
        // SAFETY: gethostid は引数を取らない。
        let id = unsafe { libc::gethostid() };
        // 下位 32 ビットだけを取り出す (c_long が 64 ビットでも符号拡張の分を捨てる)
        id as u32
    }
}

#[cfg(windows)]
mod sys {
    use std::ffi::OsString;
    use std::net::{SocketAddr, ToSocketAddrs};
    use std::os::windows::ffi::OsStringExt;

    use windows_sys::Win32::System::SystemInformation::{
        ComputerNameDnsHostname, GetComputerNameExW,
    };

    /// ホストの識別子。Windows には `gethostid` が無いため、glibc の `gethostid` で
    /// `/etc/hostid` が無い場合と同じく、ホスト名を名前解決した最初の IPv4 アドレスの
    /// 上位と下位の 16 ビットを入れ替えた値にする。ホスト名が取れない・解決できない場合は 0。
    pub fn host_id() -> u32 {
        host_address().map_or(0, |addr| addr.rotate_left(16))
    }

    /// ホスト名を名前解決した最初の IPv4 アドレス (`in_addr.s_addr` と同じくネットワークバイト順の
    /// バイト列をそのまま読んだ値)。
    fn host_address() -> Option<u32> {
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        // SAFETY: buf は len 要素の書き込み可能な領域。
        if unsafe { GetComputerNameExW(ComputerNameDnsHostname, buf.as_mut_ptr(), &mut len) } == 0 {
            return None;
        }
        // 成功時の len は終端の NUL を含まない
        let name = OsString::from_wide(&buf[..(len as usize).min(buf.len())]);
        let name = name.into_string().ok().filter(|n| !n.is_empty())?;
        (name.as_str(), 0)
            .to_socket_addrs()
            .ok()?
            .find_map(|addr| match addr {
                SocketAddr::V4(v4) => Some(u32::from_ne_bytes(v4.ip().octets())),
                SocketAddr::V6(_) => None,
            })
    }
}
