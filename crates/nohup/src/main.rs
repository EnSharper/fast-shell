//! `nohup`: ハングアップ (SIGHUP) を無視してコマンドを実行する (GNU coreutils 互換)。
//!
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

use args::Command;
use fsh_common::quote::{shell_quote, Style};
use fsh_common::{is_broken_pipe, locale, osstr};

const PROG: &str = "nohup";

/// nohup 自体のエラー (GNU の `EXIT_CANCELED`)。
const EXIT_CANCELED: i32 = 125;
/// `POSIXLY_CORRECT` のときの nohup 自体のエラー (GNU の `POSIX_NOHUP_FAILURE`)。
const POSIX_NOHUP_FAILURE: i32 = 127;
/// コマンドが見つかったが実行できない (`EXIT_CANNOT_INVOKE`)。
const EXIT_CANNOT_INVOKE: i32 = 126;
/// コマンドが見つからない (`EXIT_ENOENT`)。
const EXIT_ENOENT: i32 = 127;

/// 出力を追記するファイル。
const NOHUP_OUT: &[u8] = b"nohup.out";

const HELP: &str = "\
Usage: nohup COMMAND [ARG]...
  or:  nohup OPTION
Run COMMAND, ignoring hangup signals.

      --help        display this help and exit
      --version     output version information and exit

If standard input is a terminal, redirect it from an unreadable file.
If standard output is a terminal, append output to 'nohup.out' if possible,
'$HOME/nohup.out' otherwise.
If standard error is a terminal, redirect it to standard output.
To save output to FILE, use 'nohup COMMAND > FILE'.

NOTE: your shell may have its own version of nohup, which usually supersedes
the version described here.  Please refer to your shell's documentation
for details about the options it supports.

Exit status:
  125  if the nohup command itself fails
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
    let failure = internal_failure();
    let status = run(failure);
    // GNU の close_stdout と同じく、標準エラーへの書き込みに失敗していたら nohup 自体のエラー
    if diag::failed() {
        failure
    } else {
        status
    }
}

/// nohup 自体のエラーの終了コード (GNU の `exit_internal_failure`)。
///
/// POSIX は nohup 自体のエラーを 127 と定めている。GNU は他のコマンドに揃えて 125 とし、
/// `POSIXLY_CORRECT` のときだけ 127 にする。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn internal_failure() -> i32 {
    if std::env::var_os("POSIXLY_CORRECT").is_some() {
        POSIX_NOHUP_FAILURE
    } else {
        EXIT_CANCELED
    }
}

/// コマンド本体。`failure` は nohup 自体のエラーの終了コード。
/// 終了コードを返す (コマンドを実行できたら戻らない)。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run(failure: i32) -> i32 {
    let command = match args::parse(std::env::args_os().skip(1)) {
        Ok(Command::Run(command)) => command,
        Ok(Command::Help) => return write_stdout(HELP.as_bytes(), failure),
        Ok(Command::Version) => {
            let v = format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION"));
            return write_stdout(v.as_bytes(), failure);
        }
        Err(e) => return diag::usage_error(PROG, &e.0, failure),
    };
    if command.is_empty() {
        return diag::usage_error(PROG, "missing operand", failure);
    }
    // GNU は起動時に setlocale するため、引用符はロケールで決まる
    let utf8 = locale::ctype_is_utf8();
    sys::run(&command, failure, utf8)
}

/// `name` を常に引用符で囲んで表示する形にする (GNU の `quoteaf`)。
fn quoteaf(name: &[u8], utf8: bool) -> String {
    shell_quote(name, Style::Always, utf8)
}

/// 出力先を移したことを知らせるメッセージ。
fn appending_message(ignoring_input: bool, file: &[u8], utf8: bool) -> String {
    let what = if ignoring_input {
        "ignoring input and appending output to"
    } else {
        "appending output to"
    };
    format!("{what} {}", quoteaf(file, utf8))
}

/// コマンドを実行できなかったときの終了コード。
fn exec_status(err: &std::io::Error) -> i32 {
    if err.kind() == std::io::ErrorKind::NotFound {
        EXIT_ENOENT
    } else {
        EXIT_CANNOT_INVOKE
    }
}

