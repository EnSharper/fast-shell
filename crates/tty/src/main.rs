//! `tty`: 標準入力につながった端末のファイル名を出力する (GNU coreutils 互換)。
//!
//! 終了コードは GNU と同じく、端末なら 0、端末でなければ 1、引数の誤りは 2、
//! 書き込みエラーは 3。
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

const PROG: &str = "tty";

/// 標準入力が端末でない。
const TTY_STDIN_NOTTY: i32 = 1;
/// 引数の誤り。
const TTY_FAILURE: i32 = 2;
/// 書き込みエラー。
const TTY_WRITE_ERROR: i32 = 3;

const HELP: &str = "\
Usage: tty [OPTION]...
Print the file name of the terminal connected to standard input.

  -s, --silent, --quiet   print nothing, only return an exit status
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
    // GNU の initialize_exit_failure: 標準エラーへの書き込みに失敗したときの終了コード
    fsh_common::closeout::set_exit_failure(TTY_WRITE_ERROR);
    // 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let parsed = args::parse(
        std::env::args_os().skip(1),
        posixly_correct,
        locale::ctype_is_utf8(),
    );
    let (out, status) = match parsed {
        Ok(Command::Help) => (HELP.as_bytes().to_vec(), 0),
        Ok(Command::Version) => (
            format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).into_bytes(),
            0,
        ),
        Ok(Command::Run { silent: true }) => {
            return if sys::stdin_is_terminal() {
                0
            } else {
                TTY_STDIN_NOTTY
            };
        }
        Ok(Command::Run { silent: false }) => match sys::stdin_terminal_name() {
            Some(mut name) => {
                name.push(b'\n');
                (name, 0)
            }
            None => (b"not a tty\n".to_vec(), TTY_STDIN_NOTTY),
        },
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return TTY_FAILURE;
        }
    };
    // GNU の close_stdout と同じく、書き込みに失敗したら終了コード 3
    match fsh_common::stdout_file().and_then(|mut f| f.write_all(&out)) {
        Ok(()) => status,
        // 読み手が先に終了した場合は静かに終了する (SIGPIPE が無視されている場合だけ起きる)
        Err(e) if is_broken_pipe(&e) => status,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            TTY_WRITE_ERROR
        }
    }
}

#[cfg(unix)]
mod sys {
    use std::ffi::CStr;

    /// 標準入力が端末か (`isatty`)。
    pub fn stdin_is_terminal() -> bool {
        // SAFETY: isatty は任意の fd 番号を受け付ける (無効なら 0 を返す)。
        unsafe { libc::isatty(libc::STDIN_FILENO) == 1 }
    }

    /// 標準入力につながった端末のファイル名 (`ttyname`)。端末でない・名前が分からなければ `None`。
    pub fn stdin_terminal_name() -> Option<Vec<u8>> {
        // SAFETY: ttyname は任意の fd 番号を受け付ける。戻り値は NULL か、静的な領域の
        // NUL で終わる文字列 (他のスレッドは ttyname を呼ばない)。
        let name = unsafe { libc::ttyname(libc::STDIN_FILENO) };
        if name.is_null() {
            return None;
        }
        // SAFETY: NULL でないので NUL で終わる文字列を指す。
        Some(unsafe { CStr::from_ptr(name) }.to_bytes().to_vec())
    }
}

