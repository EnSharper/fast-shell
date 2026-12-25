//! `cat`: ファイルを連結して標準出力に書き出す (GNU coreutils 互換)。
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
mod format;
mod mask;

use std::ffi::OsStr;
#[cfg(target_os = "linux")]
use std::fs::FileType;
use std::fs::{File, Metadata};
use std::io::{self, Write};

use args::{Command, Options};
#[cfg(target_os = "linux")]
use fsh_common::fastcopy;
use fsh_common::fastcopy::Outcome;
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::safeio::safe_read;
use fsh_common::OutFile;
use fsh_common::{io_error_message, is_broken_pipe, locale, IN_BUF_SIZE};

const PROG: &str = "cat";

const HELP: &str = "\
Usage: cat [OPTION]... [FILE]...
Concatenate FILE(s) to standard output.

With no FILE, or when FILE is -, read standard input.

  -A, --show-all           equivalent to -vET
  -b, --number-nonblank    number nonempty output lines, overrides -n
  -e                       equivalent to -vE
  -E, --show-ends          display $ at end of each line
  -n, --number             number all output lines
  -s, --squeeze-blank      suppress repeated empty output lines
  -t                       equivalent to -vT
  -T, --show-tabs          display TAB characters as ^I
  -u                       (ignored)
  -v, --show-nonprinting   use ^ and M- notation, except for LFD and TAB
      --help        display this help and exit
      --version     output version information and exit

Examples:
  cat f - g  Output f's contents, then standard input, then g's contents.
  cat        Copy standard input to standard output.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// 処理を打ち切る出力のエラー。
enum Fatal {
    /// 読み手が終了した (静かに終了する)。
    BrokenPipe,
    /// それ以外の書き込みエラー。
    Write(io::Error),
}

impl From<io::Error> for Fatal {
    fn from(e: io::Error) -> Self {
        if is_broken_pipe(&e) {
            Fatal::BrokenPipe
        } else {
            Fatal::Write(e)
        }
    }
}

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
    let cmd = match args::parse(std::env::args_os().skip(1), posixly_correct) {
        Ok(cmd) => cmd,
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    let result = match cmd {
        Command::Help => write_stdout(HELP.as_bytes()).map(|()| true),
        Command::Version => write_stdout(fsh_common::version_text(PROG).as_bytes()).map(|()| true),
        Command::Run(opts) => run(opts, locale::ctype_is_utf8()),
    };
    match result {
        Ok(true) => 0,
        Ok(false) => 1,
        // `cat ... | head` のように読み手が先に終了した場合は静かに終了する
        Err(Fatal::BrokenPipe) => 0,
        Err(Fatal::Write(e)) => {
            fsh_common::report_write_error(PROG, &e);
            1
        }
    }
}

fn write_stdout(data: &[u8]) -> Result<(), Fatal> {
    fsh_common::write_stdout(data)?;
    Ok(())
}

/// GNU の入出力の単位 (`io_blksize` の最小値)。
const GNU_BUF_SIZE: usize = 128 * 1024;

/// 出力先 (標準出力) の情報。
struct Output {
    file: OutFile,
    /// 通常ファイルなら (デバイス, inode)。入力と同じファイルかの判定に使う。
    #[cfg(unix)]
    regular_id: Option<(u64, u64)>,
    /// 出力先の種類。カーネル内コピーの方法を選ぶのに使う。
    #[cfg(target_os = "linux")]
    kind: FileType,
}

impl Output {
    fn open() -> io::Result<Self> {
        // 起動時に閉じていた標準出力は、GNU と同じく fstat の失敗として扱う
        // (`standard output: Bad file descriptor` で、何も読まずに終了する)
        if let Some(e) = fsh_common::stdfds::closed_error(1) {
            return Err(e);
        }
        let mut file = fsh_common::stdout_file()?;
        file.set_message_size(GNU_BUF_SIZE);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = file.metadata()?;
            let regular_id = meta.is_file().then(|| (meta.dev(), meta.ino()));
            Ok(Output {
                file,
                regular_id,
                #[cfg(target_os = "linux")]
                kind: meta.file_type(),
            })
        }
        #[cfg(not(unix))]
        Ok(Output { file })
    }

    /// 入力のメタデータが要るか (カーネル内コピーか、同じファイルかの判定に使う)。
    fn needs_input_meta(&self, plain: bool) -> bool {
        #[cfg(unix)]
        let regular = self.regular_id.is_some();
        #[cfg(not(unix))]
        let regular = false;
        regular || (plain && cfg!(target_os = "linux"))
    }

    /// 入力が出力と同じ通常ファイルで、まだ読む部分が残っているか (GNU と同じ判定)。
    /// そのままコピーすると出力が際限なく伸び続けるため、エラーにする。
    #[cfg(unix)]
    fn is_same_file(&self, input: &mut File, meta: &Metadata) -> bool {
        use std::io::Seek;
        use std::os::unix::fs::MetadataExt;
        let Some(id) = self.regular_id else {
            return false;
        };
        if (meta.dev(), meta.ino()) != id {
            return false;
        }
        // 位置が取れない場合は GNU (lseek が -1 を返し、-1 < サイズ) と同じくエラー扱いにする
        input.stream_position().map_or(true, |pos| pos < meta.len())
    }

    #[cfg(not(unix))]
    fn is_same_file(&self, _input: &mut File, _meta: &Metadata) -> bool {
        false
    }
}

