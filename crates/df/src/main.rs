//! `df`: ファイルシステムの空き容量を表示する (GNU coreutils 互換)。
//!
//! 起動時間を短くするため、Rust の標準の起動処理 (`lang_start`) を省いて `#![no_main]` で
//! C の `main` を直接定義する (`true`・`sync` と同じ。理由は true の README を参照)。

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
mod df;
mod human;
mod mounts;
mod sys;
mod width;

use std::ffi::OsString;
use std::io::{self, Write};

use args::{ArgError, Command, Env};
use fsh_common::quote::{locale_quote_bytes, shell_quote, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};

const PROG: &str = "df";

const HELP: &str = "\
Usage: df [OPTION]... [FILE]...
Show information about the file system on which each FILE resides,
or all file systems by default.

Mandatory arguments to long options are mandatory for short options too.
  -a, --all             include pseudo, duplicate, inaccessible file systems
  -B, --block-size=SIZE  scale sizes by SIZE before printing them; e.g.,
                           '-BM' prints sizes in units of 1,048,576 bytes;
                           see SIZE format below
  -h, --human-readable  print sizes in powers of 1024 (e.g., 1023M)
  -H, --si              print sizes in powers of 1000 (e.g., 1.1G)
  -i, --inodes          list inode information instead of block usage
  -k                    like --block-size=1K
  -l, --local           limit listing to local file systems
      --no-sync         do not invoke sync before getting usage info (default)
      --output[=FIELD_LIST]  use the output format defined by FIELD_LIST,
                               or print all fields if FIELD_LIST is omitted.
  -P, --portability     use the POSIX output format
      --sync            invoke sync before getting usage info
      --total           elide all entries insignificant to available space,
                          and produce a grand total
  -t, --type=TYPE       limit listing to file systems of type TYPE
  -T, --print-type      print file system type
  -x, --exclude-type=TYPE   limit listing to file systems not of type TYPE
  -v                    (ignored)
      --help        display this help and exit
      --version     output version information and exit

Display values are in units of the first available SIZE from --block-size,
and the DF_BLOCK_SIZE, BLOCK_SIZE and BLOCKSIZE environment variables.
Otherwise, units default to 1024 bytes (or 512 if POSIXLY_CORRECT is set).

The SIZE argument is an integer and optional unit (example: 10K is 10*1024).
Units are K,M,G,T,P,E,Z,Y,R,Q (powers of 1024) or KB,MB,... (powers of 1000).
Binary prefixes can be used, too: KiB=K, MiB=M, and so on.

FIELD_LIST is a comma-separated list of columns to be included.  Valid
field names are: 'source', 'fstype', 'itotal', 'iused', 'iavail', 'ipcent',
'size', 'used', 'avail', 'pcent', 'file' and 'target' (see info page).

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    // 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    std::ffi::c_int::from(run())
}

fn getenv(name: &str) -> Option<Vec<u8>> {
    std::env::var_os(name).map(|v| osstr::to_bytes(&v).into_owned())
}

/// 標準出力に書く (GNU の `close_stdout` と同じく、失敗したら終了コード 1)。
fn write_out(data: &[u8]) -> u8 {
    match fsh_common::stdout_file().and_then(|mut f| f.write_all(data)) {
        Ok(()) => 0,
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> u8 {
    let utf8 = locale::ctype_is_utf8();
    let env = Env {
        posixly_correct: std::env::var_os("POSIXLY_CORRECT").is_some(),
        utf8,
        getenv: &getenv,
    };
    let o = match args::parse(std::env::args_os().skip(1), &env) {
        Ok(Command::Run(o)) => o,
        Ok(Command::Help) => return write_out(HELP.as_bytes()),
        Ok(Command::Version) => {
            let v = format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION"));
            return write_out(v.as_bytes());
        }
        Err(ArgError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
        Err(ArgError::Fatal(msg)) => {
            fsh_common::report_error_bytes(PROG, &msg);
            return 1;
        }
    };

    // 同じ型を選んで除いたら誤り
    let mut matched = false;
    for t in &o.select {
        if o.exclude.contains(t) {
            fsh_common::report_error(
                PROG,
                format!(
                    "file system type {} both selected and excluded",
                    locale_quote_bytes(t, utf8)
                ),
            );
            matched = true;
        }
    }
    if matched {
        return 1;
    }

    let mut exit_status = 0;
    // GNU の `errno` の名残 (マウントの一覧が空のときのメッセージに付く)
    let mut errno = None;
    // 自動マウントを起こすため、マウントの一覧を読む前に引数を stat する
    let stats: Option<Vec<(Vec<u8>, Option<sys::Stat>)>> = (!o.files.is_empty()).then(|| {
        o.files
            .iter()
            .map(|f: &OsString| {
                let name = osstr::to_bytes(f).into_owned();
                match sys::automount_stat(&name, &mut errno) {
                    Ok(st) => (name, Some(st)),
                    Err(e) => {
                        errno = e.raw_os_error().map(io::Error::from_raw_os_error);
                        fsh_common::report_error(
                            PROG,
                            format!(
                                "{}: {}",
                                shell_quote(&name, Style::IfNeeded, utf8),
                                io_error_message(&e)
                            ),
                        );
                        exit_status = 1;
                        (name, None)
                    }
                }
            })
            .collect()
    });

    let columns = args::field_list(&o, utf8);
    let mut df = df::Df::new(&o, columns, utf8);
    df.exit_status = exit_status;

    match sys::read_mount_list(&mut errno) {
        Ok(list) if !list.is_empty() => df.mount_list = list,
        r => {
            let fatal = stats.is_none()
                || o.show_all
                || o.show_local
                || !o.select.is_empty()
                || !o.exclude.is_empty();
            let warning = if fatal { "" } else { "Warning: " };
            let msg = match r {
                Err(e) => format!(
                    "{warning}cannot read table of mounted file systems: {}",
                    io_error_message(&e)
                ),
                Ok(_) => match errno {
                    Some(e) => format!(
                        "{warning}cannot read table of mounted file systems: {}",
                        io_error_message(&e)
                    ),
                    None => format!("{warning}cannot read table of mounted file systems"),
                },
            };
            fsh_common::report_error(PROG, msg);
            if fatal {
                return 1;
            }
        }
    }

    if o.require_sync {
        sys::sync();
    }

    df.header();
    if let Some(stats) = &stats {
        df.set_show_listed();
        for (name, st) in stats {
            if let Some(st) = st {
                df.get_entry(name, st);
            }
        }
    } else {
        df.get_all_entries();
    }

    let mut status = df.exit_status as u8;
    if df.processed {
        if o.total {
            df.total_row();
        }
        let mut out = Vec::with_capacity(4096);
        df.print_table(&mut out);
        if write_out(&out) != 0 {
            status = 1;
        }
    } else if df.exit_status == 0 {
        fsh_common::report_error(PROG, "no file systems processed");
        status = 1;
    }
    status
}
