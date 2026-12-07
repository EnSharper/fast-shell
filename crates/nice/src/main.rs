//! `nice`: 優先度 (nice 値) を変えてコマンドを実行する (GNU coreutils 互換)。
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
use fsh_common::quote::locale_quote_bytes;
use fsh_common::xstrtol::{xstrtoimax, Status};
use fsh_common::{is_broken_pipe, locale, osstr};

const PROG: &str = "nice";

/// nice 自体のエラー (GNU の `EXIT_CANCELED`)。
const EXIT_CANCELED: i32 = 125;
/// コマンドが見つかったが実行できない (`EXIT_CANNOT_INVOKE`)。
const EXIT_CANNOT_INVOKE: i32 = 126;
/// コマンドが見つからない (`EXIT_ENOENT`)。
const EXIT_ENOENT: i32 = 127;

/// nice 値の範囲を決める値 (GNU の `NZERO`)。nice 値は `-NZERO`〜`NZERO - 1`。
const NZERO: i64 = 20;
/// 調整値の既定値。
const DEFAULT_ADJUSTMENT: i32 = 10;

const HELP: &str = "\
Usage: nice [OPTION] [COMMAND [ARG]...]
Run COMMAND with an adjusted niceness, which affects process scheduling.
With no COMMAND, print the current niceness.  Niceness values range from
-20 (most favorable to the process) to 19 (least favorable to the process).

Mandatory arguments to long options are mandatory for short options too.
  -n, --adjustment=N   add integer N to the niceness (default 10)
      --help        display this help and exit
      --version     output version information and exit

NOTE: your shell may have its own version of nice, which usually supersedes
the version described here.  Please refer to your shell's documentation
for details about the options it supports.

Exit status:
  125  if the nice command itself fails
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

/// コマンド本体。終了コードを返す (コマンドを実行できたら戻らない)。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    // GNU は起動時に setlocale するため、引用符はロケールで決まる
    let utf8 = locale::ctype_is_utf8();
    let (adjustment, command) = match args::parse(std::env::args_os().skip(1).collect()) {
        Ok(Command::Run {
            adjustment,
            command,
        }) => (adjustment, command),
        Ok(Command::Help) => return write_stdout(HELP.as_bytes()),
        Ok(Command::Version) => {
            let v = format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION"));
            return write_stdout(v.as_bytes());
        }
        Err(e) => return diag::usage_error(PROG, &e.0, EXIT_CANCELED),
    };

    let given = adjustment.is_some();
    let adjustment = match adjustment {
        None => DEFAULT_ADJUSTMENT,
        Some(arg) => match parse_adjustment(&osstr::to_bytes(&arg)) {
            Some(n) => n,
            None => {
                let msg = format!(
                    "invalid adjustment {}",
                    locale_quote_bytes(&osstr::to_bytes(&arg), utf8)
                );
                diag::error(PROG, msg.as_bytes());
                return EXIT_CANCELED;
            }
        },
    };

    if command.is_empty() {
        if given {
            return diag::usage_error(
                PROG,
                "a command must be given with an adjustment",
                EXIT_CANCELED,
            );
        }
        return match sys::niceness() {
            Ok(n) => {
                // コマンドを実行しないので、他のコマンドと同じく SIGPIPE を無視して EPIPE で静かに終了する
                fsh_common::signal::ignore_sigpipe();
                write_stdout(format!("{n}\n").as_bytes())
            }
            Err(e) => {
                diag::error_with(PROG, b"cannot get niceness", &e);
                EXIT_CANCELED
            }
        };
    }

    let mut runner = sys::Runner::new();
    match runner.adjust(adjustment) {
        Ok(()) => {}
        Err(AdjustError::Get(e)) => {
            diag::error_with(PROG, b"cannot get niceness", &e);
            return EXIT_CANCELED;
        }
        Err(AdjustError::Set(e)) => {
            diag::error_with(PROG, b"cannot set niceness", &e);
            // 権限の不足 (EPERM・EACCES) なら警告だけで続ける。ただし GNU と同じく、
            // 警告を標準エラーに書けなかったら終了する
            if !sys::is_permission_error(&e) || diag::failed() {
                return EXIT_CANCELED;
            }
        }
    }
    exec_failed(&command, runner.exec(&command), utf8)
}

/// nice 値の変更の失敗。
enum AdjustError {
    /// 現在の nice 値を読めなかった (`cannot get niceness`。終了コード 125)。
    Get(std::io::Error),
    /// nice 値を変えられなかった (`cannot set niceness`。権限の不足なら警告だけ)。
    #[cfg_attr(
        windows,
        expect(
            dead_code,
            reason = "Windows では優先度クラスを子の起動時に指定するので失敗しない"
        )
    )]
    Set(std::io::Error),
}

