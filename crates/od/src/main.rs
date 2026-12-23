//! `od`: ファイルを 8 進数などの形式でダンプする (GNU coreutils 互換)。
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
mod dump;
mod float;
mod input;
mod output;
mod spec;

use std::ffi::OsString;

use args::{ArgError, Command, Options, Radix};
use dump::{AddrFmt, Config};
use fsh_common::{io_error_message, locale};
use input::Input;
use output::{Fatal, Output};

const PROG: &str = "od";

const HELP: &str = "\
Usage: od [OPTION]... [FILE]...
  or:  od [-abcdfilosx]... [FILE] [[+]OFFSET[.][b]]
  or:  od --traditional [OPTION]... [FILE] [[+]OFFSET[.][b] [+][LABEL][.][b]]

Write an unambiguous representation, octal bytes by default,
of FILE to standard output.  With more than one FILE argument,
concatenate them in the listed order to form the input.

With no FILE, or when FILE is -, read standard input.

If first and second call formats both apply, the second format is assumed
if the last operand begins with + or (if there are 2 operands) a digit.
An OFFSET operand means -j OFFSET.  LABEL is the pseudo-address
at first byte printed, incremented when dump is progressing.
For OFFSET and LABEL, a 0x or 0X prefix indicates hexadecimal;
suffixes may be . for octal and b for multiply by 512.

Mandatory arguments to long options are mandatory for short options too.
  -A, --address-radix=RADIX   output format for file offsets; RADIX is one
                                of [doxn], for Decimal, Octal, Hex or None
      --endian={big|little}   swap input bytes according the specified order
  -j, --skip-bytes=BYTES      skip BYTES input bytes first
  -N, --read-bytes=BYTES      limit dump to BYTES input bytes
  -S BYTES, --strings[=BYTES]  show only NUL terminated strings
                                of at least BYTES (3) printable characters
  -t, --format=TYPE           select output format or formats
  -v, --output-duplicates     do not use * to mark line suppression
  -w[BYTES], --width[=BYTES]  output BYTES bytes per output line;
                                32 is implied when BYTES is not specified
      --traditional           accept arguments in third form above
      --help        display this help and exit
      --version     output version information and exit


Traditional format specifications may be intermixed; they accumulate:
  -a   same as -t a,  select named characters, ignoring high-order bit
  -b   same as -t o1, select octal bytes
  -c   same as -t c,  select printable characters or backslash escapes
  -d   same as -t u2, select unsigned decimal 2-byte units
  -f   same as -t fF, select floats
  -i   same as -t dI, select decimal ints
  -l   same as -t dL, select decimal longs
  -o   same as -t o2, select octal 2-byte units
  -s   same as -t d2, select decimal 2-byte units
  -x   same as -t x2, select hexadecimal 2-byte units


TYPE is made up of one or more of these specifications:
  a          named character, ignoring high-order bit
  c          printable character or backslash escape
  d[SIZE]    signed decimal, SIZE bytes per integer
  f[SIZE]    floating point, SIZE bytes per float
  o[SIZE]    octal, SIZE bytes per integer
  u[SIZE]    unsigned decimal, SIZE bytes per integer
  x[SIZE]    hexadecimal, SIZE bytes per integer

SIZE is a number.  For TYPE in [doux], SIZE may also be C for
sizeof(char), S for sizeof(short), I for sizeof(int) or L for
sizeof(long).  If TYPE is f, SIZE may also be F for sizeof(float), D
for sizeof(double) or L for sizeof(long double).

Adding a z suffix to any type displays printable characters at the end of
each output line.


BYTES is hex with 0x or 0X prefix, and may have a multiplier suffix:
  b    512
  KB   1000
  K    1024
  MB   1000*1000
  M    1024*1024
and so on for G, T, P, E, Z, Y, R, Q.
Binary prefixes can be used, too: KiB=K, MiB=M, and so on.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// 終了のしかた。
enum Exit {
    /// 終了コード 1 で終了する (メッセージは出力済み)。
    Failure,
    /// `od: MSG` を出して終了コード 1 で終了する。
    Fatal(Vec<u8>),
    /// 出力のエラー。
    Output(Fatal),
}

impl From<Fatal> for Exit {
    fn from(f: Fatal) -> Exit {
        Exit::Output(f)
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
        Ok(Command::Help) => return print_and_exit(HELP.as_bytes()),
        Ok(Command::Version) => {
            let v = fsh_common::version_text(PROG);
            return print_and_exit(v.as_bytes());
        }
        Err(e) => return report_arg_error(&e),
    };
    let mut out = match fsh_common::stdout_file() {
        Ok(file) => Output::new(file),
        Err(e) => {
            fsh_common::report_error(PROG, format!("standard output: {}", io_error_message(&e)));
            return 1;
        }
    };
    let result = match run(opts, &mut out, utf8) {
        Ok(ok) => out.flush().map(|()| ok).map_err(Exit::Output),
        Err(e) => {
            // GNU は error() で終了する際も、それまでの出力を書き出す
            match out.flush() {
                Ok(()) => Err(e),
                Err(f) => Err(Exit::Output(f)),
            }
        }
    };
    match result {
        Ok(true) => 0,
        Ok(false) | Err(Exit::Failure) => 1,
        Err(Exit::Fatal(msg)) => {
            fsh_common::report_error_bytes(PROG, &msg);
            1
        }
        // `od ... | head` のように読み手が先に終了した場合は静かに終了する
        Err(Exit::Output(Fatal::BrokenPipe)) => 0,
        Err(Exit::Output(Fatal::Write(e))) => {
            fsh_common::report_write_error(PROG, &e);
            1
        }
    }
}