/// `failed to run command 'CMD'` (後ろに errno の説明が付く)。
fn run_failed_message(command: &OsString, utf8: bool) -> String {
    format!(
        "failed to run command {}",
        quoteaf(&osstr::to_bytes(command), utf8)
    )
}

/// `$HOME/nohup.out` のファイル名を作る (gnulib の `file_name_concat (home, "nohup.out")`)。
///
/// `home` の最後の要素の後ろの `/` は 1 つにまとめる (`/home/u//` → `/home/u/nohup.out`)。
/// `home` が空なら `nohup.out`、`/` なら `/nohup.out`。
fn home_file(home: &[u8]) -> Vec<u8> {
    // last_component: 先頭の `/` を飛ばし、最後の要素の先頭を探す
    let mut base = home.iter().take_while(|&&b| b == b'/').count();
    let mut after_slash = false;
    for (i, &b) in home.iter().enumerate().skip(base) {
        if b == b'/' {
            after_slash = true;
        } else if after_slash {
            base = i;
            after_slash = false;
        }
    }
    // base_len: 最後の要素の末尾の `/` を除いた長さ (1 文字は残す)
    let mut len = home.len() - base;
    while len > 1 && home[base + len - 1] == b'/' {
        len -= 1;
    }
    let dir_len = base + len;
    let mut path = home[..dir_len].to_vec();
    if len > 0 && home[dir_len - 1] != b'/' {
        path.push(b'/');
    }
    path.extend_from_slice(NOHUP_OUT);
    path
}

/// 標準出力に `data` を書く。GNU の close_stdout と同じく、失敗したら `failure`。
fn write_stdout(data: &[u8], failure: i32) -> i32 {
    // コマンドを実行しないので、他のコマンドと同じく SIGPIPE を無視して EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    match fsh_common::write_stdout(data) {
        Ok(()) => 0,
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            diag::error_with(PROG, b"write error", &e);
            failure
        }
    }
}

#[cfg(unix)]
mod sys {
    //! Unix: GNU と同じく標準入出力を付け替え、SIGHUP を無視して `execvp` でコマンドに置き換わる。

    use std::ffi::{c_char, c_int, CString, OsString};
    use std::io;
    use std::os::unix::ffi::OsStrExt;

    use crate::{appending_message, diag, exec_status, home_file, run_failed_message, PROG};

    fn isatty(fd: c_int) -> bool {
        // SAFETY: fd の状態を調べるだけ。
        unsafe { libc::isatty(fd) == 1 }
    }

    fn c_path(path: &[u8]) -> io::Result<CString> {
        CString::new(path).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
    }

