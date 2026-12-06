//! `env`: 環境を変更してコマンドを実行する (GNU coreutils 互換)。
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
mod signals;

use std::ffi::{OsStr, OsString};
use std::io::Write;

use args::{Command, Context, Options};
use fsh_common::quote::{locale_quote_bytes, shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, osstr};

const PROG: &str = "env";

/// env 自体のエラー (GNU の `EXIT_CANCELED`)。
const EXIT_CANCELED: i32 = 125;
/// コマンドが見つかったが実行できない (`EXIT_CANNOT_INVOKE`)。
const EXIT_CANNOT_INVOKE: i32 = 126;
/// コマンドが見つからない (`EXIT_ENOENT`)。
const EXIT_ENOENT: i32 = 127;

const HELP: &str = "\
Usage: env [OPTION]... [-] [NAME=VALUE]... [COMMAND [ARG]...]
Set each NAME to VALUE in the environment and run COMMAND.

Mandatory arguments to long options are mandatory for short options too.
  -i, --ignore-environment  start with an empty environment
  -0, --null           end each output line with NUL, not newline
  -u, --unset=NAME     remove variable from the environment
  -C, --chdir=DIR      change working directory to DIR
  -S, --split-string=S  process and split S into separate arguments;
                        used to pass multiple arguments on shebang lines
      --block-signal[=SIG]    block delivery of SIG signal(s) to COMMAND
      --default-signal[=SIG]  reset handling of SIG signal(s) to the default
      --ignore-signal[=SIG]   set handling of SIG signal(s) to do nothing
      --list-signal-handling  list non default signal handling to stderr
  -v, --debug          print verbose information for each processing step
      --help        display this help and exit
      --version     output version information and exit

A mere - implies -i.  If no COMMAND, print the resulting environment.

SIG may be a signal name like 'PIPE', or a signal number like '13'.
Without SIG, all known signals are included.  Multiple signals can be
comma-separated.  An empty SIG argument is a no-op.

Exit status:
  125  if the env command itself fails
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
    run()
}

/// env 自体のエラーで終了する前に表示するメッセージ (`env: ` の後ろ)。
struct Failure(Vec<u8>);

impl Failure {
    /// `MSG: <errno の説明>`。
    fn with_os_error(mut msg: Vec<u8>, err: &std::io::Error) -> Self {
        msg.extend_from_slice(b": ");
        msg.extend_from_slice(io_error_message(err).as_bytes());
        Failure(msg)
    }
}

/// `env: MSG` の後ろに `Try 'env --help' ...` を表示する使い方のエラー。
fn usage_error(lines: &[Vec<u8>]) -> i32 {
    for line in lines {
        fsh_common::report_error_bytes(PROG, line);
    }
    let _ = writeln!(
        std::io::stderr().lock(),
        "Try '{PROG} --help' for more information."
    );
    EXIT_CANCELED
}

/// 標準エラーへ書く (`-v` の出力。GNU の `devmsg` と同じく失敗は無視する)。
fn devmsg(enabled: bool, msg: &[u8]) {
    if enabled {
        let _ = std::io::stderr().lock().write_all(msg);
    }
}

/// コマンド本体。終了コードを返す (コマンドを実行できたら戻らない)。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    // GNU は起動時に setlocale するため、引用符は変更前の環境のロケールで決まる
    let utf8 = fsh_common::locale::ctype_is_utf8();
    let getenv = |name: &[u8]| {
        std::env::var_os(osstr::from_bytes(name)).map(|v| osstr::to_bytes(&v).into_owned())
    };
    let mut stderr = std::io::stderr();
    let mut ctx = Context {
        log: &mut stderr,
        utf8,
        getenv: &getenv,
    };
    let opts = match args::parse(std::env::args_os().skip(1), &mut ctx) {
        Ok(Command::Run(opts)) => opts,
        Ok(Command::Help) => return write_stdout(HELP.as_bytes()),
        Ok(Command::Version) => {
            let v = format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION"));
            return write_stdout(v.as_bytes());
        }
        Err(args::Error::Usage(lines)) => return usage_error(&lines),
        Err(args::Error::Fatal(msg)) => {
            fsh_common::report_error_bytes(PROG, &msg);
            return EXIT_CANCELED;
        }
    };
    match execute(opts, utf8) {
        Ok(status) => status,
        Err(Failure(msg)) => {
            fsh_common::report_error_bytes(PROG, &msg);
            EXIT_CANCELED
        }
    }
}