/// `--help` / `--version` の出力。
fn print_and_exit(text: &[u8]) -> i32 {
    let mut out = match fsh_common::stdout_file() {
        Ok(file) => Output::new(file),
        Err(_) => return 1,
    };
    out.buf.extend_from_slice(text);
    match out.flush() {
        Ok(()) | Err(Fatal::BrokenPipe) => 0,
        Err(Fatal::Write(e)) => {
            fsh_common::report_write_error(PROG, &e);
            1
        }
    }
}

fn report_arg_error(e: &ArgError) -> i32 {
    print_arg_error(e);
    1
}

/// 引数のエラーを表示する (`ArgError::Abort` なら異常終了する)。
fn print_arg_error(e: &ArgError) {
    match e {
        ArgError::Usage(u) => fsh_common::getopt::report_usage_error(PROG, u),
        ArgError::Fatal(msg) => fsh_common::report_error_bytes(PROG, msg),
        ArgError::Abort => std::process::abort(),
    }
}

/// コマンド本体。読み込みエラー等が無ければ `Ok(true)`。
fn run(opts: Options, out: &mut Output, utf8: bool) -> Result<bool, Exit> {
    if opts.format_error {
        return Err(Exit::Failure);
    }
    if opts.strings.is_some() && !opts.specs.is_empty() {
        return Err(Exit::Fatal(
            b"no type may be specified when dumping strings".to_vec(),
        ));
    }
    let operands = match args::resolve_operands(opts.files, opts.modern, opts.traditional, utf8) {
        Ok(o) => o,
        Err(e) => {
            print_arg_error(&e);
            return Err(Exit::Failure);
        }
    };
    let skip = operands.skip.unwrap_or(opts.skip);
    let end = match opts.limit {
        Some(limit) => match skip.checked_add(limit) {
            Some(end) => Some(end),
            None => {
                return Err(Exit::Fatal(
                    b"skip-bytes + read-bytes is too large".to_vec(),
                ));
            }
        },
        None => None,
    };
    let mut specs = opts.specs;
    if specs.is_empty() {
        let _ = spec::decode_format_string(b"oS", &mut specs, utf8);
    }
    let files = if operands.files.is_empty() {
        vec![OsString::from("-")]
    } else {
        operands.files
    };

    let mut input = Input::new(files, utf8);
    input.open_next_file();
    let mut ok = !input.take_error();
    if !input.is_open() {
        return Ok(false);
    }
    if input.skip(skip).is_err() {
        return Err(Exit::Fatal(
            b"cannot skip past end of combined input".to_vec(),
        ));
    }
    ok &= !input.take_error();

    let addr = match (opts.radix, operands.pseudo_start) {
        (Radix::None, None) => AddrFmt::None,
        (Radix::Std { base, pad }, None) => AddrFmt::Std { base, pad },
        (Radix::None, Some(_)) => AddrFmt::Paren,
        (Radix::Std { base, pad }, Some(start)) => AddrFmt::Label {
            base,
            pad,
            offset: start.wrapping_sub(skip),
        },
    };

    let lcm = dump::lcm_of(&specs);
    let bytes_per_block = match opts.width {
        Some(w) => {
            if w as u64 % lcm as u64 == 0 {
                usize::try_from(w).unwrap_or(usize::MAX)
            } else {
                fsh_common::report_error(
                    PROG,
                    format!("warning: invalid width {w}; using {lcm} instead"),
                );
                lcm
            }
        }
        None if lcm < 16 => lcm * (16 / lcm),
        None => lcm,
    };
    let cfg = Config {
        layouts: dump::layouts(&specs, bytes_per_block),
        bytes_per_block,
        addr,
        abbreviate: opts.abbreviate,
        big_endian: opts.big_endian,
        start: skip,
        end,
    };
    input.set_limit(opts.limit);

    let memory_exhausted = || Exit::Fatal(b"memory exhausted".to_vec());
    let ok = if let Some(string_min) = opts.strings {
        let mut probe: Vec<u8> = Vec::new();
        let want = usize::try_from(string_min.max(100)).map_err(|_| memory_exhausted())?;
        probe
            .try_reserve_exact(want)
            .map_err(|_| memory_exhausted())?;
        drop(probe);
        dump::dump_strings(&cfg, string_min, &mut input, out)? && ok
    } else {
        let alloc = || -> Result<Vec<u8>, Exit> {
            // 確保できるかを先に確かめ、実際の確保は `vec![0; n]` (calloc 相当) で行う
            // (巨大な `-w` でも 0 で埋めるために全ページを触らない)
            Vec::<u8>::new()
                .try_reserve_exact(bytes_per_block)
                .map_err(|_| memory_exhausted())?;
            Ok(vec![0; bytes_per_block])
        };
        let blocks = [alloc()?, alloc()?, alloc()?];
        dump::dump(&cfg, &mut input, out, blocks)? && ok
    };
    input.finish();
    Ok(ok)
}
