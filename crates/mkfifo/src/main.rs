//! `mkfifo`: 名前付きパイプ (FIFO) を作る (GNU coreutils 互換)。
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
mod modechange;

use std::io::Write;

use args::Command;
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};

const PROG: &str = "mkfifo";

const HELP: &str = "\
Usage: mkfifo [OPTION]... NAME...
Create named pipes (FIFOs) with the given NAMEs.

Mandatory arguments to long options are mandatory for short options too.
  -m, --mode=MODE    set file permission bits to MODE, not a=rw - umask
  -Z                   set the SELinux security context to default type
      --context[=CTX]  like -Z, or if CTX is specified then set the SELinux
                         or SMACK security context to CTX
      --help        display this help and exit
      --version     output version information and exit

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// 既定のモード (`MODE_RW_UGO`。作成時に umask が掛かる)。
const MODE_RW_UGO: u32 = 0o666;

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
    let parsed = args::parse(std::env::args_os().skip(1), posixly_correct, |w| {
        fsh_common::report_error(PROG, w)
    });
    let out = match parsed {
        Ok(Command::Help) => HELP.as_bytes().to_vec(),
        Ok(Command::Version) => {
            format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).into_bytes()
        }
        Ok(Command::Run { mode, names }) => return make_fifos(mode.as_deref(), &names),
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

/// `names` の FIFO を順に作る。1 つでも失敗したら終了コード 1 (残りも作る)。
fn make_fifos(mode: Option<&std::ffi::OsStr>, names: &[std::ffi::OsString]) -> i32 {
    let mut new_mode = MODE_RW_UGO;
    if let Some(mode) = mode {
        let Some(change) = modechange::ModeChange::compile(&osstr::to_bytes(mode)) else {
            fsh_common::report_error(PROG, "invalid mode");
            return 1;
        };
        new_mode = change.adjust(new_mode, false, sys::umask());
        if new_mode & !modechange::S_IRWXUGO != 0 {
            fsh_common::report_error(PROG, "mode must specify only file permission bits");
            return 1;
        }
    }
    let utf8 = locale::ctype_is_utf8();
    let mut status = 0;
    for name in names {
        let quoted = || shell_quote_os(name, Style::Always, utf8);
        if let Err(e) = sys::mkfifo(name, new_mode) {
            fsh_common::report_error(
                PROG,
                format!("cannot create fifo {}: {}", quoted(), io_error_message(&e)),
            );
            status = 1;
        } else if mode.is_some() {
            // 作成時のモードには umask が掛かるため、指定されたモードに設定し直す
            if let Err(e) = sys::lchmod(name, new_mode) {
                fsh_common::report_error(
                    PROG,
                    format!(
                        "cannot set permissions of {}: {}",
                        quoted(),
                        io_error_message(&e)
                    ),
                );
                status = 1;
            }
        }
    }
    status
}

#[cfg(unix)]
mod sys {
    use std::ffi::{CString, OsStr};
    use std::io;
    use std::os::unix::ffi::OsStrExt;

