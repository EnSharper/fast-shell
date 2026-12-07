//! `chroot`: ルートディレクトリを変えてコマンドを実行する (GNU coreutils 互換)。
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
#[cfg(unix)]
mod ids;

use std::ffi::OsString;
use std::io;

use args::{Command, Options};
use fsh_common::quote::{locale_quote_bytes, shell_quote_os, Style};
use fsh_common::{is_broken_pipe, locale, osstr};

const PROG: &str = "chroot";

/// chroot 自体のエラー (GNU の `EXIT_CANCELED`)。
const EXIT_CANCELED: i32 = 125;
/// コマンドが見つかったが実行できない (`EXIT_CANNOT_INVOKE`)。
const EXIT_CANNOT_INVOKE: i32 = 126;
/// コマンドが見つからない (`EXIT_ENOENT`)。
const EXIT_ENOENT: i32 = 127;

const HELP: &str = "\
Usage: chroot [OPTION] NEWROOT [COMMAND [ARG]...]
  or:  chroot OPTION
Run COMMAND with root directory set to NEWROOT.

      --groups=G_LIST        specify supplementary groups as g1,g2,..,gN
      --userspec=USER:GROUP  specify user and group (ID or name) to use
      --skip-chdir           do not change working directory to '/'
      --help        display this help and exit
      --version     output version information and exit

If no command is given, run '\"$SHELL\" -i' (default: '/bin/sh -i').

Exit status:
  125  if the chroot command itself fails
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
fn fail(msg: &[u8], err: &io::Error) -> i32 {
    diag::error_with(PROG, msg, err);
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
        Err(e) => return diag::usage_error(PROG, &e.0, EXIT_CANCELED),
    };
    let Some(newroot) = opts.operands.first() else {
        return diag::usage_error(PROG, "missing operand", EXIT_CANCELED);
    };
    let is_oldroot = sys::is_root(newroot);
    if !is_oldroot && opts.skip_chdir {
        let msg = format!(
            "option --skip-chdir only permitted if NEWROOT is old {}",
            shell_quote_os("/".as_ref(), Style::Always, utf8)
        );
        return diag::usage_error(PROG, &msg, EXIT_CANCELED);
    }
    sys::run(&opts, is_oldroot, utf8)
}

/// 実行するコマンド。COMMAND が無ければ `"$SHELL" -i` (`SHELL` が無ければ `/bin/sh -i`)。
#[cfg_attr(
    windows,
    expect(dead_code, reason = "Windows では chroot が必ず失敗するので使わない")
)]
fn command_line(opts: &Options) -> Vec<OsString> {
    if opts.operands.len() > 1 {
        return opts.operands[1..].to_vec();
    }
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| OsString::from("/bin/sh"));
    vec![shell, OsString::from("-i")]
}

/// コマンドを実行できなかったときのメッセージを表示し、終了コードを返す。
#[cfg_attr(
    windows,
    expect(dead_code, reason = "Windows では chroot が必ず失敗するので使わない")
)]
fn exec_failed(name: &OsString, err: &io::Error, utf8: bool) -> i32 {
    let status = if err.kind() == io::ErrorKind::NotFound {
        EXIT_ENOENT
    } else {
        EXIT_CANNOT_INVOKE
    };
    let msg = format!(
        "failed to run command {}",
        locale_quote_bytes(&osstr::to_bytes(name), utf8)
    );
    diag::error_with(PROG, msg.as_bytes(), err);
    status
}

/// `cannot change root directory to 'NEWROOT'` で終了する。
fn chroot_failed(newroot: &OsString, err: &io::Error, utf8: bool) -> i32 {
    let msg = format!(
        "cannot change root directory to {}",
        shell_quote_os(newroot, Style::Always, utf8)
    );
    fail(msg.as_bytes(), err)
}

/// 標準出力に `data` を書く。GNU の close_stdout と同じく、失敗したら終了コード 125。
fn write_stdout(data: &[u8]) -> i32 {
    // コマンドを実行しないので、他のコマンドと同じく SIGPIPE を無視して EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    match fsh_common::write_stdout(data) {
        Ok(()) => 0,
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => fail(b"write error", &e),
    }
}

#[cfg(unix)]
mod sys {
    //! Unix: GNU の chroot.c の main と同じ順に処理する。
    //!
    //! 1. NEWROOT が元の `/` でなければ、chroot の前にユーザーとグループを引いておく (chroot の中に
    //!    無い NSS のモジュールを読み込んでおくため。失敗は無視する)。
    //! 2. `chroot (NEWROOT)` し、`--skip-chdir` が無ければ `chdir ("/")`。
    //! 3. chroot の中でユーザーとグループを引き直す (失敗したら 1 の結果を使う)。
    //! 4. `setgroups` → `setgid` → `setuid` の順に変え、`execvp` でコマンドに置き換わる。

