//! `split`: ファイルを分割する (GNU coreutils 互換)。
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
mod names;
mod output;
mod split;
mod sys;

use std::fs::File;
use std::io;

use args::{ArgError, Command, Options, SplitType};
use fsh_common::quote::{shell_quote, Style};
use fsh_common::{io_error_message, locale, osstr, InFile};
use output::{Fatal, Stream, Target};
use split::Splitter;

const PROG: &str = "split";

const HELP: &str = "\
Usage: split [OPTION]... [FILE [PREFIX]]
Output pieces of FILE to PREFIXaa, PREFIXab, ...;
default size is 1000 lines, and default PREFIX is 'x'.

With no FILE, or when FILE is -, read standard input.

Mandatory arguments to long options are mandatory for short options too.
  -a, --suffix-length=N   generate suffixes of length N (default 2)
      --additional-suffix=SUFFIX  append an additional SUFFIX to file names
  -b, --bytes=SIZE        put SIZE bytes per output file
  -C, --line-bytes=SIZE   put at most SIZE bytes of records per output file
  -d                      use numeric suffixes starting at 0, not alphabetic
      --numeric-suffixes[=FROM]  same as -d, but allow setting the start value
  -x                      use hex suffixes starting at 0, not alphabetic
      --hex-suffixes[=FROM]  same as -x, but allow setting the start value
  -e, --elide-empty-files  do not generate empty output files with '-n'
      --filter=COMMAND    write to shell COMMAND; file name is $FILE
  -l, --lines=NUMBER      put NUMBER lines/records per output file
  -n, --number=CHUNKS     generate CHUNKS output files; see explanation below
  -t, --separator=SEP     use SEP instead of newline as the record separator;
                            '\\0' (zero) specifies the NUL character
  -u, --unbuffered        immediately copy input to output with '-n r/...'
      --verbose           print a diagnostic just before each
                            output file is opened
      --help        display this help and exit
      --version     output version information and exit

The SIZE argument is an integer and optional unit (example: 10K is 10*1024).
Units are K,M,G,T,P,E,Z,Y,R,Q (powers of 1024) or KB,MB,... (powers of 1000).
Binary prefixes can be used, too: KiB=K, MiB=M, and so on.

CHUNKS may be:
  N       split into N files based on size of input
  K/N     output Kth of N to stdout
  l/N     split into N files without splitting lines/records
  l/K/N   output Kth of N to stdout without splitting lines/records
  r/N     like 'l' but use round robin distribution
  r/K/N   likewise but only output Kth of N to stdout

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// 読み込みバッファの既定の大きさ (GNU は `io_blksize` で通常 128 KiB)。
const DEFAULT_BUF_SIZE: usize = 256 * 1024;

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
        Err(ArgError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
        Err(ArgError::Fatal(msg)) => {
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };
    let text = match cmd {
        Command::Help => HELP.to_owned(),
        Command::Version => fsh_common::version_text(PROG),
        Command::Run(opts) => return run(&opts, utf8),
    };
    if fsh_common::write_info(PROG, text.as_bytes()) {
        0
    } else {
        1
    }
}

