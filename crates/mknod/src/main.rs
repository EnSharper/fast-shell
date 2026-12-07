//! `mknod`: ブロック・キャラクタ特殊ファイルや FIFO を作る (GNU coreutils 互換)。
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

use std::ffi::{OsStr, OsString};
use std::io::Write;

use args::Command;
use fsh_common::filemode::{S_IFBLK, S_IFCHR, S_IRWXUGO};
use fsh_common::modechange::ModeChange;
use fsh_common::quote::{locale_quote_bytes, shell_quote_os, Style};
use fsh_common::xstrtol::{xstrtoumax_base, Status};
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr, perm};

const PROG: &str = "mknod";

const HELP: &str = "\
Usage: mknod [OPTION]... NAME TYPE [MAJOR MINOR]
Create the special file NAME of the given TYPE.

Mandatory arguments to long options are mandatory for short options too.
  -m, --mode=MODE    set file permission bits to MODE, not a=rw - umask
  -Z                   set the SELinux security context to default type
      --context[=CTX]  like -Z, or if CTX is specified then set the SELinux
                         or SMACK security context to CTX
      --help        display this help and exit
      --version     output version information and exit

Both MAJOR and MINOR must be specified when TYPE is b, c, or u, and they
must be omitted when TYPE is p.  If MAJOR or MINOR begins with 0x or 0X,
it is interpreted as hexadecimal; otherwise, if it begins with 0, as octal;
otherwise, as decimal.  TYPE may be:

  b      create a block (buffered) special file
  c, u   create a character (unbuffered) special file
  p      create a FIFO

NOTE: your shell may have its own version of mknod, which usually supersedes
the version described here.  Please refer to your shell's documentation
for details about the options it supports.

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
        Ok(Command::Run { mode, operands }) => return make_node(mode.as_deref(), &operands),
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