    use std::ffi::{c_char, CString, OsStr, OsString};
    use std::io;
    use std::os::unix::ffi::OsStrExt;

    use fsh_common::errno::{errno, set_errno};
    use fsh_common::quote::locale_quote_bytes;

    use crate::ids::{self, GroupsError, NO_ID};
    use crate::{
        chroot_failed, command_line, diag, exec_failed, fail, Options, EXIT_CANCELED, PROG,
    };

    /// NEWROOT が `/` と同じか (GNU の `is_root`。`canonicalize_file_name` の結果が `/` か)。
    /// bind mount した別の場所は `/` とみなさない。
    pub fn is_root(dir: &OsStr) -> bool {
        std::fs::canonicalize(dir).is_ok_and(|p| p.as_os_str() == "/")
    }

    /// `--groups` のエラーを表示する。
    fn report_groups_error(groups: &[u8], e: &GroupsError, utf8: bool) {
        match e {
            GroupsError::Invalid(tok, err) => {
                let msg = format!("invalid group {}", locale_quote_bytes(tok, utf8));
                if err.raw_os_error() == Some(0) {
                    diag::error(PROG, msg.as_bytes());
                } else {
                    diag::error_with(PROG, msg.as_bytes(), err);
                }
            }
            GroupsError::Empty => {
                let msg = format!("invalid group list {}", locale_quote_bytes(groups, utf8));
                diag::error(PROG, msg.as_bytes());
            }
        }
    }

    /// 0 でなければ `errno` の説明を付けて表示する (GNU の `error (status, errno, ...)` は
    /// `errno` が 0 なら説明を付けない)。
    fn error_errno(msg: &[u8], err: i32) {
        if err == 0 {
            diag::error(PROG, msg);
        } else {
            diag::error_with(PROG, msg, &io::Error::from_raw_os_error(err));
        }
    }

