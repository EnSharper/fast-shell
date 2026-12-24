//! `head`: ファイルの先頭部分を出力する (GNU coreutils 互換)。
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
mod head;
mod input;
mod output;

use std::ffi::OsStr;

use args::{ArgError, Command, Options};
use fsh_common::quote::{shell_quote, Style};
use fsh_common::{io_error_message, locale, osstr};
use input::Input;
use output::{Fatal, Output};

const PROG: &str = "head";

const HELP: &str = "\
Usage: head [OPTION]... [FILE]...
Print the first 10 lines of each FILE to standard output.
With more than one FILE, precede each with a header giving the file name.

With no FILE, or when FILE is -, read standard input.

Mandatory arguments to long options are mandatory for short options too.
  -c, --bytes=[-]NUM       print the first NUM bytes of each file;
                             with the leading '-', print all but the last
                             NUM bytes of each file
  -n, --lines=[-]NUM       print the first NUM lines instead of the first 10;
                             with the leading '-', print all but the last
                             NUM lines of each file
  -q, --quiet, --silent    never print headers giving file names
  -v, --verbose            always print headers giving file names
  -z, --zero-terminated    line delimiter is NUL, not newline
      --help        display this help and exit
      --version     output version information and exit

NUM may have a multiplier suffix:
b 512, kB 1000, K 1024, MB 1000*1000, M 1024*1024,
GB 1000*1000*1000, G 1024*1024*1024, and so on for T, P, E, Z, Y, R, Q.
Binary prefixes can be used, too: KiB=K, MiB=M, and so on.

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
    let cmd = match args::parse(fsh_common::argv::args_os().skip(1), posixly_correct, utf8) {
        Ok(cmd) => cmd,
        Err(ArgError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
        Err(ArgError::Fatal(msg)) => {
            fsh_common::report_error(PROG, msg);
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
        Command::Run(opts) => run(&opts, &mut out, utf8),
    };
    let ok = match result {
        Ok(ok) => ok,
        // `head ... | true` のように読み手が先に終了した場合は静かに終了する
        Err(Fatal::BrokenPipe) => return 0,
        Err(Fatal::Write(e)) => {
            fsh_common::report_error(
                PROG,
                format!("error writing 'standard output': {}", io_error_message(&e)),
            );
            return 1;
        }
        Err(Fatal::Exit(msg)) => {
            // GNU の error() は表示の前に stdout のバッファ (ヘッダ) を書き出す
            return match out.report_error(msg) {
                Ok(()) => 1,
                Err(_) => 0,
            };
        }
    };
    // GNU の close_stdout と同じく、終了時に書き込みエラーを報告する
    match out.finish() {
        Ok(()) if ok => 0,
        Ok(()) => 1,
        Err(Some(e)) if fsh_common::is_broken_pipe(&e) => 0,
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

/// コマンド本体。全入力を正常に処理できたら `Ok(true)`。
fn run(opts: &Options, out: &mut Output, utf8: bool) -> Result<bool, Fatal> {
    let stdin_only = [OsStr::new("-")];
    let files = if opts.files.is_empty() {
        &stdin_only[..]
    } else {
        &opts.files[..]
    };
    let print_headers = opts.print_headers();
    // 端末には、GNU の stdio と同じくすぐに書き出す
    let may_hold = !out.is_terminal();
    let mut header = Vec::new();
    let mut ok = true;

    for &name in files {
        let is_stdin = name == "-";
        let display = if is_stdin {
            b"standard input"[..].into()
        } else {
            osstr::to_bytes(name)
        };
        let mut input = match fsh_common::open_input(name) {
            Ok(Some(f)) => Input::new(f),
            // Windows のディレクトリ。Unix (開けるが読むと EISDIR) と同じ結果にする
            Ok(None) => Input::directory(),
            Err(e) => {
                out.report_error(format!(
                    "cannot open {} for reading: {}",
                    shell_quote(&display, Style::Always, utf8),
                    io_error_message(&e)
                ))?;
                ok = false;
                continue;
            }
        };
        if print_headers {
            // 2 つ目以降は前に空行を入れる
            let start: &[u8] = if header.is_empty() {
                b"==> "
            } else {
                b"\n==> "
            };
            header.clear();
            header.extend_from_slice(start);
            header.extend_from_slice(&display);
            header.extend_from_slice(b" <==\n");
            out.header(&header)?;
        }
        // 読み込みで待つ可能性がある入力の前には、それまでの出力を書き出しておく
        out.set_hold(may_hold && !input.may_block())?;
        let ctx = head::Ctx {
            name: &display,
            utf8,
            line_end: opts.line_end,
            presume_input_pipe: opts.presume_input_pipe,
        };
        ok &= head::head(
            &ctx,
            &mut input,
            out,
            opts.n_units,
            opts.count_lines,
            opts.elide_from_end,
        )?;
    }
    Ok(ok)
}
