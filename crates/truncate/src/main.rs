//! `truncate`: ファイルの大きさを縮める・伸ばす (GNU coreutils 互換)。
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
mod sys;

use std::ffi::OsStr;
use std::fs::File;

use args::{ArgError, Command, Options, RelMode};
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale};

const PROG: &str = "truncate";

const HELP: &str = "\
Usage: truncate OPTION... FILE...
Shrink or extend the size of each FILE to the specified size

A FILE argument that does not exist is created.

If a FILE is larger than the specified size, the extra data is lost.
If a FILE is shorter, it is extended and the sparse extended part (hole)
reads as zero bytes.

Mandatory arguments to long options are mandatory for short options too.
  -c, --no-create        do not create any files
  -o, --io-blocks        treat SIZE as number of IO blocks instead of bytes
  -r, --reference=RFILE  base size on RFILE
  -s, --size=SIZE        set or adjust the file size by SIZE bytes
      --help        display this help and exit
      --version     output version information and exit

The SIZE argument is an integer and optional unit (example: 10K is 10*1024).
Units are K,M,G,T,P,E,Z,Y,R,Q (powers of 1024) or KB,MB,... (powers of 1000).
Binary prefixes can be used, too: KiB=K, MiB=M, and so on.

SIZE may also be prefixed by one of the following modifying characters:
'+' extend by, '-' reduce by, '<' at most, '>' at least,
'/' round down to multiple of, '%' round up to multiple of.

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
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let text = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(Command::Run(opts)) => return truncate_all(&opts, utf8),
        Ok(Command::Help) => HELP.to_owned(),
        Ok(Command::Version) => format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")),
        Err(ArgError::Usage(msg)) => {
            fsh_common::getopt::report_usage_error(PROG, &fsh_common::getopt::UsageError(msg));
            return 1;
        }
        Err(ArgError::Fatal(msg)) => {
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };
    fsh_common::signal::ignore_sigpipe();
    // GNU の close_stdout と同じく、書き込みに失敗したら終了コード 1
    match fsh_common::write_stdout(text.as_bytes()) {
        Ok(()) => 0,
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

/// エラーメッセージ用にファイル名を引用する (gnulib の `quoteaf`)。
fn quote(name: &OsStr, utf8: bool) -> String {
    shell_quote_os(name, Style::Always, utf8)
}

/// `-r` のファイルの大きさを得る。失敗したらエラーメッセージを返す。
fn reference_size(name: &OsStr, utf8: bool) -> Result<i64, String> {
    let meta = std::fs::metadata(name).map_err(|e| {
        format!(
            "cannot stat {}: {}",
            quote(name, utf8),
            io_error_message(&e)
        )
    })?;
    if sys::usable_size(&meta) {
        let size = sys::st_size(&meta);
        // GNU は負の大きさを `cannot get the size of` で拒む (errno は意味を持たないので付けない)
        if size < 0 {
            return Err(format!("cannot get the size of {}", quote(name, utf8)));
        }
        return Ok(size);
    }
    // 通常ファイル以外は、開いて末尾の位置を得る
    File::open(name)
        .and_then(|f| fsh_common::seek_end(&f))
        .map_err(|e| {
            format!(
                "cannot get the size of {}: {}",
                quote(name, utf8),
                io_error_message(&e)
            )
        })
}

/// すべてのファイルの大きさを変える。終了コードを返す。
fn truncate_all(opts: &Options, utf8: bool) -> i32 {
    let (size, rsize) = match &opts.reference {
        Some(name) => match reference_size(name, utf8) {
            Ok(n) => match opts.size {
                Some(size) => (size, n),
                None => (n, -1),
            },
            Err(msg) => {
                fsh_common::report_error(PROG, msg);
                return 1;
            }
        },
        // 引数の解析で -s か -r のどちらかがあることを確かめている
        None => (opts.size.unwrap_or(0), -1),
    };
    let mut errors = false;
    for name in &opts.files {
        let file = match sys::open(name, opts.no_create) {
            Ok(f) => f,
            // 'truncate -s0 -c no-such-file' はエラーにしない
            Err(e) if opts.no_create && e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                fsh_common::report_error(
                    PROG,
                    format!(
                        "cannot open {} for writing: {}",
                        quote(name, utf8),
                        io_error_message(&e)
                    ),
                );
                errors = true;
                continue;
            }
        };
        if let Err(msg) = truncate_file(&file, name, size, rsize, opts, utf8) {
            fsh_common::report_error(PROG, msg);
            errors = true;
        }
        if let Err(e) = sys::close(file) {
            fsh_common::report_error(
                PROG,
                format!(
                    "failed to close {}: {}",
                    quote(name, utf8),
                    io_error_message(&e)
                ),
            );
            errors = true;
        }
    }
    i32::from(errors)
}

