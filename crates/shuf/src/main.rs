//! `shuf`: 入力の行をランダムに並べ替えて出力する (GNU coreutils 互換)。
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
mod input;
mod perm;
mod rng;

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;

use args::{Command, Options, ParseError};
use fsh_common::out::Out;
use fsh_common::quote::{shell_quote, Style};
use fsh_common::OutFile;
use fsh_common::{io_error_message, locale, osstr, InFile};
use input::{Lines, ReadError};
use perm::{prefetch, randperm, Idx, PermError};
use rng::{FileRng, OsRng, Rand, RandError};

const PROG: &str = "shuf";

const HELP: &str = "\
Usage: shuf [OPTION]... [FILE]
  or:  shuf -e [OPTION]... [ARG]...
  or:  shuf -i LO-HI [OPTION]...
Write a random permutation of the input lines to standard output.

With no FILE, or when FILE is -, read standard input.

Mandatory arguments to long options are mandatory for short options too.
  -e, --echo                treat each ARG as an input line
  -i, --input-range=LO-HI   treat each number LO through HI as an input line
  -n, --head-count=COUNT    output at most COUNT lines
  -o, --output=FILE         write result to FILE instead of standard output
      --random-source=FILE  get random bytes from FILE
  -r, --repeat              output lines can be repeated
  -z, --zero-terminated     line delimiter is NUL, not newline
      --help        display this help and exit
      --version     output version information and exit

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// 処理を中断する理由。
enum Fatal {
    /// まだ表示していないエラーメッセージ (終了コード 1)。
    Msg(String),
    /// 表示済みのエラー (終了コード 1)。
    Reported,
    /// 書き込みエラー。
    Write(io::Error),
}

impl From<io::Error> for Fatal {
    fn from(e: io::Error) -> Self {
        Fatal::Write(e)
    }
}

impl From<RandError> for Fatal {
    fn from(e: RandError) -> Self {
        Fatal::Msg(e.0)
    }
}