/// 環境を変更し、コマンドを実行する (無ければ環境を出力する)。
fn execute(opts: Options, utf8: bool) -> Result<i32, Failure> {
    let debug = opts.debug;
    let mut operands = opts.operands.into_iter().peekable();
    let mut ignore_environment = opts.ignore_environment;
    if operands.peek().is_some_and(|a| a == "-") {
        ignore_environment = true;
        operands.next();
    }

    let mut env = platform::Environment::new();
    if ignore_environment {
        devmsg(debug, b"cleaning environ\n");
        env.clear();
    } else {
        for name in &opts.unset {
            let bytes = osstr::to_bytes(name);
            devmsg(debug, &[&b"unset:    "[..], &bytes, b"\n"].concat());
            env.unset(name).map_err(|e| {
                let msg = format!("cannot unset {}", locale_quote_bytes(&bytes, utf8));
                Failure::with_os_error(msg.into_bytes(), &e)
            })?;
        }
    }

    while let Some(assignment) = operands.next_if(|a| osstr::to_bytes(a).contains(&b'=')) {
        let bytes = osstr::to_bytes(&assignment).into_owned();
        devmsg(debug, &[&b"setenv:   "[..], &bytes, b"\n"].concat());
        env.set(assignment).map_err(|e| {
            let name = bytes.split(|&b| b == b'=').next().unwrap_or_default();
            let msg = format!("cannot set {}", locale_quote_bytes(name, utf8));
            Failure::with_os_error(msg.into_bytes(), &e)
        })?;
    }

    let command: Vec<OsString> = operands.collect();
    if command.is_empty() {
        if let Some(_dir) = &opts.chdir {
            return Ok(usage_error(&[
                b"must specify command with --chdir (-C)".to_vec()
            ]));
        }
        return Ok(print_environment(&env, opts.null));
    }
    if opts.null {
        return Ok(usage_error(&[
            b"cannot specify --null (-0) with command".to_vec()
        ]));
    }

    platform::apply_signals(&opts.signals, debug)?;
    if opts.list_signal_handling {
        platform::list_signal_handling()?;
    }

    if let Some(dir) = &opts.chdir {
        let quoted = shell_quote_os(dir, Style::Always, utf8);
        devmsg(debug, format!("chdir:    {quoted}\n").as_bytes());
        std::env::set_current_dir(dir).map_err(|e| {
            Failure::with_os_error(
                format!("cannot change directory to {quoted}").into_bytes(),
                &e,
            )
        })?;
    }

    if debug {
        let mut msg = b"executing: ".to_vec();
        msg.extend_from_slice(&osstr::to_bytes(&command[0]));
        msg.push(b'\n');
        for (i, arg) in command.iter().enumerate() {
            let arg = locale_quote_bytes(&osstr::to_bytes(arg), utf8);
            msg.extend_from_slice(format!("   arg[{i}]= {arg}\n").as_bytes());
        }
        devmsg(true, &msg);
    }

    let err = match env.exec(&command) {
        Ok(status) => return Ok(status),
        Err(e) => e,
    };
    let status = if err.kind() == std::io::ErrorKind::NotFound {
        EXIT_ENOENT
    } else {
        EXIT_CANNOT_INVOKE
    };
    let name = osstr::to_bytes(&command[0]);
    let mut msg = locale_quote_bytes(&name, utf8).into_bytes();
    msg.extend_from_slice(b": ");
    msg.extend_from_slice(io_error_message(&err).as_bytes());
    fsh_common::report_error_bytes(PROG, &msg);
    if status == EXIT_ENOENT
        && name
            .iter()
            .any(|&b| matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'))
    {
        fsh_common::report_error(PROG, "use -[v]S to pass options in shebang lines");
    }
    Ok(status)
}

/// 環境の各要素を出力する。書き込みに失敗したら終了コード 125。
fn print_environment(env: &platform::Environment, null: bool) -> i32 {
    let end = if null { 0 } else { b'\n' };
    let mut out = Vec::new();
    env.for_each_entry(|entry| {
        out.extend_from_slice(entry);
        out.push(end);
    });
    // コマンドを実行しないので、他のコマンドと同じく SIGPIPE を無視して EPIPE で静かに終了する
    platform::ignore_sigpipe();
    write_stdout(&out)
}

/// 標準出力に `data` を書く。GNU の close_stdout と同じく、失敗したら終了コード 125。
fn write_stdout(data: &[u8]) -> i32 {
    match fsh_common::stdout_file().and_then(|mut f| f.write_all(data)) {
        Ok(()) => 0,
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            EXIT_CANCELED
        }
    }
}