/// コマンド本体。全入力を正常に処理できたら `Ok(true)`。
fn run(opts: Options, utf8: bool) -> Result<bool, Fatal> {
    let mut out = match Output::open() {
        Ok(out) => out,
        Err(e) => {
            fsh_common::report_error(PROG, format!("standard output: {}", io_error_message(&e)));
            return Ok(false);
        }
    };
    let plain = opts.is_plain();
    let mut formatter = format::Formatter::new(format::Config {
        number: opts.number,
        number_nonblank: opts.number_nonblank,
        squeeze_blank: opts.squeeze_blank,
        show_ends: opts.show_ends,
        show_nonprinting: opts.show_nonprinting,
        show_tabs: opts.show_tabs,
    });
    let stdin_only = [OsStr::new("-").to_owned()];
    let files = if opts.files.is_empty() {
        &stdin_only[..]
    } else {
        &opts.files[..]
    };
    // 読み込みバッファはカーネル内コピーが使えない場合だけ確保する
    let mut buf = Vec::new();
    let mut ok = true;

    for name in files {
        let report = |msg: String| {
            fsh_common::report_error(
                PROG,
                format!("{}: {msg}", shell_quote_os(name, Style::IfNeeded, utf8)),
            );
        };
        let mut input = match fsh_common::open_input(name) {
            Ok(Some(f)) => f,
            // Windows のディレクトリ。Unix (読み込み時の EISDIR) と同じメッセージにする
            Ok(None) => {
                report(io_error_message(&fsh_common::is_a_directory()));
                ok = false;
                continue;
            }
            Err(e) => {
                report(io_error_message(&e));
                ok = false;
                continue;
            }
        };
        let meta = if out.needs_input_meta(plain) {
            input.metadata().ok()
        } else {
            None
        };
        if meta
            .as_ref()
            .is_some_and(|m| out.is_same_file(&mut input, m))
        {
            report("input file is output file".to_owned());
            ok = false;
            continue;
        }

        let result = if plain {
            match copy_in_kernel(&input, meta.as_ref(), &out) {
                Outcome::Done => Ok(()),
                Outcome::BrokenPipe => return Err(Fatal::BrokenPipe),
                Outcome::Fallback => copy_plain(&mut input, &mut out.file, &mut buf),
                Outcome::ReadFailed(e) => Err(CopyError::Read(io::Error::from_raw_os_error(e))),
                Outcome::WriteFailed(e) => Err(CopyError::Write(io::Error::from_raw_os_error(e))),
            }
        } else {
            copy_formatted(&mut input, &mut out.file, &mut buf, &mut formatter)
        };
        match result {
            Ok(()) => {}
            Err(CopyError::Read(e)) => {
                report(io_error_message(&e));
                ok = false;
            }
            Err(CopyError::Write(e)) => return Err(e.into()),
        }
    }

    formatter.finish();
    out.file.write_all(formatter.output())?;
    Ok(ok)
}

/// カーネル内でコピーする (Linux だけ)。`meta` は `input` のもの。
fn copy_in_kernel(input: &File, meta: Option<&Metadata>, out: &Output) -> Outcome {
    #[cfg(target_os = "linux")]
    if let Some(meta) = meta {
        return fastcopy::copy_like_gnu_cat((input, meta), (&out.file, out.kind));
    }
    let _ = (input, meta, out);
    Outcome::Fallback
}

/// 1 つの入力のコピー中のエラー。
enum CopyError {
    Read(io::Error),
    Write(io::Error),
}

/// 読み込みバッファを確保する。
fn ensure_buf(buf: &mut Vec<u8>) {
    if buf.is_empty() {
        // `vec!` は calloc で確保するため、mmap で得たゼロのページを memset で
        // 埋め直さずに済む (小さい入力で触らないページをフォールトさせない)
        *buf = vec![0; IN_BUF_SIZE];
    }
}

/// 入力をそのまま出力にコピーする (read/write)。
fn copy_plain(input: &mut File, out: &mut OutFile, buf: &mut Vec<u8>) -> Result<(), CopyError> {
    ensure_buf(buf);
    loop {
        let n = safe_read(input, buf).map_err(CopyError::Read)?;
        if n == 0 {
            return Ok(());
        }
        out.write_all(&buf[..n]).map_err(CopyError::Write)?;
    }
}

/// 入力を整形して出力する。読み込むたびに書き出す (対話的な入力でもすぐに表示される)。
fn copy_formatted(
    input: &mut File,
    out: &mut OutFile,
    buf: &mut Vec<u8>,
    formatter: &mut format::Formatter,
) -> Result<(), CopyError> {
    ensure_buf(buf);
    loop {
        let n = safe_read(input, buf).map_err(CopyError::Read)?;
        if n == 0 {
            return Ok(());
        }
        formatter.process(&buf[..n]);
        out.write_all(formatter.output())
            .map_err(CopyError::Write)?;
        formatter.clear_output();
    }
}
