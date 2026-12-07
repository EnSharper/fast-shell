//! `sync`: キャッシュされた書き込みを永続的な記憶装置に反映する (GNU coreutils 互換)。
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

use std::io::Write;

use args::{Command, Options};
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale};
use sys::{Mode, Stage};

const PROG: &str = "sync";

const HELP: &str = "\
Usage: sync [OPTION] [FILE]...
Synchronize cached writes to persistent storage

If one or more files are specified, sync only them,
or their containing file systems.

  -d, --data             sync only file data, no unneeded metadata
  -f, --file-system      sync the file systems that contain the files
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
    // 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let out = match args::parse(std::env::args_os().skip(1), posixly_correct) {
        Ok(Command::Run(opts)) => return sync(&opts),
        Ok(Command::Help) => HELP.as_bytes().to_vec(),
        Ok(Command::Version) => {
            format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).into_bytes()
        }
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

/// 同期の方法。`None` はシステム全体の同期 (GNU の `MODE_SYNC`)。
///
/// GNU と同じく、`--file-system` は `syncfs` が無い環境ではシステム全体の同期になる。
fn mode(opts: &Options) -> Result<Option<Mode>, &'static str> {
    if opts.data && opts.file_system {
        return Err("cannot specify both --data and --file-system");
    }
    if opts.files.is_empty() && opts.data {
        return Err("--data needs at least one argument");
    }
    Ok(
        if opts.files.is_empty() || (opts.file_system && !sys::HAVE_SYNCFS) {
            None
        } else if opts.file_system {
            Some(Mode::FileSystem)
        } else if opts.data {
            Some(Mode::Data)
        } else {
            Some(Mode::File)
        },
    )
}

/// 同期して終了コードを返す。
fn sync(opts: &Options) -> i32 {
    let mode = match mode(opts) {
        Ok(Some(mode)) => mode,
        Ok(None) => {
            sys::sync_all();
            return 0;
        }
        Err(msg) => {
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };
    // ロケールはエラーメッセージの引用 (quoteaf) にだけ使う
    let utf8 = locale::ctype_is_utf8();
    let mut ok = true;
    for name in &opts.files {
        ok &= sys::sync_file(mode, name, &mut |stage, err| {
            let what = match stage {
                Stage::Open => "error opening",
                Stage::ResetNonblock => "couldn't reset non-blocking mode",
                Stage::Sync => "error syncing",
                Stage::Close => "failed to close",
            };
            fsh_common::report_error(
                PROG,
                format!(
                    "{what} {}: {}",
                    shell_quote_os(name, Style::Always, utf8),
                    io_error_message(&err)
                ),
            );
        });
    }
    i32::from(!ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn opts(data: bool, file_system: bool, files: &[&str]) -> Options {
        Options {
            data,
            file_system,
            files: files.iter().map(OsString::from).collect(),
        }
    }

    #[test]
    fn modes() {
        assert_eq!(mode(&opts(false, false, &[])), Ok(None));
        assert_eq!(mode(&opts(false, true, &[])), Ok(None));
        assert_eq!(mode(&opts(false, false, &["a"])), Ok(Some(Mode::File)));
        assert_eq!(mode(&opts(true, false, &["a"])), Ok(Some(Mode::Data)));
        let fs = if sys::HAVE_SYNCFS {
            Some(Mode::FileSystem)
        } else {
            None
        };
        assert_eq!(mode(&opts(false, true, &["a"])), Ok(fs));
    }

    #[test]
    fn mode_errors() {
        assert_eq!(
            mode(&opts(true, false, &[])),
            Err("--data needs at least one argument")
        );
        // 同時指定の誤りを先に報告する
        assert_eq!(
            mode(&opts(true, true, &[])),
            Err("cannot specify both --data and --file-system")
        );
        assert_eq!(
            mode(&opts(true, true, &["a"])),
            Err("cannot specify both --data and --file-system")
        );
    }
}