impl From<PermError> for Fatal {
    fn from(e: PermError) -> Self {
        match e {
            PermError::Rand(e) => Fatal::Msg(e.0),
            PermError::NoMemory => Fatal::Msg("memory exhausted".into()),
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
    let utf8 = locale::ctype_is_utf8();
    let opts = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(Command::Run(opts)) => opts,
        Ok(cmd) => {
            let text = if cmd == Command::Help {
                HELP.to_owned()
            } else {
                fsh_common::version_text(PROG)
            };
            let file = match fsh_common::stdout_file() {
                Ok(file) => file,
                Err(e) => {
                    let msg = format!("standard output: {}", io_error_message(&e));
                    fsh_common::report_error(PROG, msg);
                    return 1;
                }
            };
            let mut out = Out::new(PROG, file);
            let r = out.write(text.as_bytes()).map_err(Fatal::Write);
            return exit_code(finish_output(out, r));
        }
        Err(ParseError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
        Err(ParseError::Fatal(msg)) => {
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };

    // 使い方の誤り
    let usage_error = if opts.echo && opts.range.is_some() {
        Some("cannot combine -e and -i options".to_owned())
    } else if (opts.range.is_some() && !opts.operands.is_empty())
        || (opts.range.is_none() && !opts.echo && opts.operands.len() > 1)
    {
        let extra = &opts.operands[usize::from(opts.range.is_none())];
        Some(format!(
            "extra operand {}",
            fsh_common::quote::locale_quote_bytes(&osstr::to_bytes(extra), utf8)
        ))
    } else {
        None
    };
    if let Some(msg) = usage_error {
        fsh_common::getopt::report_usage_error(PROG, &fsh_common::getopt::UsageError(msg));
        return 1;
    }

    exit_code(run(opts, utf8))
}

/// 処理の結果から終了コードを決める (エラーなら表示する)。
fn exit_code(r: Result<(), Fatal>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(Fatal::Msg(msg)) => {
            fsh_common::report_error(PROG, msg);
            1
        }
        Err(Fatal::Reported) => 1,
        Err(Fatal::Write(e)) => write_error(&e),
    }
}

/// 書き込みエラーを報告する。読み手が終了した (EPIPE) なら静かに終える。
fn write_error(e: &io::Error) -> i32 {
    if fsh_common::report_write_failure(PROG, e) {
        1
    } else {
        0
    }
}

/// `quotef` (必要なときだけシェル形式で引用する)。
fn quotef(name: &OsStr, utf8: bool) -> String {
    shell_quote(&osstr::to_bytes(name), Style::IfNeeded, utf8)
}

/// 入力。
enum Input {
    /// 行の並び (ファイル・標準入力・`-e`)。
    Lines(Lines),
    /// `-i LO-HI` の数。
    Range { lo: usize },
    /// 大きな入力から `-n` 行だけ選ぶ (reservoir sampling)。読み込みは乱数源を
    /// 開いてから行う (GNU と同じ順序)。
    Reservoir(Option<InFile>),
    /// 読み込まない (`-n 0`)。
    Nothing,
}

/// GNU が reservoir sampling を使う入力の大きさの下限 (`RESERVOIR_MIN_INPUT`)。
const RESERVOIR_MIN_INPUT: u64 = 8192 * 1024;

fn run(opts: Options, utf8: bool) -> Result<(), Fatal> {
    let head = opts.head;
    let (input, n_lines) = if head == 0 {
        (Input::Nothing, 0)
    } else if opts.echo {
        let lines = Lines::from_args(&opts.operands, opts.eol);
        let n = lines.len();
        (Input::Lines(lines), n)
    } else if let Some((lo, hi)) = opts.range {
        (Input::Range { lo }, hi.wrapping_sub(lo).wrapping_add(1))
    } else {
        let name = opts
            .operands
            .first()
            .cloned()
            .unwrap_or_else(|| OsString::from("-"));
        let file = match fsh_common::open_input(&name) {
            Ok(f) => f,
            Err(e) => {
                return Err(Fatal::Msg(format!(
                    "{}: {}",
                    quotef(&name, utf8),
                    io_error_message(&e)
                )))
            }
        };
        if opts.repeat
            || head == usize::MAX
            || input::size_hint(file.as_deref()) <= RESERVOIR_MIN_INPUT
        {
            let lines = Lines::read(file, opts.eol).map_err(|e| match e {
                ReadError::Io(e) => Fatal::Msg(format!("read error: {}", io_error_message(&e))),
                ReadError::NoMemory => Fatal::Msg("memory exhausted".into()),
            })?;
            let n = lines.len();
            (Input::Lines(lines), n)
        } else {
            (Input::Reservoir(file), usize::MAX)
        }
    };

    // 出力する行数 (入力が少なければ減る)
    let ahead = if opts.repeat || head < n_lines {
        head
    } else {
        n_lines
    };
    let reservoir = matches!(input, Input::Reservoir(_));
    // GNU は必要な乱数が 0 バイトなら乱数源を開かない
    let needs_random = reservoir || opts.repeat || ahead != 0;
    let job = Job {
        opts: &opts,
        utf8,
        input,
        n_lines,
        ahead,
    };
    if !needs_random {
        return job.run(&mut OsRng::unseeded());
    }
    match &opts.random_source {
        Some(name) => match FileRng::open(name.clone(), utf8) {
            Ok(mut rng) => job.run(&mut rng),
            Err(e) => Err(Fatal::Msg(format!(
                "{}: {}",
                quotef(name, utf8),
                io_error_message(&e)
            ))),
        },
        None => job.run(&mut OsRng::new()),
    }
}

/// 乱数源を決めた後の処理。
struct Job<'a> {
    opts: &'a Options,
    utf8: bool,
    input: Input,
    n_lines: usize,
    ahead: usize,
}

impl Job<'_> {
    fn run<R: Rand>(self, rng: &mut R) -> Result<(), Fatal> {
        let Job {
            opts,
            utf8,
            input,
            mut n_lines,
            mut ahead,
        } = self;
        let eol = opts.eol;
        let input = match input {
            Input::Reservoir(file) => {
                let lines = input::reservoir(file, eol, ahead, rng)?;
                n_lines = lines.len();
                ahead = n_lines;
                Input::Lines(lines)
            }
            other => other,
        };

        let big = n_lines > u32::MAX as usize;
        enum Perm {
            Small(Vec<u32>),
            Big(Vec<usize>),
        }
        let perm = if opts.repeat {
            None
        } else if big {
            Some(Perm::Big(randperm(rng, ahead, n_lines)?))
        } else {
            Some(Perm::Small(randperm(rng, ahead, n_lines)?))
        };

        let file = match &opts.output {
            Some(name) => File::create(name).map(OutFile::from).map_err(|e| {
                Fatal::Msg(format!("{}: {}", quotef(name, utf8), io_error_message(&e)))
            })?,
            None => fsh_common::stdout_file()
                .map_err(|e| Fatal::Msg(format!("standard output: {}", io_error_message(&e))))?,
        };
        if opts.output.is_some() {
            fsh_common::closeout::ignore_stdout();
        }
        let mut out = Out::new(PROG, file);

        let r = match (&input, perm) {
            (_, None) => {
                if opts.head == 0 {
                    Ok(())
                } else if n_lines == 0 {
                    Err(Fatal::Msg("no lines to repeat".into()))
                } else {
                    match &input {
                        Input::Range { lo } => {
                            repeat_numbers(&mut out, rng, ahead, *lo, n_lines as u64, eol)
                        }
                        Input::Lines(lines) => repeat_lines(&mut out, rng, ahead, lines),
                        _ => Ok(()),
                    }
                }
            }
            (Input::Range { lo }, Some(Perm::Small(v))) => write_numbers(&mut out, *lo, &v, eol),
            (Input::Range { lo }, Some(Perm::Big(v))) => write_numbers(&mut out, *lo, &v, eol),
            (Input::Lines(lines), Some(Perm::Small(v))) => write_lines(&mut out, lines, &v),
            (Input::Lines(lines), Some(Perm::Big(v))) => write_lines(&mut out, lines, &v),
            _ => Ok(()),
        };
        finish_output(out, r)
    }
}

