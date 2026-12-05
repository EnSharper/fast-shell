//! `yes`: 引数を空白で連結した行 (無ければ `y`) を繰り返し出力する (GNU coreutils 互換)。
//!
//! - 行を何回分も詰めた大きなバッファを 1 度だけ作り、それを繰り返し書き出す。
//! - Linux で出力先がパイプなら `vmsplice` でバッファのページをそのままパイプに渡し、
//!   カーネル内でのコピーも省く。バッファは書き換えず、終了まで解放もしない
//!   (パイプに入ったページは読み手が読むまでバッファと同じ内容を指すため)。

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

use std::fs::File;
use std::io::{self, Write};

use args::Command;
use fsh_common::{io_error_message, is_broken_pipe};

const PROG: &str = "yes";

const HELP: &str = "\
Usage: yes [STRING]...
  or:  yes OPTION
Repeatedly output a line with all specified STRING(s), or 'y'.

      --help        display this help and exit
      --version     output version information and exit

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// 出力バッファの目安の大きさ。行がこれより長ければ 1 行分だけにする。
const BUF_SIZE: usize = 128 * 1024;

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    run()
}

/// 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する。
fn ignore_sigpipe() {
    #[cfg(unix)]
    // SAFETY: SIGPIPE の処理を SIG_IGN (無視) にするだけで、ハンドラは登録しない。
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
}

/// コマンド本体。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    ignore_sigpipe();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let operands = match args::parse(std::env::args_os().skip(1), posixly_correct) {
        Ok(Command::Run(operands)) => operands,
        Ok(Command::Help) => return write_text(HELP),
        Ok(Command::Version) => {
            return write_text(&format!(
                "{PROG} (fast-shell) {}\n",
                env!("CARGO_PKG_VERSION")
            ))
        }
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    let line = make_line(&operands);
    // パイプに渡したページが書き換わらないよう、バッファは解放しない
    let buf: &'static [u8] = Vec::leak(fill_buffer(&line, BUF_SIZE));
    drop(line);

    let err = match fsh_common::stdout_file() {
        Ok(out) => output_forever(&out, buf),
        Err(e) => e,
    };
    if is_broken_pipe(&err) {
        return 0;
    }
    fsh_common::report_error(PROG, format!("standard output: {}", io_error_message(&err)));
    1
}

/// `--help` / `--version` の文面を出力する。
fn write_text(text: &str) -> i32 {
    match fsh_common::stdout_file().and_then(|mut f| f.write_all(text.as_bytes())) {
        Ok(()) => 0,
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

/// 引数を空白で連結し、改行を付けた 1 行。引数が無ければ `y`。
fn make_line(operands: &[std::ffi::OsString]) -> Vec<u8> {
    if operands.is_empty() {
        return b"y\n".to_vec();
    }
    let mut line = Vec::new();
    for operand in operands {
        line.extend_from_slice(&fsh_common::osstr::to_bytes(operand));
        line.push(b' ');
    }
    *line.last_mut().expect("引数が 1 つ以上ある") = b'\n';
    line
}

/// `line` を `size` バイト以下で入るだけ (少なくとも 1 回) 繰り返したバッファ。
fn fill_buffer(line: &[u8], size: usize) -> Vec<u8> {
    let copies = (size / line.len()).max(1);
    line.repeat(copies)
}

/// `buf` を書き込みエラーになるまで繰り返し出力し、そのエラーを返す。
fn output_forever(out: &File, buf: &'static [u8]) -> io::Error {
    #[cfg(target_os = "linux")]
    let start = match vmsplice_forever(out, buf) {
        Ok(offset) => offset,
        Err(e) => return e,
    };
    #[cfg(not(target_os = "linux"))]
    let start = 0;

    let mut out = out;
    if let Err(e) = out.write_all(&buf[start..]) {
        return e;
    }
    loop {
        if let Err(e) = out.write_all(buf) {
            return e;
        }
    }
}

/// 出力先がパイプなら `vmsplice` で `buf` を繰り返し渡す。
///
/// パイプに使えないなど、`EPIPE` 以外のエラーが起きたら、通常の書き込みで続きを出力するよう
/// 途中まで渡した位置 (`buf` 内のオフセット) を `Ok` で返す。`EPIPE` は `Err` で返す。
#[cfg(target_os = "linux")]
fn vmsplice_forever(out: &File, buf: &'static [u8]) -> io::Result<usize> {
    use std::os::fd::AsRawFd;

    let fd = out.as_raw_fd();
    let mut offset = 0;
    loop {
        let rest = &buf[offset..];
        let iov = libc::iovec {
            iov_base: rest.as_ptr().cast_mut().cast(),
            iov_len: rest.len(),
        };
        // SAFETY: iov は有効なメモリ (`buf` の残り) を指し、要素数は 1。フラグを付けないので
        // カーネルはページを書き換えない (読み手はページの内容を読むだけ)。
        // `buf` は 'static で、解放も書き換えもしないので、パイプに入ったページは
        // 読まれるまで同じ内容を保つ。
        let n = unsafe { libc::vmsplice(fd, &iov, 1, 0) };
        if n < 0 {
            let e = io::Error::last_os_error();
            match e.kind() {
                io::ErrorKind::Interrupted => continue,
                io::ErrorKind::BrokenPipe => return Err(e),
                // パイプでない (EBADF・EINVAL) 等: 通常の書き込みで続ける (エラーはそちらで報告する)
                _ => return Ok(offset),
            }
        }
        if n == 0 {
            // 起きないはずだが、空回りしないよう通常の書き込みに切り替える
            return Ok(offset);
        }
        // n は渡した長さ以下
        offset += n.unsigned_abs();
        if offset == buf.len() {
            offset = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn lines() {
        assert_eq!(make_line(&[]), b"y\n");
        assert_eq!(make_line(&[OsString::from("")]), b"\n");
        assert_eq!(
            make_line(&["a b".into(), "".into(), "c".into()]),
            b"a b  c\n"
        );
    }

    #[test]
    fn buffers() {
        assert_eq!(fill_buffer(b"y\n", 5), b"y\ny\n");
        assert_eq!(fill_buffer(b"abc\n", 3), b"abc\n");
        assert_eq!(fill_buffer(b"\n", 4), b"\n\n\n\n");
        assert_eq!(fill_buffer(b"y\n", BUF_SIZE).len(), BUF_SIZE);
    }
}
