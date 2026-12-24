//! `tac`: ファイルを行 (レコード) の逆順に出力する (GNU coreutils 互換)。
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
mod engine;
mod input;
mod output;

use std::ffi::OsStr;
use std::fs::File;
use std::io::{IsTerminal, Seek, SeekFrom};

use args::{Command, Options};
use engine::{Separator, Tac};
use fsh_common::pipegrow::InputPipe;
use fsh_common::quote::{shell_quote, Style};
use fsh_common::regex::{Regex, Syntax};
use fsh_common::{io_error_message, locale, osstr};
use input::{CopyError, Spilled};
use output::{Fatal, Output};

const PROG: &str = "tac";

const HELP: &str = "\
Usage: tac [OPTION]... [FILE]...
Write each FILE to standard output, last line first.

With no FILE, or when FILE is -, read standard input.

Mandatory arguments to long options are mandatory for short options too.
  -b, --before             attach the separator before instead of after
  -r, --regex              interpret the separator as a regular expression
  -s, --separator=STRING   use STRING as the separator instead of newline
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
    fsh_common::closeout::close_stdout_at_exit(PROG);
    // 標準の起動処理が行っていた SIGPIPE の無視を自分で行う (読み手が終了したら EPIPE で静かに終了する)
    fsh_common::signal::ignore_sigpipe();
    start()
}

/// コマンドの入口。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn start() -> i32 {
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let cmd = match args::parse(std::env::args_os().skip(1), posixly_correct) {
        Ok(cmd) => cmd,
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    let mut out = match fsh_common::stdout_file() {
        Ok(mut file) => {
            // GNU の書き込みの単位 (BUFSIZ)
            file.set_message_size(8192);
            Output::new(file)
        }
        Err(e) => {
            fsh_common::report_error(PROG, format!("standard output: {}", io_error_message(&e)));
            return 1;
        }
    };
    let result = match cmd {
        Command::Help => out.write(HELP.as_bytes()).map(|()| true),
        Command::Version => out
            .write(fsh_common::version_text(PROG).as_bytes())
            .map(|()| true),
        Command::Run(opts) => match separator(&opts, utf8) {
            Ok(sep) => run(&opts, sep, &mut out, utf8),
            Err(msg) => Err(Fatal::Exit(msg)),
        },
    };
    let ok = match result {
        Ok(ok) => ok,
        // `tac ... | true` のように読み手が先に終了した場合は静かに終了する
        Err(Fatal::BrokenPipe) => return 0,
        Err(Fatal::Exit(msg)) => {
            // GNU は error() で終了し、独自のバッファの残りは書き出さない
            if let Err(Fatal::BrokenPipe) = out.report_error(msg) {
                return 1;
            }
            false
        }
    };
    // GNU の close_stdout と同じく、終了時に書き込みエラーを報告する
    match out.finish() {
        Ok(()) if ok => 0,
        Ok(()) => 1,
        Err(Some(e)) => {
            fsh_common::report_write_error(PROG, &e);
            1
        }
        Err(None) => {
            fsh_common::report_close_stdout_write_error(PROG);
            1
        }
    }
}

/// オプションから区切りを作る。エラーならメッセージを返す。
fn separator(opts: &Options, utf8: bool) -> Result<Separator, String> {
    if opts.regex {
        if opts.separator.is_empty() {
            return Err("separator cannot be empty".into());
        }
        let re = Regex::new(&opts.separator, Syntax::EMACS, utf8).map_err(|e| e.to_string())?;
        Ok(Separator::Regex(Box::new(re)))
    } else if opts.separator.is_empty() {
        // GNU は空の文字列を長さ 1 (NUL) の区切りとして扱う
        Ok(Separator::Literal(vec![0]))
    } else {
        Ok(Separator::Literal(opts.separator.clone()))
    }
}

/// コマンド本体。全入力を正常に処理できたら `Ok(true)`。
fn run(opts: &Options, sep: Separator, out: &mut Output, utf8: bool) -> Result<bool, Fatal> {
    let stdin_only = [OsStr::new("-").to_owned()];
    let files = if opts.files.is_empty() {
        &stdin_only[..]
    } else {
        &opts.files[..]
    };
    let mut tac = Tac::new(sep, opts.before, utf8);
    let mut ok = true;
    for name in files {
        ok &= tac_file(&mut tac, name, out, utf8)?;
    }
    Ok(ok)
}

/// 1 つのファイルを逆順に出力する。
fn tac_file(tac: &mut Tac, name: &OsStr, out: &mut Output, utf8: bool) -> Result<bool, Fatal> {
    let is_stdin = name == "-";
    let display = if is_stdin {
        b"standard input"[..].into()
    } else {
        osstr::to_bytes(name)
    };
    let opened = if is_stdin {
        fsh_common::stdin_file()
    } else {
        File::open(name)
    };
    let mut file = match opened {
        Ok(f) => f,
        Err(e) => {
            out.report_error(format!(
                "failed to open {} for reading: {}",
                shell_quote(&display, Style::Always, utf8),
                io_error_message(&e)
            ))?;
            return Ok(false);
        }
    };
    match seekable_size(&mut file) {
        Some(size) => tac.tac_seekable(&mut file, &display, size, out),
        None => tac_nonseekable(tac, &mut file, &display, out, utf8),
    }
}

/// シークできる入力ならサイズ (位置は末尾になる)。GNU と同じく、`lseek` が失敗するか
/// 端末ならシークできないとみなす。
fn seekable_size(file: &mut File) -> Option<u64> {
    if file.is_terminal() {
        return None;
    }
    #[cfg(windows)]
    {
        // Windows ではパイプに対するシークが失敗しないことがあるため、ディスク上の
        // ファイル以外はシークできないとみなす
        if !matches!(fsh_common::regular_file_metadata(file), Ok(Some(_)))
            && !file.metadata().is_ok_and(|m| m.is_dir())
        {
            return None;
        }
    }
    file.seek(SeekFrom::End(0)).ok()
}

/// シークできない入力を読み切ってから逆順に出力する。
fn tac_nonseekable(
    tac: &mut Tac,
    file: &mut File,
    name: &[u8],
    out: &mut Output,
    utf8: bool,
) -> Result<bool, Fatal> {
    match input::copy_to_temp(&mut InputPipe::new(file), input::MEM_LIMIT) {
        Ok((Spilled::Memory(mut cursor), size)) => tac.tac_seekable(&mut cursor, name, size, out),
        Ok((Spilled::Temp(mut temp, path), size)) => {
            let temp_name = osstr::to_bytes(path.as_os_str()).into_owned();
            tac.tac_seekable(&mut temp, &temp_name, size, out)
        }
        Err(CopyError::Read(e)) => {
            out.report_error(format!(
                "{}: read error: {}",
                shell_quote(name, Style::IfNeeded, utf8),
                io_error_message(&e)
            ))?;
            Ok(false)
        }
        Err(CopyError::Create(template, e)) => {
            out.report_error(format!(
                "failed to create temporary file {}: {}",
                shell_quote(&osstr::to_bytes(template.as_os_str()), Style::Always, utf8),
                io_error_message(&e)
            ))?;
            Ok(false)
        }
        Err(CopyError::Write(path, e)) => {
            out.report_error(format!(
                "{}: write error: {}",
                shell_quote(&osstr::to_bytes(path.as_os_str()), Style::IfNeeded, utf8),
                io_error_message(&e)
            ))?;
            Ok(false)
        }
    }
}