/// 調整値を解析し、範囲 (`1 - 2 * NZERO`〜`2 * NZERO - 1`) に丸める。不正な値なら `None`。
///
/// GNU と同じく `xstrtol` (10 進、接尾辞なし) で解析し、あふれた値も丸める
/// (`setpriority`・`nice` が範囲外の値を丸めるのに倣う)。
fn parse_adjustment(arg: &[u8]) -> Option<i32> {
    let parsed = xstrtoimax(arg, Some(""));
    match parsed.status {
        Status::Ok | Status::Overflow => {
            let n = parsed.value.clamp(1 - 2 * NZERO, 2 * NZERO - 1);
            Some(i32::try_from(n).expect("丸めた値は i32 に収まる"))
        }
        _ => None,
    }
}

/// コマンドを実行できなかったときのメッセージを表示し、終了コードを返す。
fn exec_failed(command: &[OsString], err: std::io::Error, utf8: bool) -> i32 {
    let status = if err.kind() == std::io::ErrorKind::NotFound {
        EXIT_ENOENT
    } else {
        EXIT_CANNOT_INVOKE
    };
    let name = locale_quote_bytes(&osstr::to_bytes(&command[0]), utf8);
    diag::error_with(PROG, name.as_bytes(), &err);
    status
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
    //! Unix: GNU と同じく `getpriority` で現在の nice 値を読み、`setpriority` で調整した値に変えて、
    //! `execvp` でコマンドに置き換わる。
    //!
    //! GNU 9.4 は 3 引数の `setpriority` があれば (Linux・macOS など) `nice ()` を使わない
    //! (configure.ac の `HAVE_NICE` を定義しない)。glibc・Apple の libc の `nice ()` は `EACCES` を
    //! `EPERM` に変えるため、使うと警告の文面が GNU と変わる。

    use std::ffi::{c_char, CString, OsString};
    use std::io;
    use std::os::unix::ffi::OsStrExt;

    use crate::AdjustError;

    /// このスレッドの `errno` を 0 にする (`getpriority` は成功しても -1 を返しうるため)。
    fn clear_errno() {
        #[cfg(target_vendor = "apple")]
        // SAFETY: __error はこのスレッドの errno への有効なポインタを返す。
        unsafe {
            *libc::__error() = 0;
        }
        #[cfg(not(target_vendor = "apple"))]
        // SAFETY: __errno_location はこのスレッドの errno への有効なポインタを返す。
        unsafe {
            *libc::__errno_location() = 0;
        }
    }

    /// 現在の nice 値 (GNU の `GET_NICENESS ()`、`getpriority (PRIO_PROCESS, 0)`)。
    /// -1 を返して `errno` が 0 でなければ失敗 (-1 は正当な nice 値でもある)。
    pub fn niceness() -> io::Result<i32> {
        clear_errno();
        // SAFETY: 引数は整数だけで、メモリを扱わない。
        let r = unsafe { libc::getpriority(libc::PRIO_PROCESS as _, 0) };
        if r == -1 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(0) {
                return Err(err);
            }
        }
        Ok(r)
    }

    /// GNU で警告だけで続ける失敗 (`EACCES`・`EPERM`) か。
    pub fn is_permission_error(err: &io::Error) -> bool {
        matches!(err.raw_os_error(), Some(libc::EACCES | libc::EPERM))
    }

    pub struct Runner;

    impl Runner {
        pub fn new() -> Self {
            Runner
        }

        /// 自分の nice 値に `adjustment` を加える (範囲外の値はカーネルが丸める)。
        pub fn adjust(&mut self, adjustment: i32) -> Result<(), AdjustError> {
            let current = niceness().map_err(AdjustError::Get)?;
            // SAFETY: 引数は整数だけで、メモリを扱わない。
            let r = unsafe { libc::setpriority(libc::PRIO_PROCESS as _, 0, current + adjustment) };
            if r == 0 {
                Ok(())
            } else {
                Err(AdjustError::Set(io::Error::last_os_error()))
            }
        }

        /// `execvp` でコマンドに置き換わる。戻るのは失敗したときだけ。
        pub fn exec(self, command: &[OsString]) -> io::Error {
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
            // (exec に失敗した後のエラーメッセージも、GNU と同じく閉じた fd に書いて失敗する)
            // SAFETY: nice は fd 0〜2 を所有する値を作らず (書き込みは複製した fd に行う)、
            // この直後に exec する。
            unsafe { fsh_common::stdfds::reclose() };
            // SAFETY: argv は NUL 終端の文字列へのポインタの、ヌルポインタで終わる配列で、
            // 呼び出しの間は `args` が保持する。
            unsafe { libc::execvp(argv[0], argv.as_ptr()) };
            io::Error::last_os_error()
        }
    }
}