/// GNU の `do_ftruncate`: 開いた `file` の大きさを変える。失敗したらエラーメッセージを返す。
///
/// `rsize` は `-r` のファイルの大きさ (`-r` が無ければ負)。
fn truncate_file(
    file: &File,
    name: &OsStr,
    ssize: i64,
    rsize: i64,
    opts: &Options,
    utf8: bool,
) -> Result<(), String> {
    let mode = opts.rel_mode;
    let meta = if opts.block_mode || (mode != RelMode::Abs && rsize < 0) {
        Some(file.metadata().map_err(|e| {
            format!(
                "cannot fstat {}: {}",
                quote(name, utf8),
                io_error_message(&e)
            )
        })?)
    } else {
        None
    };
    let mut ssize = ssize;
    if let (true, Some(meta)) = (opts.block_mode, &meta) {
        let blksize = sys::blksize(meta);
        ssize = ssize.checked_mul(blksize).ok_or_else(|| {
            format!(
                "overflow in {ssize} * {blksize} byte blocks for file {}",
                quote(name, utf8)
            )
        })?;
    }
    let nsize = match (mode, &meta) {
        (RelMode::Abs, _) => ssize,
        (_, meta) => {
            let fsize = if rsize >= 0 {
                rsize
            } else {
                match meta {
                    Some(meta) if sys::usable_size(meta) => {
                        let n = sys::st_size(meta);
                        if n < 0 {
                            return Err(format!(
                                "{} has unusable, apparently negative size",
                                quote(name, utf8)
                            ));
                        }
                        n
                    }
                    _ => fsh_common::seek_end(file).map_err(|e| {
                        format!(
                            "cannot get the size of {}: {}",
                            quote(name, utf8),
                            io_error_message(&e)
                        )
                    })?,
                }
            };
            new_size(mode, fsize, ssize)
                .ok_or_else(|| format!("overflow extending size of file {}", quote(name, utf8)))?
        }
    };
    let nsize = nsize.max(0);
    // nsize は 0 以上
    file.set_len(nsize.unsigned_abs()).map_err(|e| {
        format!(
            "failed to truncate {} at {nsize} bytes: {}",
            quote(name, utf8),
            io_error_message(&e)
        )
    })
}

/// 相対的な指定での新しい大きさ。`fsize` は今の大きさ (0 以上)、`ssize` は指定の値
/// (丸めでは正)。あふれたら `None`。
fn new_size(mode: RelMode, fsize: i64, ssize: i64) -> Option<i64> {
    match mode {
        RelMode::Abs => Some(ssize),
        RelMode::Min => Some(fsize.max(ssize)),
        RelMode::Max => Some(fsize.min(ssize)),
        // 0..ssize-1 -> 0
        RelMode::RoundDown => Some(fsize - fsize.wrapping_rem(ssize)),
        RelMode::Rel => fsize.checked_add(ssize),
        // 1..ssize -> ssize
        RelMode::RoundUp => {
            let r = fsize.wrapping_rem(ssize);
            fsize.checked_add(if r == 0 { 0 } else { ssize - r })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_sizes() {
        assert_eq!(new_size(RelMode::Min, 5, 3), Some(5));
        assert_eq!(new_size(RelMode::Min, 5, 7), Some(7));
        assert_eq!(new_size(RelMode::Max, 5, 3), Some(3));
        assert_eq!(new_size(RelMode::RoundDown, 7, 4), Some(4));
        assert_eq!(new_size(RelMode::RoundDown, 3, 4), Some(0));
        assert_eq!(new_size(RelMode::RoundUp, 5, 4), Some(8));
        assert_eq!(new_size(RelMode::RoundUp, 8, 4), Some(8));
        assert_eq!(new_size(RelMode::RoundUp, 0, 4), Some(0));
        assert_eq!(new_size(RelMode::Rel, 5, -10), Some(-5));
        assert_eq!(new_size(RelMode::Rel, 5, i64::MAX), None);
        assert_eq!(new_size(RelMode::RoundUp, 1, i64::MAX), Some(i64::MAX));
        assert_eq!(new_size(RelMode::RoundUp, i64::MAX, 2), None);
    }
}
