//! `tsort`: 半順序からトポロジカルソートした全順序を出力する (GNU coreutils 互換)。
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
mod graph;

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read};

use args::Command;
use fsh_common::out::Out;
use fsh_common::quote::{shell_quote, Style};
use fsh_common::OutFile;
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};
use graph::{Graph, ParseError, Sink};

const PROG: &str = "tsort";

const HELP: &str = "\
Usage: tsort [OPTION] [FILE]
Write totally ordered list consistent with the partial ordering in FILE.

With no FILE, or when FILE is -, read standard input.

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
    run()
}

/// コマンドの入口。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let cmd = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(cmd) => cmd,
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    let file = match fsh_common::stdout_file() {
        Ok(file) => file,
        Err(e) => {
            fsh_common::report_error(PROG, format!("standard output: {}", io_error_message(&e)));
            return 1;
        }
    };
    let mut out = Output::new(file);
    let ok = match cmd {
        Command::Help => {
            out.write_line(HELP.trim_end_matches('\n').as_bytes());
            true
        }
        Command::Version => {
            out.write_line(
                fsh_common::version_text(PROG)
                    .trim_end_matches('\n')
                    .as_bytes(),
            );
            true
        }
        Command::Run(name) => {
            let name = name.unwrap_or_else(|| "-".into());
            match tsort(&name, &mut out, utf8) {
                Ok(ok) => ok,
                Err(msg) => {
                    // GNU は出力の前にエラーで終了する
                    fsh_common::report_error(PROG, msg);
                    return 1;
                }
            }
        }
    };
    // GNU の close_stdout と同じく、終了時に書き込みエラーを報告する
    match out.finish() {
        Ok(()) if ok => 0,
        Ok(()) => 1,
        Err(e) => {
            fsh_common::report_write_error(PROG, &e);
            1
        }
    }
}

/// GNU の `xalloc_die` のメッセージ。
const MEMORY_EXHAUSTED: &str = "memory exhausted";

/// `name` を読んでトポロジカルソートする。ループが無ければ `Ok(true)`。
/// 出力の前に終了するエラーはメッセージを返す。
fn tsort(name: &OsStr, out: &mut Output, utf8: bool) -> Result<bool, String> {
    let display = shell_quote(&osstr::to_bytes(name), Style::IfNeeded, utf8);
    let file =
        fsh_common::open_input(name).map_err(|e| format!("{display}: {}", io_error_message(&e)))?;
    let data = read_all(file).map_err(|e| {
        if e.kind() == io::ErrorKind::OutOfMemory {
            MEMORY_EXHAUSTED.to_owned()
        } else {
            format!("{display}: read error: {}", io_error_message(&e))
        }
    })?;
    let graph = match Graph::parse(&data) {
        Ok(g) => g,
        Err(ParseError::OddTokens) => {
            return Err(format!("{display}: input contains an odd number of tokens"))
        }
        Err(ParseError::TooLarge) => return Err(MEMORY_EXHAUSTED.into()),
    };
    out.display = display;
    Ok(graph.sort(out))
}

/// 入力を最後まで読む。`None` は (Windows で開けなかった) ディレクトリ。
fn read_all(file: Option<File>) -> io::Result<Vec<u8>> {
    let mut file = file.ok_or_else(fsh_common::is_a_directory)?;
    let size = fsh_common::regular_file_metadata(&file)
        .ok()
        .flatten()
        .map_or(0, |m| m.len());
    let mut data = Vec::new();
    // 通常ファイルなら大きさ分を確保しておく (読み込み中の再確保を避ける)
    if let Ok(size) = usize::try_from(size) {
        data.try_reserve_exact(size.saturating_add(1))
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
    }
    file.read_to_end(&mut data)?;
    Ok(data)
}

/// 標準出力と、ループの報告 (標準エラー)。
///
/// GNU は `puts` の失敗を終了時の `close_stdout` でまとめて報告し、それまでの処理
/// (ループの報告を含む) は続ける。本実装も書き込みエラーを覚えておき、以降の標準出力への
/// 書き込みを省いて処理を続ける。EPIPE ならその場で静かに終了する。
struct Output {
    out: Out,
    /// 最初の書き込みエラー。
    error: Option<io::Error>,
    /// エラーメッセージで使う入力の名前。
    display: String,
    /// 標準エラーにまとめて書く 1 つのループの報告。
    err: Vec<u8>,
}

impl Output {
    fn new(file: OutFile) -> Self {
        Output {
            out: Out::new(PROG, file),
            error: None,
            display: String::new(),
            err: Vec::new(),
        }
    }

    #[inline]
    fn write_line(&mut self, line: &[u8]) {
        if self.error.is_some() {
            return;
        }
        let r = match self.out.write(line) {
            Ok(()) => self.out.push(b'\n'),
            Err(e) => Err(e),
        };
        if let Err(e) = r {
            self.fail(e);
        }
    }

    #[cold]
    fn fail(&mut self, e: io::Error) {
        if is_broken_pipe(&e) {
            fsh_common::closeout::exit(0);
        }
        self.error = Some(e);
    }

    /// GNU の `error()` と同じく、標準エラーに書く前に標準出力を書き出す。
    fn flush(&mut self) {
        if self.error.is_none() {
            if let Err(e) = self.out.flush() {
                self.fail(e);
            }
        }
    }

    fn finish(&mut self) -> io::Result<()> {
        self.flush();
        match self.error.take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    fn write_err(&mut self) {
        self.flush();
        // 標準エラーに書けなくても処理は続ける (GNU の error() と同じ)
        fsh_common::closeout::write_stderr(&self.err);
        self.err.clear();
    }

    fn push_err(&mut self, msg: &[u8]) {
        #[cfg(not(unix))]
        let msg = String::from_utf8_lossy(msg);
        #[cfg(not(unix))]
        let msg = msg.as_bytes();
        self.err.extend_from_slice(PROG.as_bytes());
        self.err.extend_from_slice(b": ");
        self.err.extend_from_slice(msg);
        self.err.push(b'\n');
    }
}

impl Sink for Output {
    #[inline]
    fn output(&mut self, key: &[u8]) {
        self.write_line(key);
    }

    fn loop_found(&mut self) {
        let msg = format!("{}: input contains a loop:", self.display);
        self.push_err(msg.as_bytes());
        self.write_err();
    }

    fn loop_item(&mut self, key: &[u8]) {
        self.push_err(key);
    }

    fn loop_end(&mut self) {
        self.write_err();
    }
}
