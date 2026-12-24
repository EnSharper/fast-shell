//! `tee`: 標準入力を標準出力とファイルに書き出す (GNU coreutils 互換)。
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
#[cfg(target_os = "linux")]
mod fast;
mod sys;

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};

use args::{Command, Options, OutputError};
use fsh_common::pipegrow::PipeGrow;
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::OutFile;
use fsh_common::{io_error_message, is_broken_pipe, locale, IN_BUF_SIZE};

const PROG: &str = "tee";

const HELP: &str = "\
Usage: tee [OPTION]... [FILE]...
Copy standard input to each FILE, and also to standard output.

  -a, --append              append to the given FILEs, do not overwrite
  -i, --ignore-interrupts   ignore interrupt signals
  -p                        operate in a more appropriate MODE with pipes.
      --output-error[=MODE]   set behavior on write error.  See MODE below
      --help        display this help and exit
      --version     output version information and exit

MODE determines behavior with write errors on the outputs:
  warn           diagnose errors writing to any output
  warn-nopipe    diagnose errors writing to any output not a pipe
  exit           exit on error writing to any output
  exit-nopipe    exit on error writing to any output not a pipe
The default MODE for the -p option is 'warn-nopipe'.
With \"nopipe\" MODEs, exit immediately if all outputs become broken pipes.
The default operation when --output-error is not specified, is to
exit immediately on error writing to a pipe, and diagnose errors
writing to non pipe outputs.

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
    let cmd = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(cmd) => cmd,
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    let text = match cmd {
        Command::Run(opts) => {
            return if run(&opts, utf8) { 0 } else { 1 };
        }
        Command::Help => HELP.to_owned(),
        Command::Version => fsh_common::version_text(PROG),
    };
    if fsh_common::write_info(PROG, text.as_bytes()) {
        0
    } else {
        1
    }
}

/// 書き込み先の 1 つ。
struct Output {
    /// 書き込みに失敗して外したら `None`。
    file: Option<OutFile>,
    /// エラーメッセージに使う名前 (`None` は標準出力)。
    name: Option<OsString>,
    /// 大きな書き込みが続いたら、出力のパイプの容量を広げる (`file` には `&File` で書くため、
    /// [`OutFile`] の `write` による拡大は働かない)。
    grow: PipeGrow,
    /// パイプで、壊れたことを poll で検出できるか (`*-nopipe` のときだけ使う)。
    pollable: bool,
}

/// 処理の状態。
struct Tee {
    mode: OutputError,
    utf8: bool,
    outputs: Vec<Output>,
    /// まだ書き込める出力先の数。
    active: usize,
    /// すべて正常に処理できたか (終了コード)。
    ok: bool,
}

/// 直ちに終了することを表す。値は終了コードが成功か。
struct Exit(bool);

impl Tee {
    fn report(&self, name: Option<&OsStr>, e: &io::Error) {
        let name = name.unwrap_or(OsStr::new("standard output"));
        fsh_common::report_error(
            PROG,
            format!(
                "{}: {}",
                shell_quote_os(name, Style::IfNeeded, self.utf8),
                io_error_message(e)
            ),
        );
    }

    /// 書き込みに失敗した出力先を外す (GNU の `fail_output`)。
    fn fail_output(&mut self, i: usize, e: &io::Error) -> Result<(), Exit> {
        let epipe = is_broken_pipe(e);
        if epipe && self.mode == OutputError::Sigpipe {
            // GNU は SIGPIPE で終了する。本実装はシグナルで終了せず、その時点で静かに終了する
            return Err(Exit(self.ok));
        }
        let fail = !epipe || matches!(self.mode, OutputError::Exit | OutputError::Warn);
        if fail {
            self.report(self.outputs[i].name.as_deref(), e);
            if self.mode.exits() {
                return Err(Exit(false));
            }
            self.ok = false;
        }
        self.outputs[i].file = None;
        self.active -= 1;
        Ok(())
    }

    /// 最初のまだ書き込める出力先の位置。
    fn first_active(&self) -> Option<usize> {
        self.outputs.iter().position(|o| o.file.is_some())
    }

    /// `from` 番目以降のまだ書き込める出力先に `data` を書き込む。
    fn write_outputs(&mut self, from: usize, data: &[u8]) -> Result<(), Exit> {
        for i in from..self.outputs.len() {
            let out = &mut self.outputs[i];
            let Some(file) = out.file.as_ref() else {
                continue;
            };
            out.grow.before_write(file, data.len());
            if let Err(e) = write_all_wait(file, data) {
                self.fail_output(i, &e)?;
            }
        }
        Ok(())
    }