    /// `path` を開く (`open (path, flags, mode)`)。
    fn open(path: &[u8], flags: c_int, mode: libc::mode_t) -> io::Result<c_int> {
        let path = c_path(path)?;
        // SAFETY: NUL 終端の文字列を渡す。開いた fd は呼び出し側が管理する。
        let fd = unsafe { libc::open(path.as_ptr(), flags, libc::c_uint::from(mode)) };
        if fd < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(fd)
        }
    }

    /// `path` を開いて fd `desired` に付け替える (gnulib の `fd_reopen`)。
    fn fd_reopen(
        desired: c_int,
        path: &[u8],
        flags: c_int,
        mode: libc::mode_t,
    ) -> io::Result<c_int> {
        let fd = open(path, flags, mode)?;
        if fd == desired {
            return Ok(fd);
        }
        // SAFETY: `fd` はここで開いた fd で、他の誰も所有していない。`desired` (0〜2) は
        // nohup が所有する値を作っていない標準入出力の fd。
        let r = unsafe { libc::dup2(fd, desired) };
        let err = io::Error::last_os_error();
        // SAFETY: 同上 (`fd` を閉じるのはここだけ)。
        unsafe { libc::close(fd) };
        if r < 0 {
            Err(err)
        } else {
            Ok(r)
        }
    }

    pub fn run(command: &[OsString], failure: i32, utf8: bool) -> i32 {
        let ignoring_input = isatty(libc::STDIN_FILENO);
        let redirecting_stdout = isatty(libc::STDOUT_FILENO);
        // GNU は isatty の EBADF で判断する。起動時に閉じていた fd は stdfds が `/dev/null` で
        // 埋めているので、その記録で判断する
        let stdout_is_closed = !redirecting_stdout && fsh_common::stdfds::was_closed(1);
        let redirecting_stderr = isatty(libc::STDERR_FILENO);

        // 標準入力が端末なら `/dev/null` に替える。読むとエラーになるよう、書き込み専用で開く
        if ignoring_input {
            if let Err(e) = fd_reopen(libc::STDIN_FILENO, b"/dev/null", libc::O_WRONLY, 0) {
                diag::error_with(PROG, b"failed to render standard input unusable", &e);
                return failure;
            }
            if !redirecting_stdout && !redirecting_stderr {
                diag::error(PROG, b"ignoring input");
            }
        }

        // 標準出力が端末なら nohup.out (だめなら $HOME/nohup.out) に追記する。標準エラーが端末で
        // 標準出力が閉じていれば、何も付け替えずに開くだけ (後で標準エラーをそこに向ける)
        let mut out_fd = libc::STDOUT_FILENO;
        if redirecting_stdout || (redirecting_stderr && stdout_is_closed) {
            let flags = libc::O_CREAT | libc::O_WRONLY | libc::O_APPEND;
            let mode: libc::mode_t = libc::S_IRUSR | libc::S_IWUSR;
            let open_out = |path: &[u8]| {
                if redirecting_stdout {
                    fd_reopen(libc::STDOUT_FILENO, path, flags, mode)
                } else {
                    open(path, flags, mode)
                }
            };
            // umask に関わらずモードを 0600 にする
            // SAFETY: プロセスの umask を変えるだけ。
            let saved_umask = unsafe { libc::umask(!mode & 0o777) };
            let mut file = crate::NOHUP_OUT.to_vec();
            match open_out(&file) {
                Ok(fd) => out_fd = fd,
                Err(e) => {
                    let home = std::env::var_os("HOME").map(|h| home_file(h.as_bytes()));
                    let opened = home.as_ref().map(|h| open_out(h));
                    match opened {
                        Some(Ok(fd)) => {
                            out_fd = fd;
                            file = home.unwrap_or_default();
                        }
                        _ => {
                            let mut msg = b"failed to open ".to_vec();
                            msg.extend_from_slice(crate::quoteaf(&file, utf8).as_bytes());
                            diag::error_with(PROG, &msg, &e);
                            if let (Some(home), Some(Err(e2))) = (home, opened) {
                                let mut msg = b"failed to open ".to_vec();
                                msg.extend_from_slice(crate::quoteaf(&home, utf8).as_bytes());
                                diag::error_with(PROG, &msg, &e2);
                            }
                            return failure;
                        }
                    }
                }
            }
            // SAFETY: 元の umask に戻すだけ。
            unsafe { libc::umask(saved_umask) };
            diag::error(
                PROG,
                appending_message(ignoring_input, &file, utf8).as_bytes(),
            );
        }

        // 標準エラーが端末なら標準出力に向ける
        let mut saved_stderr = libc::STDERR_FILENO;
        if redirecting_stderr {
            // exec に失敗したときのメッセージを元の標準エラーに書けるよう、複製を残す
            // (失敗しても構わない。その場合はメッセージを表示しないだけ)
            // SAFETY: fd を複製するだけ (exec で閉じる)。
            saved_stderr = unsafe { libc::fcntl(libc::STDERR_FILENO, libc::F_DUPFD_CLOEXEC, 3) };
            if !redirecting_stdout {
                let msg: &[u8] = if ignoring_input {
                    b"ignoring input and redirecting stderr to stdout"
                } else {
                    b"redirecting stderr to stdout"
                };
                diag::error(PROG, msg);
            }
            // SAFETY: `out_fd` は標準出力か上で開いた fd。fd 2 を付け替えるだけ。
            if unsafe { libc::dup2(out_fd, libc::STDERR_FILENO) } < 0 {
                let e = io::Error::last_os_error();
                diag::error_with(PROG, b"failed to redirect standard error", &e);
                return failure;
            }
            if stdout_is_closed {
                // SAFETY: 上で開いた fd (標準入出力ではない) を閉じる。
                unsafe { libc::close(out_fd) };
            }
        }

        // GNU と同じく、ここまでのメッセージを標準エラーに書けなかったら終了する
        if diag::failed() {
            return failure;
        }

        // SAFETY: SIGHUP の処理を SIG_IGN (無視) にするだけで、ハンドラは登録しない。
        unsafe { libc::signal(libc::SIGHUP, libc::SIG_IGN) };
        let err = exec(command);
        let status = exec_status(&err);
        // 元の標準エラーに戻せた場合だけメッセージを表示する (GNU と同じ)
        // SAFETY: fd 2 を付け替えるだけ。`saved_stderr` が無効なら失敗して何もしない。
        if unsafe { libc::dup2(saved_stderr, libc::STDERR_FILENO) } == libc::STDERR_FILENO {
            diag::error_with(PROG, run_failed_message(&command[0], utf8).as_bytes(), &err);
        }
        status
    }

    /// `execvp` でコマンドに置き換わる。戻るのは失敗したときだけ。
    fn exec(command: &[OsString]) -> io::Error {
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
        // 起動時に閉じていた標準入出力は、GNU と同じく閉じたままコマンドに渡す (付け替えるのは
        // 端末だった fd だけなので、閉じ直す fd は stdfds が埋めた `/dev/null` のまま)
        // SAFETY: nohup は fd 0〜2 を所有する値を作らず (書き込みは複製した fd に行う)、
        // この直後に exec する。
        unsafe { fsh_common::stdfds::reclose() };
        // SAFETY: argv は NUL 終端の文字列へのポインタの、ヌルポインタで終わる配列で、
        // 呼び出しの間は `args` が保持する。
        unsafe { libc::execvp(argv[0], argv.as_ptr()) };
        io::Error::last_os_error()
    }
}