/// 標準出力の stdio のバッファの大きさと、行バッファリングにするか。
fn stdout_buffering(file: &File) -> (usize, bool) {
    use std::io::IsTerminal;
    if file.is_terminal() {
        return (1024, true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = file.metadata() {
            let blksize = meta.blksize();
            if blksize > 0 && blksize <= 1 << 20 {
                return (blksize as usize, false);
            }
        }
    }
    (4096, false)
}

fn run(opts: &Options, utf8: bool) -> i32 {
    let stdout = match fsh_common::stdout_file() {
        Ok(mut f) => {
            // GNU の書き込みの単位 (`io_blksize` の最小値)
            f.set_message_size(128 * 1024);
            f
        }
        Err(e) => {
            fsh_common::report_error(PROG, format!("standard output: {}", io_error_message(&e)));
            return 1;
        }
    };
    let (cap, line_buffered) = stdout_buffering(&stdout);
    let stdout = Stream::new(Target::File(stdout), cap, line_buffered);

    let mut splitter = None;
    let result = split_input(opts, utf8, stdout, &mut splitter);
    let (mut stdout, stdout_error) = match splitter {
        Some(s) => (s.stdout, s.stdout_error),
        None => return report(result.map(|()| None)),
    };
    match result {
        Ok(()) => {
            // GNU の close_stdout
            let r = stdout.flush();
            let err = stdout_error.or(r.err());
            report(Ok(err))
        }
        Err(e) => {
            // GNU の error() は表示の前に stdout を書き出す
            let _ = stdout.flush();
            report(Err(e))
        }
    }
}

/// 結果を表示して終了コードを返す。`Ok(Some(e))` は標準出力の書き込みエラー。
fn report(result: Result<Option<io::Error>, Fatal>) -> i32 {
    match result {
        Ok(None) => 0,
        Ok(Some(e)) if fsh_common::is_broken_pipe(&e) => 0,
        Ok(Some(e)) => {
            fsh_common::report_write_error(PROG, &e);
            1
        }
        Err(Fatal::BrokenPipe) => 0,
        Err(Fatal::Exit { msg, code }) => {
            fsh_common::report_error_bytes(PROG, &msg);
            i32::from(code)
        }
    }
}

/// 入力を開いて分割する。作成した [`Splitter`] は `slot` に残す (標準出力の後始末に使う)。
fn split_input<'a>(
    opts: &'a Options,
    utf8: bool,
    stdout: Stream,
    slot: &mut Option<Splitter<'a>>,
) -> Result<(), Fatal> {
    let infile = &opts.infile;
    let infile_bytes = osstr::to_bytes(infile);
    let input = if infile == "-" {
        fsh_common::stdin_file()
    } else {
        InFile::open(infile)
    };
    let input = input.map_err(|e| {
        Fatal::new(format!(
            "cannot open {} for reading: {}",
            shell_quote(&infile_bytes, Style::Always, utf8),
            io_error_message(&e)
        ))
    })?;
    let infile_q = shell_quote(&infile_bytes, Style::IfNeeded, utf8);
    if let Err(e) = input.metadata() {
        return Err(Fatal::new(format!("{infile_q}: {}", io_error_message(&e))));
    }
    let regular = fsh_common::regular_file_metadata(&input)
        .ok()
        .flatten()
        .is_some();
    let bufsize = opts.io_blksize.unwrap_or(DEFAULT_BUF_SIZE);

    let s = slot.insert(Splitter::new(opts, utf8, input, stdout, bufsize, regular));

    let mut file_size: i64 = i64::MAX;
    let mut initial = None;
    if matches!(
        opts.split_type,
        SplitType::ChunkBytes | SplitType::ChunkLines
    ) {
        (file_size, initial) = s.input_file_size(regular).map_err(|e| {
            Fatal::new(format!(
                "{infile_q}: cannot determine file size: {}",
                io_error_message(&e)
            ))
        })?;
    }

    let (k, n) = (opts.k_units, opts.n_units);
    match opts.split_type {
        SplitType::Digits | SplitType::Lines => s.lines_split(n)?,
        SplitType::Bytes => s.bytes_split(n, 0, None, 0)?,
        SplitType::ByteLines => s.line_bytes_split(n)?,
        SplitType::ChunkBytes => {
            if k == 0 {
                s.bytes_split(file_size / n, file_size % n, initial, n)?;
            } else {
                s.bytes_chunk_extract(k, n, initial, file_size)?;
            }
        }
        SplitType::ChunkLines => s.lines_chunk_split(k, n, initial, file_size)?,
        SplitType::RoundRobin => s.lines_rr(k, n)?,
    }
    s.close_current()
}