/// 名前が `=` を含まないか空でないかの確認 (glibc の `unsetenv` の EINVAL)。
fn valid_name(name: &OsStr) -> bool {
    let bytes = osstr::to_bytes(name);
    !bytes.is_empty() && !bytes.contains(&b'=')
}

#[cfg(unix)]
mod platform {
    //! Unix: libc の環境 (`environ`) を直接変更し、`execvp` でコマンドに置き換わる。

    use std::ffi::{c_char, CStr, CString, OsStr, OsString};
    use std::io;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    use crate::signals::{sig2str, Mode, Signals, SIGNUM_BOUND};
    use crate::{devmsg, Failure};

    pub struct Environment;

    impl Environment {
        pub fn new() -> Self {
            Environment
        }

        /// 環境を空にする (GNU と同じく `environ` を空の配列に向ける)。
        pub fn clear(&mut self) {
            let empty: &'static mut [*mut c_char; 1] = Box::leak(Box::new([std::ptr::null_mut()]));
            // SAFETY: このプロセスは単一スレッドで、環境を読む他の処理と同時には動かない。
            // 指す配列はヌルポインタで終わり、解放されない (leak)。
            unsafe { set_environ(empty.as_mut_ptr()) };
        }

        /// `-u NAME` (`unsetenv`)。
        pub fn unset(&mut self, name: &OsStr) -> io::Result<()> {
            if !crate::valid_name(name) {
                return Err(io::Error::from_raw_os_error(libc::EINVAL));
            }
            let name = CString::new(name.as_bytes())
                .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
            // SAFETY: NUL 終端の文字列を渡す。単一スレッドで、環境を読む処理と同時には動かない。
            if unsafe { libc::unsetenv(name.as_ptr()) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        /// `NAME=VALUE` (`putenv`。同じ名前の要素があればその位置で置き換える)。
        pub fn set(&mut self, assignment: OsString) -> io::Result<()> {
            let s = CString::new(assignment.into_vec())
                .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
            // putenv は文字列をそのまま環境に入れるため、解放しない
            let ptr = s.into_raw();
            // SAFETY: NUL 終端の文字列で、プロセスの終了まで解放しない。単一スレッド。
            if unsafe { libc::putenv(ptr) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        /// 環境の各要素を、`=` の無いものも含めてそのまま順に `f` に渡す。
        pub fn for_each_entry(&self, mut f: impl FnMut(&[u8])) {
            let mut p = current_environ();
            if p.is_null() {
                return;
            }
            // SAFETY: `environ` は NUL 終端の文字列へのポインタの、ヌルポインタで終わる配列。
            // 読む間 (`f` は出力用のバッファに書くだけ) は環境を変更しない。
            unsafe {
                while !(*p).is_null() {
                    f(CStr::from_ptr(*p).to_bytes());
                    p = p.add(1);
                }
            }
        }

        /// `execvp` でコマンドに置き換わる。戻るのは失敗したときだけ。
        pub fn exec(self, command: &[OsString]) -> io::Result<i32> {
            let args: Vec<CString> = command
                .iter()
                .map(|a| {
                    CString::new(a.as_bytes())
                        .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
                })
                .collect::<io::Result<_>>()?;
            let mut argv: Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
            argv.push(std::ptr::null());
            // 起動時に閉じていた標準入出力は、GNU と同じく閉じたままコマンドに渡す
            // (exec に失敗した後のエラーメッセージも、GNU と同じく閉じた fd に書いて失われる)
            // SAFETY: env は fd 0〜2 を所有する値を作らず、この直後に exec する。
            unsafe { fsh_common::stdfds::reclose() };
            // SAFETY: argv は NUL 終端の文字列へのポインタの、ヌルポインタで終わる配列で、
            // 呼び出しの間は `args` が保持する。
            unsafe { libc::execvp(argv[0], argv.as_ptr()) };
            Err(io::Error::last_os_error())
        }
    }

    // libc の `environ`。`putenv` などが書き換えるため `static mut` として宣言し、
    // 参照を作らずに生ポインタ経由で読み書きする
    #[cfg(not(target_vendor = "apple"))]
    extern "C" {
        static mut environ: *mut *mut c_char;
    }

    #[cfg(not(target_vendor = "apple"))]
    fn current_environ() -> *const *const c_char {
        // SAFETY: libc が定義する `environ` の値を (参照を作らずに) 読むだけ。
        // このプロセスは単一スレッドなので、同時に書き換えられることはない。
        unsafe { (&raw const environ).read() }.cast_const().cast()
    }

    /// # Safety
    ///
    /// `env` はヌルポインタで終わる配列で、解放されないこと。他のスレッドが環境を使っていないこと。
    #[cfg(not(target_vendor = "apple"))]
    unsafe fn set_environ(env: *mut *mut c_char) {
        // SAFETY: 呼び出し側の約束による。参照を作らずに書き込む。
        unsafe { (&raw mut environ).write(env) };
    }

    #[cfg(target_vendor = "apple")]
    fn current_environ() -> *const *const c_char {
        // SAFETY: `_NSGetEnviron` は `environ` へのポインタを返す (ヌルにならない)。
        unsafe { (*libc::_NSGetEnviron()).cast_const().cast() }
    }

    /// # Safety
    ///
    /// `env` はヌルポインタで終わる配列で、解放されないこと。他のスレッドが環境を使っていないこと。
    #[cfg(target_vendor = "apple")]
    unsafe fn set_environ(env: *mut *mut c_char) {
        // SAFETY: `_NSGetEnviron` は `environ` へのポインタを返す。書き込みの条件は呼び出し側の約束による。
        unsafe { *libc::_NSGetEnviron() = env };
    }

    pub fn ignore_sigpipe() {
        // SAFETY: SIGPIPE の処理を SIG_IGN (無視) にするだけで、ハンドラは登録しない。
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        }
    }

    fn signal_name(signum: usize) -> String {
        sig2str(signum).unwrap_or_default()
    }

    /// シグナルの処理 (GNU の `reset_signal_handlers`) とマスク (`set_signal_proc_mask`) を変更する。
    pub fn apply_signals(signals: &Signals, debug: bool) -> Result<(), Failure> {
        for (signum, &mode) in signals.modes.iter().enumerate().skip(1) {
            if mode == Mode::Unchanged {
                continue;
            }
            let ignore_errors = matches!(mode, Mode::DefaultNoErr | Mode::IgnoreNoErr);
            let set_default = matches!(mode, Mode::Default | Mode::DefaultNoErr);
            let sig = signum as libc::c_int;
            // SAFETY: sigaction は全ビットが 0 でも有効な値。
            let mut act: libc::sigaction = unsafe { std::mem::zeroed() };
            // SAFETY: 現在の処理を `act` に読むだけ。
            let mut failed = unsafe { libc::sigaction(sig, std::ptr::null(), &mut act) } != 0;
            if failed && !ignore_errors {
                let msg = format!("failed to get signal action for signal {signum}");
                return Err(Failure::with_os_error(
                    msg.into_bytes(),
                    &io::Error::last_os_error(),
                ));
            }
            if !failed {
                act.sa_sigaction = if set_default {
                    libc::SIG_DFL
                } else {
                    libc::SIG_IGN
                };
                // SAFETY: SIG_DFL か SIG_IGN にするだけで、ハンドラは登録しない。
                failed = unsafe { libc::sigaction(sig, &act, std::ptr::null_mut()) } != 0;
                if failed && !ignore_errors {
                    let msg = format!("failed to set signal action for signal {signum}");
                    return Err(Failure::with_os_error(
                        msg.into_bytes(),
                        &io::Error::last_os_error(),
                    ));
                }
            }
            if debug {
                let msg = format!(
                    "Reset signal {} ({signum}) to {}{}\n",
                    signal_name(signum),
                    if set_default { "DEFAULT" } else { "IGNORE" },
                    if failed { " (failure ignored)" } else { "" }
                );
                devmsg(true, msg.as_bytes());
            }
        }
        if !signals.mask_changed {
            return Ok(());
        }
        let mut set = current_mask()?;
        for signum in 1..=SIGNUM_BOUND {
            let sig = signum as libc::c_int;
            let act = if signals.block.contains(signum) {
                // SAFETY: `set` は初期化済みの sigset_t。
                unsafe { libc::sigaddset(&mut set, sig) };
                "BLOCK"
            } else if signals.unblock.contains(signum) {
                // SAFETY: 同上。
                unsafe { libc::sigdelset(&mut set, sig) };
                "UNBLOCK"
            } else {
                continue;
            };
            if debug {
                let msg = format!(
                    "signal {} ({signum}) mask set to {act}\n",
                    signal_name(signum)
                );
                devmsg(true, msg.as_bytes());
            }
        }
        // SAFETY: 初期化済みの sigset_t をマスクに設定する。
        if unsafe { libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut()) } != 0 {
            let e = io::Error::last_os_error();
            return Err(Failure::with_os_error(
                b"failed to set signal process mask".to_vec(),
                &e,
            ));
        }
        Ok(())
    }

    fn current_mask() -> Result<libc::sigset_t, Failure> {
        // SAFETY: sigset_t は全ビットが 0 でも有効な値 (sigemptyset で初期化する)。
        let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };
        // SAFETY: 初期化してから現在のマスクを読むだけ。
        let failed = unsafe {
            libc::sigemptyset(&mut set);
            libc::sigprocmask(0, std::ptr::null(), &mut set)
        } != 0;
        if failed {
            let e = io::Error::last_os_error();
            return Err(Failure::with_os_error(
                b"failed to get signal process mask".to_vec(),
                &e,
            ));
        }
        Ok(set)
    }

