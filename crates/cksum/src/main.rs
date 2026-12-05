//! `cksum`: ファイルのチェックサム・ダイジェストを計算・検証する (GNU coreutils 互換)。

mod algo;
mod args;
mod check;
mod crc;
mod output;

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read};
use std::process::ExitCode;

use algo::{Algo, Hasher};
use args::{ArgError, Command, Options};
use fsh_common::out::LineOut;
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, locale, IN_BUF_SIZE};

const PROG: &str = "cksum";

const HELP: &str = "\
Usage: cksum [OPTION]... [FILE]...
Print or verify checksums.
By default use the 32 bit CRC algorithm.

With no FILE, or when FILE is -, read standard input.

Mandatory arguments to long options are mandatory for short options too.
  -a, --algorithm=TYPE  select the digest type to use.  See DIGEST below.
      --base64          emit base64-encoded digests, not hexadecimal
  -c, --check           read checksums from the FILEs and check them
  -l, --length=BITS     digest length in bits; must not exceed the max for
                          the blake2 algorithm and must be a multiple of 8
      --raw             emit a raw binary digest, not hexadecimal
      --tag             create a BSD-style checksum (the default)
      --untagged        create a reversed style checksum, without digest type
  -z, --zero            end each output line with NUL, not newline,
                          and disable file name escaping

The following five options are useful only when verifying checksums:
      --ignore-missing  don't fail or report status for missing files
      --quiet           don't print OK for each successfully verified file
      --status          don't output anything, status code shows success
      --strict          exit non-zero for improperly formatted checksum lines
  -w, --warn            warn about improperly formatted checksum lines

      --debug           indicate which implementation used
      --help        display this help and exit
      --version     output version information and exit

DIGEST determines the digest algorithm and default output format:
  sysv      (equivalent to sum -s)
  bsd       (equivalent to sum -r)
  crc       (equivalent to cksum)
  md5       (equivalent to md5sum)
  sha1      (equivalent to sha1sum)
  sha224    (equivalent to sha224sum)
  sha256    (equivalent to sha256sum)
  sha384    (equivalent to sha384sum)
  sha512    (equivalent to sha512sum)
  blake2b   (equivalent to b2sum)
  sm3       (only available through cksum)

When checking, the input should be a former output of this program,
or equivalent standalone program.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

fn main() -> ExitCode {
    let utf8 = locale::ctype_is_utf8();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let cmd = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(cmd) => cmd,
        Err(ArgError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return ExitCode::FAILURE;
        }
        Err(ArgError::Fatal(lines)) => {
            for line in lines {
                fsh_common::report_error(PROG, line);
            }
            return ExitCode::FAILURE;
        }
    };
    let mut out = match fsh_common::stdout_file().map(LineOut::new) {
        Ok(out) => out,
        Err(e) => {
            fsh_common::report_error(PROG, io_error_message(&e));
            return ExitCode::FAILURE;
        }
    };
    let ok = match cmd {
        Command::Help => {
            out.write(HELP.as_bytes());
            true
        }
        Command::Version => {
            out.write(format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes());
            true
        }
        Command::Run(opts) => run(&opts, &mut out, utf8),
    };
    if out.failed() {
        // GNU (close_stdout) と同じく、行ごとの書き込みで失敗していれば原因は表示しない
        fsh_common::report_error(PROG, "write error");
        return ExitCode::FAILURE;
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// ファイルの読み込みに失敗した理由。
pub enum DigestError {
    /// `--ignore-missing` で存在しないファイル (何も表示しない)。
    Missing,
    /// エラーを表示した。
    Failed,
}

/// ファイルを読んでダイジェストを計算する状態。
pub struct Digester {
    buf: Vec<u8>,
    utf8: bool,
    debug: bool,
    /// `--debug` の CRC の実装の表示を済ませたか。
    debug_shown: bool,
}

impl Digester {
    pub fn new(utf8: bool, debug: bool) -> Digester {
        Digester {
            buf: vec![0; IN_BUF_SIZE],
            utf8,
            debug,
            debug_shown: false,
        }
    }

    /// `name` (`-` は標準入力) を読み、(結果, バイト数) を返す。
    ///
    /// エラーは GNU と同じ形式で表示する。`ignore_missing` なら存在しないファイルは
    /// 表示せずに [`DigestError::Missing`] を返す。
    pub fn digest_file(
        &mut self,
        name: &OsStr,
        algo: Algo,
        digest_bits: u64,
        ignore_missing: bool,
    ) -> Result<(algo::Output, u64), DigestError> {
        let file = if name == "-" {
            fsh_common::stdin_file()
        } else {
            File::open(name)
        };
        let mut file = match file {
            Ok(f) => f,
            Err(e) => {
                if ignore_missing && e.kind() == io::ErrorKind::NotFound {
                    return Err(DigestError::Missing);
                }
                self.report(name, &e);
                return Err(DigestError::Failed);
            }
        };
        if algo == Algo::Crc && self.debug && !self.debug_shown {
            self.debug_shown = true;
            show_crc_debug();
        }
        let mut hasher = Hasher::new(algo, digest_bits);
        let mut length = 0u64;
        loop {
            match file.read(&mut self.buf) {
                Ok(0) => break,
                Ok(n) => {
                    hasher.update(&self.buf[..n]);
                    length += n as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    self.report(name, &e);
                    return Err(DigestError::Failed);
                }
            }
        }
        Ok((hasher.finish(length), length))
    }

    fn report(&self, name: &OsStr, e: &io::Error) {
        fsh_common::report_error(
            PROG,
            format!(
                "{}: {}",
                shell_quote_os(name, Style::IfNeeded, self.utf8),
                io_error_message(e)
            ),
        );
    }
}

/// `--debug` で CRC の実装を表示する (GNU と同じく x86 系だけ)。
fn show_crc_debug() {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    fsh_common::report_error(
        PROG,
        if crc::detect().is_pclmul() {
            "using pclmul hardware support"
        } else {
            "pclmul support not detected"
        },
    );
}

fn run(opts: &Options, out: &mut LineOut, utf8: bool) -> bool {
    let stdin_only = [OsStr::new("-").to_owned()];
    let files = if opts.files.is_empty() {
        &stdin_only[..]
    } else {
        &opts.files[..]
    };
    let mut digester = Digester::new(utf8, opts.debug);
    if opts.check {
        let mut checker = check::Checker::new(opts, utf8);
        let mut ok = true;
        for file in files {
            ok &= checker.check_file(file, &mut digester, out);
        }
        return ok;
    }
    let mut ok = true;
    let mut line = Vec::new();
    for file in files {
        match digester.digest_file(file, opts.algo, opts.digest_bits, false) {
            Ok((result, length)) => {
                line.clear();
                output::format_result(&mut line, opts, file, &result, length);
                out.write(&line);
            }
            Err(_) => ok = false,
        }
    }
    ok
}
