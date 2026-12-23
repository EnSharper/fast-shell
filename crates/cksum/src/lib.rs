//! `cksum` と `md5sum`・`sha1sum`・`sha224sum`・`sha256sum`・`sha384sum`・`sha512sum`・`b2sum`
//! の共通の実装 (GNU coreutils 9.4 の `digest.c` に当たる)。
//!
//! 各コマンドのバイナリは [`main`] に [`Mode`] を渡して呼ぶだけにする。

mod algo;
mod args;
mod blake2b;
mod check;
mod crc;
mod mode;
mod output;

pub use mode::Mode;

use std::ffi::OsStr;
use std::fs::File;
use std::io;

use algo::{Algo, Hasher};
use args::{ArgError, Command, Options};
use fsh_common::mapread::{for_each_chunk, Mapping};
use fsh_common::out::LineOut;
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, locale, IN_BUF_SIZE};

/// `mode` のコマンドとして動き、終了コードを返す。
pub fn main(mode: Mode) -> i32 {
    // 標準の起動処理が行っていた SIGPIPE の無視を自分で行う (読み手が終了したら EPIPE で静かに終了する)
    fsh_common::signal::ignore_sigpipe();
    let prog = mode.prog();
    let utf8 = locale::ctype_is_utf8();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let cmd = match args::parse(mode, std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(cmd) => cmd,
        Err(ArgError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(prog, &e);
            return 1;
        }
        Err(ArgError::Fatal(lines)) => {
            for line in lines {
                fsh_common::report_error(prog, line);
            }
            return 1;
        }
    };
    let mut out = match fsh_common::stdout_file().map(LineOut::new) {
        Ok(out) => out,
        Err(e) => {
            fsh_common::report_error(prog, io_error_message(&e));
            return 1;
        }
    };
    let ok = match cmd {
        Command::Help => {
            out.write(mode.help().as_bytes());
            true
        }
        Command::Version => {
            out.write(fsh_common::version_text(prog).as_bytes());
            true
        }
        Command::Run(opts) => run(&opts, &mut out, utf8),
    };
    if out.failed() {
        // GNU (close_stdout) と同じく、行ごとの書き込みで失敗していれば原因は表示しない
        // (起動時に標準出力が閉じていた場合は、fclose の失敗の EBADF を付ける)
        fsh_common::report_close_stdout_write_error(prog);
        return 1;
    }
    if ok {
        0
    } else {
        1
    }
}

/// ファイルの読み込みに失敗した理由。
pub(crate) enum DigestError {
    /// `--ignore-missing` で存在しないファイル (何も表示しない)。
    Missing,
    /// エラーを表示した。
    Failed,
}

/// ファイルを読んでダイジェストを計算する状態。
pub(crate) struct Digester {
    prog: &'static str,
    buf: Vec<u8>,
    utf8: bool,
    debug: bool,
    /// `--debug` の CRC の実装の表示を済ませたか。
    debug_shown: bool,
}

impl Digester {
    pub fn new(prog: &'static str, utf8: bool, debug: bool) -> Digester {
        Digester {
            prog,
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
            show_crc_debug(self.prog);
        }
        let mut hasher = Hasher::new(algo, digest_bits);
        // 計算が軽く、カーネルからのコピーが時間の大半を占めるものだけを写像する。他は計算が律速で、
        // 写像しても速くならない
        let mapping = match algo {
            Algo::Crc | Algo::Sysv => Mapping::Allowed,
            _ => Mapping::Never,
        };
        let (length, result) = for_each_chunk(
            &mut file,
            &mut self.buf,
            mapping,
            &mut hasher,
            |hasher, data, _| {
                hasher.update(data);
                data.len()
            },
        );
        if let Err(e) = result {
            self.report(name, &e);
            return Err(DigestError::Failed);
        }
        Ok((hasher.finish(length), length))
    }

    fn report(&self, name: &OsStr, e: &io::Error) {
        fsh_common::report_error(
            self.prog,
            format!(
                "{}: {}",
                shell_quote_os(name, Style::IfNeeded, self.utf8),
                io_error_message(e)
            ),
        );
    }
}

/// `--debug` で CRC の実装を表示する (GNU と同じく x86 系だけ)。
#[cfg_attr(
    not(any(target_arch = "x86", target_arch = "x86_64")),
    expect(unused_variables, reason = "x86 系以外では何も表示しない")
)]
fn show_crc_debug(prog: &str) {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    fsh_common::report_error(
        prog,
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
    let mut digester = Digester::new(opts.mode.prog(), utf8, opts.debug);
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