    fn c_path(name: &OsStr) -> io::Result<CString> {
        CString::new(name.as_bytes()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
    }

    /// 現在の umask (GNU と同じく `umask (0)` で読んで戻す)。
    ///
    /// 読んでから戻すまでの間は umask が 0 になるため、他のスレッドがその間にファイルを作ると
    /// 権限が広くなる。スレッドを使わない前提で使うこと (mkfifo は単一スレッド)。
    pub fn umask() -> u32 {
        // SAFETY: umask は常に成功し、直前の値を返す。すぐに元の値へ戻す。
        let old = unsafe { libc::umask(0) };
        // SAFETY: 同上。
        unsafe { libc::umask(old) };
        old as u32
    }

    /// FIFO を作る (`mkfifo(3)`。モードには umask が掛かる)。
    pub fn mkfifo(name: &OsStr, mode: u32) -> io::Result<()> {
        let path = c_path(name)?;
        // SAFETY: path は NUL で終わる有効な文字列。mode は 0o777 以下なので mode_t に収まる。
        if unsafe { libc::mkfifo(path.as_ptr(), mode as libc::mode_t) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// シンボリックリンクを辿らずにモードを変える (gnulib の `lchmod`)。
    ///
    /// gnulib の lchmod.c と同じ順に試す (2 のシンボリックリンクの判定だけは glibc の `fchmodat` と
    /// 同じく記述子の stat。gnulib の `readlinkat (fd, "")` は新しいカーネルでは常に 3 へ進んでしまう)。
    /// 1. `fchmodat (AT_FDCWD, name, mode, AT_SYMLINK_NOFOLLOW)` (glibc 2.32 以降の Linux・macOS
    ///    ではこれで完結する。Linux ではシンボリックリンクなら EOPNOTSUPP)。
    /// 2. 1 が EOPNOTSUPP・ENOSYS なら、Linux では `O_PATH | O_NOFOLLOW` で開いた記述子の stat で
    ///    シンボリックリンクでないことを確かめてから `/proc/self/fd/N` を `chmod` する
    ///    (`/proc` が無ければ 3 へ)。
    /// 3. それも使えなければ、`readlink` でシンボリックリンクでないことを確かめてから `chmod` する
    ///    (間にすり替えられる競合が残るが、gnulib と同じ最後の手段)。
    pub fn lchmod(name: &OsStr, mode: u32) -> io::Result<()> {
        let path = c_path(name)?;
        let mode = mode as libc::mode_t;
        // SAFETY: path は NUL で終わる有効な文字列。
        let rc = unsafe {
            libc::fchmodat(
                libc::AT_FDCWD,
                path.as_ptr(),
                mode,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        // Linux では ENOTSUP と EOPNOTSUPP は同じ値、macOS では別の値
        let code = err.raw_os_error();
        if code != Some(libc::EOPNOTSUPP)
            && code != Some(libc::ENOTSUP)
            && code != Some(libc::ENOSYS)
        {
            return Err(err);
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if let Some(result) = chmod_via_proc(&path, mode) {
            return result;
        }
        let mut buf = [0u8; 1];
        // SAFETY: path は NUL で終わる有効な文字列で、buf は 1 バイトの書き込み可能な領域。
        if unsafe { libc::readlink(path.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) } >= 0 {
            return Err(io::Error::from_raw_os_error(libc::EOPNOTSUPP));
        }
        // SAFETY: path は NUL で終わる有効な文字列。
        if unsafe { libc::chmod(path.as_ptr(), mode) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// `O_PATH | O_NOFOLLOW` で開いた記述子の stat でシンボリックリンクでないと確かめてから、
    /// `/proc/self/fd/N` 経由で `chmod` する (gnulib の `lchmod` の `O_PATH` の経路。判定は glibc の
    /// `fchmodat` と同じく記述子の stat。std の `metadata` (statx・fstat64) を使う)。
    /// `/proc` が使えない (ENOENT) なら `None`。
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn chmod_via_proc(path: &CString, mode: libc::mode_t) -> Option<io::Result<()>> {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

        // SAFETY: path は NUL で終わる有効な文字列。
        let fd = unsafe {
            libc::open(
                path.as_ptr(),
                libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Some(Err(io::Error::last_os_error()));
        }
        // SAFETY: fd は直前に開いた有効な記述子で、ほかに所有者はいない (drop で閉じる)。
        let file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        // シンボリックリンクかどうかは記述子の stat で調べる (O_PATH の記述子への fstat は Linux 3.6
        // 以降。glibc の fchmodat と同じ方法。readlinkat (fd, "") は新しいカーネルでは
        // シンボリックリンクでなくても EINVAL ではなく ENOENT を返すため使わない)。
        // std の metadata は statx・fstat64 を使うため、32 ビットのターゲットでも i-node 番号等が
        // 32 ビットを超えるファイルシステムで EOVERFLOW にならない (libc::fstat は 32 ビット版になる)
        match file.metadata() {
            Ok(meta) if meta.file_type().is_symlink() => {
                // シンボリックリンク (Linux ではリンクの権限を変えられない)
                return Some(Err(io::Error::from_raw_os_error(libc::EOPNOTSUPP)));
            }
            Ok(_) => {}
            Err(e) => return Some(Err(e)),
        }
        let proc_path = CString::new(format!("/proc/self/fd/{}", file.as_raw_fd()))
            .expect("数字だけの文字列に NUL は含まれない");
        // SAFETY: proc_path は NUL で終わる有効な文字列。
        if unsafe { libc::chmod(proc_path.as_ptr(), mode) } == 0 {
            return Some(Ok(()));
        }
        let err = io::Error::last_os_error();
        // /proc が使えない
        if err.raw_os_error() == Some(libc::ENOENT) {
            None
        } else {
            Some(Err(err))
        }
    }
}

#[cfg(windows)]
mod sys {
    use std::ffi::OsStr;
    use std::io;

    /// Windows には umask が無い。
    pub fn umask() -> u32 {
        0
    }

    /// Windows には FIFO が無いため、常に失敗する (gnulib の mingw 用の `mkfifo` と同じく
    /// ENOSYS の文面)。
    pub fn mkfifo(_name: &OsStr, _mode: u32) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Function not implemented",
        ))
    }

    /// `mkfifo` が常に失敗するため呼ばれない。
    pub fn lchmod(_name: &OsStr, _mode: u32) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Function not implemented",
        ))
    }
}