#[cfg(windows)]
mod sys {
    //! Windows: nice 値を優先度クラスに対応させ、コマンドをそのクラスの子プロセスとして起動する。
    //!
    //! | nice 値 | 優先度クラス |
    //! |---|---|
    //! | 15〜19 | `IDLE_PRIORITY_CLASS` (現在のクラスから読むと 19) |
    //! | 5〜14 | `BELOW_NORMAL_PRIORITY_CLASS` (10) |
    //! | -4〜4 | `NORMAL_PRIORITY_CLASS` (0) |
    //! | -9〜-5 | `ABOVE_NORMAL_PRIORITY_CLASS` (-5) |
    //! | -19〜-10 | `HIGH_PRIORITY_CLASS` (-10) |
    //! | -20 | `REALTIME_PRIORITY_CLASS` (-20。権限が無ければ Windows が HIGH にする) |

    use std::ffi::OsString;
    use std::io;
    use std::os::windows::process::CommandExt;

    use crate::AdjustError;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetPriorityClass, ABOVE_NORMAL_PRIORITY_CLASS,
        BELOW_NORMAL_PRIORITY_CLASS, HIGH_PRIORITY_CLASS, IDLE_PRIORITY_CLASS,
        NORMAL_PRIORITY_CLASS, REALTIME_PRIORITY_CLASS,
    };

    /// 現在の優先度クラスに対応する nice 値。
    pub fn niceness() -> io::Result<i32> {
        // SAFETY: GetCurrentProcess は閉じる必要の無い疑似ハンドルを返し、GetPriorityClass は
        // それを読むだけ。
        let class = unsafe { GetPriorityClass(GetCurrentProcess()) };
        Ok(match class {
            0 => return Err(io::Error::last_os_error()),
            IDLE_PRIORITY_CLASS => 19,
            BELOW_NORMAL_PRIORITY_CLASS => 10,
            ABOVE_NORMAL_PRIORITY_CLASS => -5,
            HIGH_PRIORITY_CLASS => -10,
            REALTIME_PRIORITY_CLASS => -20,
            _ => 0,
        })
    }

    /// nice 値に対応する優先度クラス。
    fn class_of(niceness: i32) -> u32 {
        match niceness {
            15.. => IDLE_PRIORITY_CLASS,
            5..=14 => BELOW_NORMAL_PRIORITY_CLASS,
            -4..=4 => NORMAL_PRIORITY_CLASS,
            -9..=-5 => ABOVE_NORMAL_PRIORITY_CLASS,
            -19..=-10 => HIGH_PRIORITY_CLASS,
            _ => REALTIME_PRIORITY_CLASS,
        }
    }

    pub fn is_permission_error(err: &io::Error) -> bool {
        err.kind() == io::ErrorKind::PermissionDenied
    }

    pub struct Runner {
        class: Option<u32>,
    }

    impl Runner {
        pub fn new() -> Self {
            Runner { class: None }
        }

        /// 子プロセスの優先度クラスを、現在の nice 値に `adjustment` を加えた値から決める。
        pub fn adjust(&mut self, adjustment: i32) -> Result<(), AdjustError> {
            let n = (niceness().map_err(AdjustError::Get)? + adjustment).clamp(-20, 19);
            self.class = Some(class_of(n));
            Ok(())
        }

        /// コマンドを子プロセスとして起動し、終了を待ってその終了コードで終了する。
        /// 戻るのは起動に失敗したときだけ。
        pub fn exec(self, command: &[OsString]) -> io::Error {
            let mut cmd = std::process::Command::new(&command[0]);
            cmd.args(&command[1..]);
            if let Some(class) = self.class {
                cmd.creation_flags(class);
            }
            let mut child = match cmd.spawn() {
                Ok(child) => child,
                Err(e) => return e,
            };
            // Ctrl+C はコマンドに任せ、nice 自身は無視して終了を待つ (無視する設定は子プロセスに
            // 引き継がれるため、起動の後で行う)
            fsh_common::signal::ignore_interrupts();
            let code = match child.wait() {
                Ok(status) => status.code().unwrap_or(1),
                Err(_) => super::EXIT_CANCELED,
            };
            std::process::exit(code)
        }
    }
}