/// GNU と同じ順に、モードの検査・オペランドの数の検査・作成・モードの再設定を行う。
fn make_node(mode: Option<&OsStr>, operands: &[OsString]) -> i32 {
    let mut new_mode = MODE_RW_UGO;
    if let Some(mode) = mode {
        let Some(change) = ModeChange::compile(&osstr::to_bytes(mode)) else {
            fsh_common::report_error(PROG, "invalid mode");
            return 1;
        };
        new_mode = change.adjust(new_mode, false, perm::umask());
        if new_mode & !S_IRWXUGO != 0 {
            fsh_common::report_error(PROG, "mode must specify only file permission bits");
            return 1;
        }
    }
    let utf8 = locale::ctype_is_utf8();
    if let Err(e) = args::check_operands(operands, utf8) {
        fsh_common::getopt::report_usage_error(PROG, &e);
        return 1;
    }
    let name = &operands[0];
    let type_arg = osstr::to_bytes(&operands[1]);
    // GNU と同じく先頭の 1 文字だけを見る (`character` のような覚えやすい書き方を許すため)
    let created = match type_arg.first() {
        Some(&t @ (b'b' | b'c' | b'u')) => {
            let node_type = if t == b'b' { S_IFBLK } else { S_IFCHR };
            let Some(device) = parse_device(&operands[2], &operands[3], utf8) else {
                return 1;
            };
            sys::mknod(name, new_mode | node_type, device)
        }
        Some(b'p') => sys::mkfifo(name, new_mode),
        _ => {
            let e = fsh_common::getopt::UsageError(format!(
                "invalid device type {}",
                locale_quote_bytes(&type_arg, utf8)
            ));
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    if let Err(e) = created {
        fsh_common::report_error(
            PROG,
            format!(
                "{}: {}",
                shell_quote_os(name, Style::IfNeeded, utf8),
                io_error_message(&e)
            ),
        );
        return 1;
    }
    // 作成時のモードには umask が掛かるため、指定されたモードに設定し直す
    if mode.is_some() {
        if let Err(e) = sys::lchmod(name, new_mode) {
            fsh_common::report_error(
                PROG,
                format!(
                    "cannot set permissions of {}: {}",
                    shell_quote_os(name, Style::Always, utf8),
                    io_error_message(&e)
                ),
            );
            return 1;
        }
    }
    0
}

/// MAJOR・MINOR を解析してデバイス番号にする。不正ならエラーを表示して `None`。
///
/// GNU と同じく `xstrtoumax (s, NULL, 0, &n, "")` で解析し (`0x` で始まれば 16 進数、`0` で
/// 始まれば 8 進数。前の空白は許し、`-` と後ろの文字は許さない)、`major_t`・`minor_t`
/// (`unsigned int`) に収まらなければ不正とする。
fn parse_device(major: &OsStr, minor: &OsStr, utf8: bool) -> Option<sys::Dev> {
    let parse = |s: &OsStr, what: &str| {
        let bytes = osstr::to_bytes(s);
        let r = xstrtoumax_base(&bytes, 0, Some(""));
        match u32::try_from(r.value) {
            Ok(n) if r.status == Status::Ok => Some(n),
            _ => {
                fsh_common::report_error(
                    PROG,
                    format!(
                        "invalid {what} device number {}",
                        locale_quote_bytes(&bytes, utf8)
                    ),
                );
                None
            }
        }
    };
    let i_major = parse(major, "major")?;
    let i_minor = parse(minor, "minor")?;
    let device = sys::makedev(i_major, i_minor);
    if device.is_none() {
        // GNU は引用せずにそのまま (`%s %s`) 表示する
        let mut msg = b"invalid device ".to_vec();
        msg.extend_from_slice(&osstr::to_bytes(major));
        msg.push(b' ');
        msg.extend_from_slice(&osstr::to_bytes(minor));
        fsh_common::report_error_bytes(PROG, &msg);
    }
    device
}

#[cfg(unix)]
mod sys {
    use std::ffi::{CString, OsStr};
    use std::io;
    use std::os::unix::ffi::OsStrExt;

    pub use fsh_common::perm::lchmod;

    /// デバイス番号 (`dev_t`)。
    pub type Dev = libc::dev_t;

    /// `makedev (major, minor)`。結果が `NODEV` (`(dev_t) -1`) なら `None` (GNU の
    /// `invalid device`)。
    ///
    /// Linux (glibc) は major・minor をそれぞれ 32 ビットのまま 64 ビットの `dev_t` に詰めるため、
    /// `NODEV` になるのは両方が `0xffffffff` の場合だけ (カーネルが受け付けない範囲は
    /// `mknod` が `EINVAL` で失敗する)。
    #[cfg(target_os = "linux")]
    pub fn makedev(major: u32, minor: u32) -> Option<Dev> {
        let dev = libc::makedev(major, minor);
        (dev != Dev::MAX).then_some(dev)
    }

    /// `makedev (major, minor)`。結果が `NODEV` (`(dev_t) -1`) なら `None` (GNU の
    /// `invalid device`)。
    ///
    /// macOS の `makedev` は `(major << 24) | minor` を `unsigned int` で計算して 32 ビットの
    /// `dev_t` にする (major の上位 24 ビットは捨てられ、minor の上位 8 ビットは major のビットに重なる)。
    /// GNU と同じ計算をする。
    #[cfg(not(target_os = "linux"))]
    pub fn makedev(major: u32, minor: u32) -> Option<Dev> {
        // C の makedev と同じく 32 ビットのまま符号付きの dev_t にする
        let dev = ((major << 24) | minor) as Dev;
        (dev != -1).then_some(dev)
    }

    fn c_path(name: &OsStr) -> io::Result<CString> {
        CString::new(name.as_bytes()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
    }

    /// 特殊ファイルを作る (`mknod(2)`。モードには umask が掛かる)。
    pub fn mknod(name: &OsStr, mode: u32, dev: Dev) -> io::Result<()> {
        let path = c_path(name)?;
        // mode は S_IFBLK・S_IFCHR と 0o777 以下の権限だけなので mode_t に収まる
        let mode = mode as libc::mode_t;
        // SAFETY: path は NUL で終わる有効な文字列。
        if unsafe { libc::mknod(path.as_ptr(), mode, dev) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// FIFO を作る (`mkfifo(3)`。モードには umask が掛かる)。
    pub fn mkfifo(name: &OsStr, mode: u32) -> io::Result<()> {
        let path = c_path(name)?;
        let mode = mode as libc::mode_t;
        // SAFETY: path は NUL で終わる有効な文字列。
        if unsafe { libc::mkfifo(path.as_ptr(), mode) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(windows)]
mod sys {
    use std::ffi::OsStr;
    use std::io;

    /// デバイス番号。Windows では使わない。
    pub type Dev = ();

    /// Windows には特殊ファイルが無いため、範囲の検査だけをして常に成功する。
    pub fn makedev(_major: u32, _minor: u32) -> Option<Dev> {
        Some(())
    }

    fn unsupported() -> io::Error {
        io::Error::new(io::ErrorKind::Unsupported, "Function not implemented")
    }

    /// Windows には特殊ファイルが無いため、常に失敗する (`ENOSYS` の文面)。
    pub fn mknod(_name: &OsStr, _mode: u32, _dev: Dev) -> io::Result<()> {
        Err(unsupported())
    }

    /// Windows には FIFO が無いため、常に失敗する (gnulib の mingw 用の `mkfifo` と同じく
    /// `ENOSYS` の文面)。
    pub fn mkfifo(_name: &OsStr, _mode: u32) -> io::Result<()> {
        Err(unsupported())
    }

    /// 作成が常に失敗するため呼ばれない。
    pub fn lchmod(_name: &OsStr, _mode: u32) -> io::Result<()> {
        Err(unsupported())
    }
}