    /// `*-nopipe` モードで、入力を待つ間に最初の出力先のパイプが壊れていないか確かめる
    /// (GNU の `iopoll` の呼び出し)。偽なら出力先を外したので、改めて確かめる必要がある。
    fn poll_input(&mut self, input: &File) -> Result<bool, Exit> {
        let Some(i) = self.first_active().filter(|&i| self.outputs[i].pollable) else {
            return Ok(true);
        };
        let file = self.outputs[i]
            .file
            .as_ref()
            .expect("active output has a file");
        match sys::wait_input_or_broken_output(input, file) {
            Ok(sys::PollEvent::InputReady) => {}
            Ok(sys::PollEvent::BrokenOutput) => {
                // write が EPIPE になったときと同じに扱う
                self.fail_output(i, &io::Error::from(io::ErrorKind::BrokenPipe))?;
                return Ok(false);
            }
            Err(e) => {
                fsh_common::report_error(PROG, format!("iopoll error: {}", io_error_message(&e)));
                self.ok = false;
            }
        }
        Ok(true)
    }

    /// 読み込みエラーを報告する。
    fn read_error(&mut self, e: &io::Error) {
        fsh_common::report_error(PROG, format!("read error: {}", io_error_message(e)));
        self.ok = false;
    }
}

/// 出力先のファイルを開く。
fn open_output(name: &OsStr, append: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    if append {
        options.append(true);
    } else {
        options.write(true).truncate(true);
    }
    match options.create(true).open(name) {
        // Windows ではディレクトリを開くとアクセス拒否になる。Unix と同じメッセージにする
        Err(e)
            if cfg!(windows)
                && e.kind() == io::ErrorKind::PermissionDenied
                && fs::metadata(name).is_ok_and(|m| m.is_dir()) =>
        {
            Err(io::Error::new(e.kind(), "Is a directory"))
        }
        r => r,
    }
}

/// コマンド本体。全出力先に正常に書けたら真。
fn run(opts: &Options, utf8: bool) -> bool {
    if opts.ignore_interrupts {
        fsh_common::signal::ignore_interrupts();
    }
    let mode = opts.output_error;
    let mut tee = Tee {
        mode,
        utf8,
        outputs: Vec::with_capacity(opts.files.len() + 1),
        active: 0,
        ok: true,
    };
    // SAFETY: `run` はプロセスで 1 回だけ呼ばれ、標準入力の `File` を作るのはここだけ。
    // `run` の中では `std::io::stdin` を使わない。
    let input = match unsafe { sys::stdin_file() } {
        Ok(f) => f,
        Err(e) => {
            fsh_common::report_error(PROG, format!("read error: {}", io_error_message(&e)));
            return false;
        }
    };
    // 入力が常に読める (通常ファイル等) なら、壊れたパイプを poll で検出する必要は無い
    let pipe_check = mode.is_nopipe() && sys::input_pollable(&input);

    match fsh_common::stdout_file() {
        Ok(f) => {
            tee.outputs.push(Output {
                pollable: pipe_check && sys::is_pipe(&f),
                file: Some(f),
                name: None,
                grow: PipeGrow::default(),
            });
            tee.active += 1;
        }
        Err(e) => {
            tee.report(None, &e);
            tee.ok = false;
        }
    }
    // POSIX に従い、`-` も通常のファイル名として扱う
    for name in &opts.files {
        match open_output(name, opts.append) {
            Ok(f) => {
                tee.outputs.push(Output {
                    pollable: pipe_check && sys::is_pipe(&f),
                    file: Some(f.into()),
                    name: Some(name.clone()),
                    grow: PipeGrow::default(),
                });
                tee.active += 1;
            }
            Err(e) => {
                tee.report(Some(name), &e);
                if mode.exits() {
                    return false;
                }
                tee.ok = false;
            }
        }
    }

    if let Err(Exit(ok)) = copy(&mut tee, &input, pipe_check) {
        return ok;
    }

    // 標準出力以外を閉じる (標準出力は終了時に closeout のフックが閉じる)
    let utf8 = tee.utf8;
    let mut ok = tee.ok;
    for out in tee.outputs.drain(..) {
        if let (Some(file), Some(name)) = (out.file, out.name) {
            if let Err(e) = file.close() {
                fsh_common::report_error(
                    PROG,
                    format!(
                        "{}: {}",
                        shell_quote_os(&name, Style::IfNeeded, utf8),
                        io_error_message(&e)
                    ),
                );
                ok = false;
            }
        }
    }
    ok
}

/// 標準入力を読み、読めた分をすぐにすべての出力先に書き込む (GNU の `tee_files` の本体)。
fn copy(tee: &mut Tee, mut input: &File, pipe_check: bool) -> Result<(), Exit> {
    let mut buf = Vec::new();
    #[cfg(target_os = "linux")]
    if fast::copy(tee, input, pipe_check, &mut buf)? == fast::Fast::Finished {
        return Ok(());
    }
    if buf.len() < IN_BUF_SIZE {
        buf = vec![0u8; IN_BUF_SIZE];
    }
    while tee.active > 0 {
        if pipe_check && !tee.poll_input(input)? {
            continue;
        }
        let n = match input.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                tee.read_error(&e);
                break;
            }
        };
        // 標準出力から順に書き込む
        tee.write_outputs(0, &buf[..n])?;
    }
    Ok(())
}

/// すべて書き込む。非ブロッキングの出力先で EAGAIN になったら、書き込めるまで待って続ける
/// (GNU の `fwrite_wait`)。
fn write_all_wait(mut file: &File, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        match file.write(data) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => data = &data[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && sys::wait_writable(file) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
