//! `head`: ファイルの先頭部分を出力する (GNU coreutils 互換)。

mod args;
mod head;
mod input;
mod output;

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io;
use std::process::ExitCode;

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

fn main() -> ExitCode {
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let cmd = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(cmd) => cmd,
        Err(ArgError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return ExitCode::FAILURE;
        }
        Err(ArgError::Fatal(msg)) => {
            fsh_common::report_error(PROG, msg);
            return ExitCode::FAILURE;
        }
    };
    let mut out = match fsh_common::stdout_file() {
        Ok(file) => Output::new(file),
        Err(e) => {
            fsh_common::report_error(PROG, format!("standard output: {}", io_error_message(&e)));
            return ExitCode::FAILURE;
        }
    };
    let result = match cmd {
        Command::Help => out.write(HELP.as_bytes()).map(|()| true),
        Command::Version => out
            .write(format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes())
            .map(|()| true),
        Command::Run(opts) => run(&opts, &mut out, utf8),
    };
    let ok = match result {
        Ok(ok) => ok,
        // `head ... | true` のように読み手が先に終了した場合は静かに終了する
        Err(Fatal::BrokenPipe) => return ExitCode::SUCCESS,
        Err(Fatal::Write(e)) => {
            fsh_common::report_error(
                PROG,
                format!("error writing 'standard output': {}", io_error_message(&e)),
            );
            return ExitCode::FAILURE;
        }
        Err(Fatal::Exit(msg)) => {
            // GNU の error() は表示の前に stdout のバッファ (ヘッダ) を書き出す
            out.report_error(msg);
            return ExitCode::FAILURE;
        }
    };
    // GNU の close_stdout と同じく、終了時に書き込みエラーを報告する
    match out.finish() {
        Ok(()) if ok => ExitCode::SUCCESS,
        Ok(()) => ExitCode::FAILURE,
        Err(Some(e)) if fsh_common::is_broken_pipe(&e) => ExitCode::SUCCESS,
        Err(Some(e)) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            ExitCode::FAILURE
        }
        Err(None) => {
            fsh_common::report_error(PROG, "write error");
            ExitCode::FAILURE
        }
    }
}

/// コマンド本体。全入力を正常に処理できたら `Ok(true)`。
fn run(opts: &Options, out: &mut Output, utf8: bool) -> Result<bool, Fatal> {
    let stdin_only = [OsStr::new("-").to_owned()];
    let files = if opts.files.is_empty() {
        &stdin_only[..]
    } else {
        &opts.files[..]
    };
    let print_headers = opts.print_headers();
    let mut first_header = true;
    let mut ok = true;

    for name in files {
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
        let mut input = match opened {
            Ok(f) => Input::new(f),
            // Windows ではディレクトリを開くとアクセス拒否になる。Unix (開けるが読むと EISDIR) と
            // 同じ結果にする
            Err(e)
                if cfg!(windows)
                    && e.kind() == io::ErrorKind::PermissionDenied
                    && fs::metadata(name).is_ok_and(|m| m.is_dir()) =>
            {
                Input::directory()
            }
            Err(e) => {
                out.report_error(format!(
                    "cannot open {} for reading: {}",
                    shell_quote(&display, Style::Always, utf8),
                    io_error_message(&e)
                ));
                ok = false;
                continue;
            }
        };
        if print_headers {
            let mut header = Vec::with_capacity(display.len() + 10);
            if !first_header {
                header.push(b'\n');
            }
            header.extend_from_slice(b"==> ");
            header.extend_from_slice(&display);
            header.extend_from_slice(b" <==\n");
            out.buffer(&header);
            first_header = false;
        }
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