#[cfg(windows)]
mod sys {
    //! Windows: 標準入出力の付け替えは Unix と同じ規則で行い (端末はコンソール)、コマンドは
    //! 自分のコンソールを持たない子プロセス (`CREATE_NO_WINDOW`。見えないコンソールを新しく持つ) として
    //! 起動し、終了を待ってその終了コードを返す。
    //!
    //! - コンソールを閉じたとき・ログオフ・シャットダウン (SIGHUP に当たる) は、nohup は終了するが、
    //!   子は別のコンソールにいるので終了しない。
    //! - Ctrl+C・Ctrl+Break は子に届かないため、nohup が受けたら子を止めてから終了する
    //!   (Unix で SIGINT がフォアグラウンドのコマンドに届くのに合わせる)。
    //! - 孫のコンソールプログラムは子の見えないコンソールを受け継ぐので、新しいウィンドウは出ない。

    use std::ffi::OsString;
    use std::fs::{File, OpenOptions};
    use std::io::{self, IsTerminal};
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    use std::sync::atomic::{AtomicPtr, Ordering};

    use fsh_common::osstr;
    use windows_sys::core::BOOL;
    use windows_sys::Win32::System::Console::{
        SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT,
    };
    use windows_sys::Win32::System::Threading::{TerminateProcess, CREATE_NO_WINDOW};

    use crate::{appending_message, diag, exec_status, home_file, run_failed_message, PROG};

    /// Ctrl+C で止める子プロセスのハンドル (起動するまではヌル)。
    static CHILD: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

    /// Ctrl+C で終了したプロセスの終了コード (`STATUS_CONTROL_C_EXIT`)。
    const STATUS_CONTROL_C_EXIT: u32 = 0xC000_013A;

    /// コンソールの制御イベントの処理。Ctrl+C・Ctrl+Break なら子を止める。どのイベントでも
    /// 既定の処理 (nohup 自身の終了) に任せる。
    unsafe extern "system" fn on_ctrl(ctrl: u32) -> BOOL {
        if ctrl == CTRL_C_EVENT || ctrl == CTRL_BREAK_EVENT {
            let child = CHILD.load(Ordering::Acquire);
            if !child.is_null() {
                // SAFETY: `child` は `Child` が保持している (wait の間は閉じない) プロセスのハンドル。
                unsafe { TerminateProcess(child, STATUS_CONTROL_C_EXIT) };
            }
        }
        0
    }

    fn open_out(path: &[u8]) -> io::Result<File> {
        OpenOptions::new()
            .append(true)
            .create(true)
            .open(osstr::from_bytes(path))
    }

