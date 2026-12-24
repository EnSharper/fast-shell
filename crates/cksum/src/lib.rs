//! `cksum` と `md5sum`・`sha1sum`・`sha224sum`・`sha256sum`・`sha384sum`・`sha512sum`・`b2sum`
//! の共通の実装 (GNU coreutils 9.4 の `digest.c` に当たる)。
//!
//! 各コマンドのバイナリは [`main`] に [`Mode`] を渡して呼ぶだけにする。

mod algo;
mod args;
mod check;
mod crc;
mod mode;
mod output;
mod parallel;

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
use parallel::{Digested, Target};
use std::borrow::Cow;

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
#[derive(Debug)]
pub(crate) enum DigestError {
    /// 開けない。
    Open(io::Error),
    /// 開いた後の読み込みに失敗した。
    Read(io::Error),
}

impl DigestError {
    /// GNU と同じ形式で表示する。
    pub fn report(&self, prog: &str, name: &OsStr, utf8: bool) {
        let (DigestError::Open(e) | DigestError::Read(e)) = self;
        fsh_common::report_error(
            prog,
            format!(
                "{}: {}",
                shell_quote_os(name, Style::IfNeeded, utf8),
                io_error_message(e)
            ),
        );
    }
}

/// ファイルを読んでダイジェストを計算する状態。
pub(crate) struct Digester {
    prog: &'static str,
    /// 読み込みのバッファ。[`Digester::try_clone`] で作ったものは、最初に使うときに長さを増やす。
    buf: Vec<u8>,
    /// `--debug` の CRC の実装の表示がまだか。
    debug: bool,
}

impl Digester {
    pub fn new(prog: &'static str, debug: bool) -> Digester {
        Digester {
            prog,
            buf: vec![0; IN_BUF_SIZE],
            debug,
        }
    }

    /// 別のスレッドで使うものを作る。バッファを確保できなければ `None`。
    fn try_clone(&self) -> Option<Digester> {
        let mut buf = Vec::new();
        buf.try_reserve_exact(IN_BUF_SIZE).ok()?;
        Some(Digester {
            prog: self.prog,
            buf,
            debug: false,
        })
    }

    /// `--debug` の表示がまだか。
    fn debug(&self) -> bool {
        self.debug
    }

    /// `target` のファイル (`-` は標準入力) を開いて読み、(結果, バイト数) を返す。
    fn digest(&mut self, target: &Target<'_>) -> Digested {
        let file = if *target.name == *"-" {
            fsh_common::stdin_file()
        } else {
            File::open(&target.name)
        };
        let mut file = file.map_err(DigestError::Open)?;
        if target.algo == Algo::Crc && std::mem::take(&mut self.debug) {
            show_crc_debug(self.prog);
        }
        self.digest_open(&mut file, target.algo, target.digest_bits)
            .map_err(DigestError::Read)
    }

    /// 開いたファイルを終わりまで読み、(結果, バイト数) を返す。
    fn digest_open(
        &mut self,
        file: &mut File,
        algo: Algo,
        digest_bits: u64,
    ) -> io::Result<(algo::Output, u64)> {
        // 確保は済んでいる
        self.buf.resize(IN_BUF_SIZE, 0);
        let mut hasher = Hasher::new(algo, digest_bits);
        // 計算が軽く、カーネルからのコピーが時間の大半を占めるものだけを写像する。他は計算が律速で、
        // 写像しても速くならない
        let mapping = match algo {
            Algo::Crc | Algo::Sysv => Mapping::Allowed,
            _ => Mapping::Never,
        };
        let (length, result) = for_each_chunk(
            file,
            &mut self.buf,
            mapping,
            &mut hasher,
            |hasher, data, _| {
                hasher.update(data);
                data.len()
            },
        );
        result?;
        Ok((hasher.finish(length), length))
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
    let prog = opts.mode.prog();
    let mut digester = Digester::new(prog, opts.debug && opts.algo == Algo::Crc);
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
    let target = |i: usize| {
        Some(Target {
            name: Cow::Borrowed(files[i].as_os_str()),
            algo: opts.algo,
            digest_bits: opts.digest_bits,
        })
    };
    parallel::run(
        files.len(),
        target,
        &mut digester,
        |i, result| match result {
            Some(Ok((result, length))) => {
                line.clear();
                output::format_result(&mut line, opts, &files[i], &result, length);
                out.write(&line);
            }
            Some(Err(e)) => {
                e.report(prog, &files[i], utf8);
                ok = false;
            }
            None => {}
        },
    );
    ok
}