/// 出力を書き出す。乱数源のエラーなどは、溜めた出力を書き出してから表示する
/// (GNU の `error()` が `stdout` を `fflush` するのと同じ)。
fn finish_output(mut out: Out, r: Result<(), Fatal>) -> Result<(), Fatal> {
    match r {
        Ok(()) => out.close().map_err(Fatal::Write),
        Err(Fatal::Msg(msg)) => {
            out.report_error(msg);
            Err(Fatal::Reported)
        }
        Err(e) => Err(e),
    }
}

/// 順列の順に行を書く。
fn write_lines<T: Idx>(out: &mut Out, lines: &Lines, perm: &[T]) -> Result<(), Fatal> {
    const AHEAD1: usize = 16;
    const AHEAD2: usize = 8;
    let data = lines.data();
    let starts = lines.starts();
    for (i, &k) in perm.iter().enumerate() {
        // 行の位置と行の中身を 2 段階で先読みする
        if let Some(&p) = perm.get(i + AHEAD1) {
            prefetch(starts.as_ptr().wrapping_add(p.to_usize()));
        }
        if let Some(&p) = perm.get(i + AHEAD2) {
            prefetch(data.as_ptr().wrapping_add(starts[p.to_usize()]));
        }
        let k = k.to_usize();
        out.write_range(data, starts[k], starts[k + 1])?;
    }
    Ok(())
}

/// 行をランダムに `count` 回選んで書く (`-r`)。
fn repeat_lines<R: Rand>(
    out: &mut Out,
    rng: &mut R,
    count: usize,
    lines: &Lines,
) -> Result<(), Fatal> {
    let data = lines.data();
    let starts = lines.starts();
    let n = lines.len() as u64;
    for _ in 0..count {
        let k = rng.choose(n)? as usize;
        out.write_range(data, starts[k], starts[k + 1])?;
    }
    Ok(())
}

/// 順列の順に `lo + 添字` を書く (`-i`)。
fn write_numbers<T: Idx>(out: &mut Out, lo: usize, perm: &[T], eol: u8) -> Result<(), Fatal> {
    let mut buf = NumBuf::new();
    for &k in perm {
        out.write(buf.format((lo + k.to_usize()) as u64, eol))?;
    }
    Ok(())
}

/// `lo..lo + range` からランダムに `count` 回選んで書く (`-r -i`)。
fn repeat_numbers<R: Rand>(
    out: &mut Out,
    rng: &mut R,
    count: usize,
    lo: usize,
    range: u64,
    eol: u8,
) -> Result<(), Fatal> {
    let mut buf = NumBuf::new();
    for _ in 0..count {
        let k = rng.choose(range)?;
        out.write(buf.format(lo as u64 + k, eol))?;
    }
    Ok(())
}

/// 10 進数の整形用のバッファ。
struct NumBuf([u8; 24]);

impl NumBuf {
    fn new() -> Self {
        NumBuf([0; 24])
    }

    /// `n` の 10 進表記と `eol` を返す。
    #[inline]
    fn format(&mut self, mut n: u64, eol: u8) -> &[u8] {
        const DIGITS: &[u8; 200] = b"0001020304050607080910111213141516171819\
2021222324252627282930313233343536373839\
4041424344454647484950515253545556575859\
6061626364656667686970717273747576777879\
8081828384858687888990919293949596979899";
        let buf = &mut self.0;
        let mut i = buf.len() - 1;
        buf[i] = eol;
        while n >= 100 {
            let d = (n % 100) as usize * 2;
            n /= 100;
            i -= 2;
            buf[i..i + 2].copy_from_slice(&DIGITS[d..d + 2]);
        }
        if n >= 10 {
            let d = n as usize * 2;
            i -= 2;
            buf[i..i + 2].copy_from_slice(&DIGITS[d..d + 2]);
        } else {
            i -= 1;
            buf[i] = b'0' + n as u8;
        }
        &buf[i..]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn num_format() {
        let mut b = NumBuf::new();
        for n in [0u64, 7, 10, 99, 100, 12345, u64::MAX] {
            assert_eq!(b.format(n, b'\n'), format!("{n}\n").as_bytes());
        }
        assert_eq!(b.format(42, 0), b"42\0");
    }
}