    pub fn run(opts: &Options, is_oldroot: bool, utf8: bool) -> i32 {
        let newroot = &opts.operands[0];
        let groups = opts.groups.as_deref();
        let mut uid = NO_ID;
        let mut gid = NO_ID;
        let mut username: Option<Vec<u8>> = None;
        // chroot の外で引いた補助グループ
        let mut out_gids: Vec<u32> = Vec::new();

        if !is_oldroot {
            if let Some(spec) = &opts.userspec {
                let _ = ids::parse_user_spec(spec, &mut uid, &mut gid);
            }
            if uid != NO_ID && (groups.is_none() || gid == NO_ID) {
                if let Some(pw) = ids::getpwuid(uid) {
                    if gid == NO_ID {
                        gid = pw.gid;
                    }
                    username = Some(pw.name);
                }
            }
            match groups {
                Some(g) if !g.is_empty() => {
                    if let Ok(gids) = ids::parse_additional_groups(g, None) {
                        out_gids = gids;
                    }
                }
                None if gid != NO_ID => {
                    if let Some(name) = &username {
                        if let Ok(gids) = ids::getgrouplist(name, gid) {
                            out_gids = gids;
                        }
                    }
                }
                _ => {}
            }
        }

        let Ok(root) = CString::new(newroot.as_bytes()) else {
            // NUL を含む引数は渡せない (C では NUL の手前までになる)
            return chroot_failed(newroot, &io::Error::from_raw_os_error(libc::ENOENT), utf8);
        };
        // SAFETY: root は NUL で終わる有効な文字列。
        if unsafe { libc::chroot(root.as_ptr()) } != 0 {
            return chroot_failed(newroot, &io::Error::last_os_error(), utf8);
        }
        // SAFETY: 引数は NUL で終わる有効な文字列。
        if !opts.skip_chdir && unsafe { libc::chdir(c"/".as_ptr()) } != 0 {
            return fail(
                b"cannot chdir to root directory",
                &io::Error::last_os_error(),
            );
        }

        let command = command_line(opts);

        if let Some(spec) = &opts.userspec {
            match ids::parse_user_spec(spec, &mut uid, &mut gid) {
                Ok(false) => {}
                Ok(true) => diag::error(PROG, b"warning: '.' should be ':'"),
                Err(msg) => {
                    diag::error(PROG, msg.as_bytes());
                    return EXIT_CANCELED;
                }
            }
        }

        if uid != NO_ID && (groups.is_none() || gid == NO_ID) {
            match ids::getpwuid(uid) {
                Some(pw) => {
                    if gid == NO_ID {
                        gid = pw.gid;
                    }
                    username = Some(pw.name);
                }
                None if gid == NO_ID => {
                    let err = errno();
                    let msg = format!("no group specified for unknown uid: {}", uid as i32);
                    error_errno(msg.as_bytes(), err);
                    return EXIT_CANCELED;
                }
                None => {}
            }
        }

        let mut gids = out_gids;
        match groups {
            Some(g) if !g.is_empty() => {
                let show = gids.is_empty();
                let mut report = |e: &GroupsError| report_groups_error(g, e, utf8);
                let reporter: Option<&mut dyn FnMut(&GroupsError)> =
                    if show { Some(&mut report) } else { None };
                match ids::parse_additional_groups(g, reporter) {
                    Ok(in_gids) => gids = in_gids,
                    // chroot の外で引けていれば、その結果を使う
                    Err(_) if !gids.is_empty() => {}
                    Err(_) => return EXIT_CANCELED,
                }
            }
            None if gid != NO_ID => {
                if let Some(name) = &username {
                    match ids::getgrouplist(name, gid) {
                        Ok(in_gids) if !in_gids.is_empty() => gids = in_gids,
                        // chroot の外で引けていれば、その結果を使う
                        _ if !gids.is_empty() => {}
                        Err(e) => return fail(b"failed to get supplemental groups", &e),
                        Ok(_) => {
                            error_errno(b"failed to get supplemental groups", errno());
                            return EXIT_CANCELED;
                        }
                    }
                }
            }
            _ => {}
        }

        if uid != NO_ID || groups.is_some() {
            // SAFETY: gids は gids.len() 要素の読み取り可能な配列 (空でもよい)。
            if unsafe { libc::setgroups(gids.len() as _, gids.as_ptr()) } != 0 {
                return fail(
                    b"failed to set supplemental groups",
                    &io::Error::last_os_error(),
                );
            }
        }
        // SAFETY: 引数は整数だけ。
        if gid != NO_ID && unsafe { libc::setgid(gid) } != 0 {
            return fail(b"failed to set group-ID", &io::Error::last_os_error());
        }
        // SAFETY: 引数は整数だけ。
        if uid != NO_ID && unsafe { libc::setuid(uid) } != 0 {
            return fail(b"failed to set user-ID", &io::Error::last_os_error());
        }

        let err = exec(&command);
        exec_failed(&command[0], &err, utf8)
    }

    /// `execvp` でコマンドに置き換わる。戻るのは失敗したときだけ。
    fn exec(command: &[OsString]) -> io::Error {
        // C の文字列なので、NUL を含む引数は NUL の手前までになる
        let args: Vec<CString> = command
            .iter()
            .map(|a| {
                let b = a.as_bytes();
                let b = b.split(|&c| c == 0).next().unwrap_or_default();
                CString::new(b).expect("NUL の手前まで切り詰めた")
            })
            .collect();
        let mut argv: Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
        argv.push(std::ptr::null());
        // 起動時に閉じていた標準入出力は、GNU と同じく閉じたままコマンドに渡す
        // SAFETY: chroot は fd 0〜2 を所有する値を作らず (書き込みは複製した fd に行う)、
        // この直後に exec する。
        unsafe { fsh_common::stdfds::reclose() };
        set_errno(0);
        // SAFETY: argv は NUL 終端の文字列へのポインタの、ヌルポインタで終わる配列で、
        // 呼び出しの間は `args` が保持する。
        unsafe { libc::execvp(argv[0], argv.as_ptr()) };
        io::Error::last_os_error()
    }
}

#[cfg(windows)]
mod sys {
    //! Windows: chroot に当たる機能が無いため、引数の解析と検査の後で必ず失敗する
    //! (`cannot change root directory to 'NEWROOT': Function not implemented`)。

    use std::ffi::OsStr;
    use std::io;

    use crate::{chroot_failed, Options};

    /// Windows のパスは `/` にならないので、常に偽 (`--skip-chdir` は常にエラー)。
    pub fn is_root(_dir: &OsStr) -> bool {
        false
    }

    pub fn run(opts: &Options, _is_oldroot: bool, utf8: bool) -> i32 {
        let err = io::Error::new(io::ErrorKind::Unsupported, "Function not implemented");
        chroot_failed(&opts.operands[0], &err, utf8)
    }
}