    /// 無視またはブロックされているシグナルを標準エラーに表示する (GNU の `list_signal_handling`)。
    pub fn list_signal_handling() -> Result<(), Failure> {
        let set = current_mask()?;
        let mut out = String::new();
        for signum in 1..=SIGNUM_BOUND {
            let sig = signum as libc::c_int;
            // SAFETY: sigaction は全ビットが 0 でも有効な値。
            let mut act: libc::sigaction = unsafe { std::mem::zeroed() };
            // SAFETY: 現在の処理を読むだけ。
            if unsafe { libc::sigaction(sig, std::ptr::null(), &mut act) } != 0 {
                continue;
            }
            let ignored = if act.sa_sigaction == libc::SIG_IGN {
                "IGNORE"
            } else {
                ""
            };
            // SAFETY: `set` は初期化済みの sigset_t。
            let blocked = if unsafe { libc::sigismember(&set, sig) } == 1 {
                "BLOCK"
            } else {
                ""
            };
            if ignored.is_empty() && blocked.is_empty() {
                continue;
            }
            let connect = if !ignored.is_empty() && !blocked.is_empty() {
                ","
            } else {
                ""
            };
            out.push_str(&format!(
                "{:<10} ({signum:>2}): {blocked}{connect}{ignored}\n",
                signal_name(signum)
            ));
        }
        devmsg(true, out.as_bytes());
        Ok(())
    }
}

#[cfg(windows)]
mod platform {
    //! Windows: 環境を自分で持ち、コマンドを子プロセスとして起動して終了コードを引き継ぐ。
    //! シグナルの指定は解釈するだけで何もしない。