#[cfg(windows)]
mod sys {
    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        FileNameInfo, GetFileInformationByHandleEx, GetFileType, FILE_NAME_INFO, FILE_TYPE_PIPE,
    };
    use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE};

    /// 標準入力の種類。
    enum Terminal {
        /// Windows のコンソール。
        Console,
        /// MSYS2・Cygwin (mintty 等) の擬似端末の番号。
        Pty(Vec<u8>),
    }

    pub fn stdin_is_terminal() -> bool {
        stdin_terminal().is_some()
    }

    /// 標準入力が端末なら、その名前 (コンソールは `CON`、MSYS2・Cygwin の擬似端末は
    /// `/dev/ptyN`)。
    pub fn stdin_terminal_name() -> Option<Vec<u8>> {
        Some(match stdin_terminal()? {
            Terminal::Console => b"CON".to_vec(),
            Terminal::Pty(number) => [b"/dev/pty".as_slice(), &number].concat(),
        })
    }

    fn stdin_terminal() -> Option<Terminal> {
        // SAFETY: GetStdHandle は引数の定数を受け取るだけ。
        let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut mode = 0;
        // SAFETY: handle は標準入力のハンドルで、mode は書き込み可能な u32。
        if unsafe { GetConsoleMode(handle, &mut mode) } != 0 {
            return Some(Terminal::Console);
        }
        msys_pty_number(handle).map(Terminal::Pty)
    }

    /// `handle` が MSYS2・Cygwin の擬似端末の名前付きパイプ
    /// (`\msys-<16 進数>-pty<N>-from-master` など) なら、その番号 `N`。
    fn msys_pty_number(handle: HANDLE) -> Option<Vec<u8>> {
        // SAFETY: handle は有効なハンドル。
        if unsafe { GetFileType(handle) } != FILE_TYPE_PIPE {
            return None;
        }
        // FILE_NAME_INFO (u32 の長さ + UTF-16 の名前) を u32 の境界にそろえて受け取る
        const WORDS: usize = 1 + 260;
        let mut buf = [0u32; WORDS];
        // SAFETY: buf は WORDS * 4 バイトの書き込み可能な領域で、FILE_NAME_INFO の境界にそろっている。
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle,
                FileNameInfo,
                buf.as_mut_ptr().cast(),
                (WORDS * 4) as u32,
            )
        };
        if ok == 0 {
            return None;
        }
        let info = buf.as_ptr().cast::<FILE_NAME_INFO>();
        // SAFETY: 成功したので info の FileNameLength は有効。
        let byte_len = unsafe { (*info).FileNameLength } as usize;
        let units = (byte_len / 2).min((WORDS - 1) * 2);
        // FileName は長さ 1 の配列として宣言されているため、参照を経ずに buf を指すポインタのまま扱う
        // SAFETY: info は buf を指し、FileName (先頭から 4 バイト目) から units 要素は buf の範囲に収まる。
        let name = unsafe {
            std::slice::from_raw_parts(std::ptr::addr_of!((*info).FileName).cast::<u16>(), units)
        };
        // 名前は ASCII だけを対象にする
        let name: Vec<u8> = name
            .iter()
            .map(|&u| u8::try_from(u).ok().filter(u8::is_ascii))
            .collect::<Option<_>>()?;
        super::parse_pty_pipe_name(&name).map(<[u8]>::to_vec)
    }
}

/// `\msys-…-ptyN-from-master` / `\cygwin-…-ptyN-to-master` などから `N` を取り出す。
#[cfg(any(windows, test))]
fn parse_pty_pipe_name(name: &[u8]) -> Option<&[u8]> {
    let rest = name
        .strip_prefix(b"\\msys-")
        .or_else(|| name.strip_prefix(b"\\cygwin-"))?;
    let pos = rest.windows(4).position(|w| w == b"-pty")?;
    let rest = &rest[pos + 4..];
    let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    let (number, tail) = rest.split_at(digits);
    (!number.is_empty() && (tail.starts_with(b"-from-master") || tail.starts_with(b"-to-master")))
        .then_some(number)
}

#[cfg(test)]
mod tests {
    use super::parse_pty_pipe_name;

    #[test]
    fn pty_pipe_name() {
        fn p(s: &str) -> Option<&[u8]> {
            parse_pty_pipe_name(s.as_bytes())
        }
        assert_eq!(
            p("\\msys-dd50a72ab4668b33-pty0-from-master"),
            Some(&b"0"[..])
        );
        assert_eq!(
            p("\\cygwin-e022582115c10879-pty12-to-master"),
            Some(&b"12"[..])
        );
        assert_eq!(p("\\msys-dd50a72ab4668b33-pty-from-master"), None);
        assert_eq!(p("\\msys-dd50a72ab4668b33-pty3-echoloop"), None);
        assert_eq!(p("\\other-pty0-from-master"), None);
    }
}