    pub fn run(command: &[OsString], failure: i32, utf8: bool) -> i32 {
        let ignoring_input = fsh_common::stdin_file().is_ok_and(|f| f.is_terminal());
        let redirecting_stdout = fsh_common::stdout_file().is_ok_and(|f| f.is_terminal());
        let redirecting_stderr = io::stderr().is_terminal();

        let mut cmd = std::process::Command::new(&command[0]);
        cmd.args(&command[1..]).creation_flags(CREATE_NO_WINDOW);
        if ignoring_input {
            // GNU と同じく、読むとエラーになるよう書き込み専用で開く
            match OpenOptions::new().write(true).open("NUL") {
                Ok(f) => {
                    cmd.stdin(Stdio::from(f));
                }
                Err(e) => {
                    diag::error_with(PROG, b"failed to render standard input unusable", &e);
                    return failure;
                }
            }
            if !redirecting_stdout && !redirecting_stderr {
                diag::error(PROG, b"ignoring input");
            }
        }

        let mut out: Option<File> = None;
        if redirecting_stdout {
            let mut file = crate::NOHUP_OUT.to_vec();
            let opened = match open_out(&file) {
                Ok(f) => f,
                Err(e) => {
                    // GNU と同じく HOME だけを見る (USERPROFILE は見ない)
                    let home = std::env::var_os("HOME").map(|h| home_file(&osstr::to_bytes(&h)));
                    match home.as_ref().map(|h| open_out(h)) {
                        Some(Ok(f)) => {
                            file = home.unwrap_or_default();
                            f
                        }
                        opened => {
                            let mut msg = b"failed to open ".to_vec();
                            msg.extend_from_slice(crate::quoteaf(&file, utf8).as_bytes());
                            diag::error_with(PROG, &msg, &e);
                            if let (Some(home), Some(Err(e2))) = (home, opened) {
                                let mut msg = b"failed to open ".to_vec();
                                msg.extend_from_slice(crate::quoteaf(&home, utf8).as_bytes());
                                diag::error_with(PROG, &msg, &e2);
                            }
                            return failure;
                        }
                    }
                }
            };
            diag::error(
                PROG,
                appending_message(ignoring_input, &file, utf8).as_bytes(),
            );
            out = Some(opened);
        }

        if redirecting_stderr {
            if !redirecting_stdout {
                let msg: &[u8] = if ignoring_input {
                    b"ignoring input and redirecting stderr to stdout"
                } else {
                    b"redirecting stderr to stdout"
                };
                diag::error(PROG, msg);
            }
            let target = match &out {
                Some(f) => f.try_clone(),
                None => fsh_common::stdout_file(),
            };
            match target {
                Ok(f) => {
                    cmd.stderr(f);
                }
                Err(e) => {
                    diag::error_with(PROG, b"failed to redirect standard error", &e);
                    return failure;
                }
            }
        }
        if let Some(f) = out {
            cmd.stdout(f);
        }

        if diag::failed() {
            return failure;
        }

        // 起動の前に登録する (起動の直後に Ctrl+C が来ても子を止められるように。CHILD がヌルの間は
        // 何もせず、既定の処理で nohup が終了する)
        // SAFETY: 登録する関数は static のハンドルを読んで TerminateProcess を呼ぶだけ。
        unsafe { SetConsoleCtrlHandler(Some(on_ctrl), 1) };
        match cmd.spawn() {
            Ok(mut child) => {
                CHILD.store(child.as_raw_handle(), Ordering::Release);
                let code = match child.wait() {
                    Ok(status) => status.code().unwrap_or(1),
                    Err(_) => failure,
                };
                std::process::exit(code)
            }
            Err(e) => {
                diag::error_with(PROG, run_failed_message(&command[0], utf8).as_bytes(), &e);
                exec_status(&e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_file_like_gnulib() {
        let f = |h: &str| String::from_utf8(home_file(h.as_bytes())).unwrap();
        assert_eq!(f("/home/u"), "/home/u/nohup.out");
        assert_eq!(f("/home/u/"), "/home/u/nohup.out");
        assert_eq!(f("/home/u//"), "/home/u/nohup.out");
        assert_eq!(f("a//b//"), "a//b/nohup.out");
        assert_eq!(f("/"), "/nohup.out");
        assert_eq!(f("//"), "//nohup.out");
        assert_eq!(f(""), "nohup.out");
        assert_eq!(f("x"), "x/nohup.out");
    }
}