    use std::ffi::{OsStr, OsString};
    use std::io;

    use fsh_common::osstr;

    use crate::signals::Signals;
    use crate::Failure;

    pub struct Environment {
        vars: Vec<(OsString, OsString)>,
    }

    /// 変数名の比較 (Windows の規則どおり大文字・小文字を区別しない)。
    fn same_name(a: &OsStr, b: &OsStr) -> bool {
        a.to_string_lossy().to_uppercase() == b.to_string_lossy().to_uppercase()
    }

    fn einval() -> io::Error {
        io::Error::new(io::ErrorKind::InvalidInput, "Invalid argument")
    }

    impl Environment {
        pub fn new() -> Self {
            Environment {
                vars: std::env::vars_os().collect(),
            }
        }

        pub fn clear(&mut self) {
            self.vars.clear();
        }

        pub fn unset(&mut self, name: &OsStr) -> io::Result<()> {
            if !crate::valid_name(name) {
                return Err(einval());
            }
            self.vars.retain(|(k, _)| !same_name(k, name));
            Ok(())
        }

        pub fn set(&mut self, assignment: OsString) -> io::Result<()> {
            let bytes = osstr::to_bytes(&assignment);
            let eq = bytes.iter().position(|&b| b == b'=').unwrap_or(bytes.len());
            if eq == 0 {
                return Err(einval());
            }
            let name = osstr::from_bytes(&bytes[..eq]);
            let value = osstr::from_bytes(bytes.get(eq + 1..).unwrap_or_default());
            match self.vars.iter_mut().find(|(k, _)| same_name(k, &name)) {
                Some(entry) => entry.1 = value,
                None => self.vars.push((name, value)),
            }
            Ok(())
        }

        pub fn for_each_entry(&self, mut f: impl FnMut(&[u8])) {
            for (k, v) in &self.vars {
                let mut entry = osstr::to_bytes(k).into_owned();
                entry.push(b'=');
                entry.extend_from_slice(&osstr::to_bytes(v));
                f(&entry);
            }
        }

        /// コマンドを子プロセスとして起動し、終了を待って終了コードを返す。
        pub fn exec(self, command: &[OsString]) -> io::Result<i32> {
            let mut child = std::process::Command::new(&command[0])
                .args(&command[1..])
                .env_clear()
                .envs(self.vars)
                .spawn()?;
            // Ctrl+C はコマンドに任せ、env 自身は無視して終了を待つ (Unix で exec したときと同じく、
            // 終了コードはコマンドのものになる)。無視する設定は子プロセスに引き継がれるため、起動の後で行う
            // SAFETY: ハンドラに NULL を渡すと、呼び出したプロセスが Ctrl+C を無視するようになる。
            unsafe {
                windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 1);
            }
            let status = child.wait()?;
            Ok(status.code().unwrap_or(1))
        }
    }

    pub fn ignore_sigpipe() {}

    pub fn apply_signals(_signals: &Signals, _debug: bool) -> Result<(), Failure> {
        Ok(())
    }

    pub fn list_signal_handling() -> Result<(), Failure> {
        Ok(())
    }
}
