//! `shred`: ファイルを繰り返し上書きして、中身の復元を難しくする (GNU coreutils 互換)。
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
mod pattern;
mod rng;
#[cfg(unix)]
#[path = "sys_unix.rs"]
mod sys;
#[cfg(windows)]
#[path = "sys_windows.rs"]
mod sys;

use std::ffi::OsStr;
use std::fs::File;
use std::io;

use args::{ArgError, Command, Options, Remove};
use fsh_common::human::{human_readable, AUTOSCALE, B, BASE_1024, FLOOR, SI};
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};
use rng::{RandError, Rng};

const PROG: &str = "shred";

const HELP: &str = "\
Usage: shred [OPTION]... FILE...
Overwrite the specified FILE(s) repeatedly, in order to make it harder
for even very expensive hardware probing to recover the data.

If FILE is -, shred standard output.

Mandatory arguments to long options are mandatory for short options too.
  -f, --force    change permissions to allow writing if necessary
  -n, --iterations=N  overwrite N times instead of the default (3)
      --random-source=FILE  get random bytes from FILE
  -s, --size=N   shred this many bytes (suffixes like K, M, G accepted)
  -u             deallocate and remove file after overwriting
      --remove[=HOW]  like -u but give control on HOW to delete;  See below
  -v, --verbose  show progress
  -x, --exact    do not round file sizes up to the next full block;
                   this is the default for non-regular files
  -z, --zero     add a final overwrite with zeros to hide shredding
      --help        display this help and exit
      --version     output version information and exit

Delete FILE(s) if --remove (-u) is specified.  The default is not to remove
the files because it is common to operate on device files like /dev/hda,
and those files usually should not be removed.
The optional HOW parameter indicates how to remove a directory entry:
'unlink' => use a standard unlink call.
'wipe' => also first obfuscate bytes in the name.
'wipesync' => also sync each obfuscated byte to the device.
The default mode is 'wipesync', but note it can be expensive.

CAUTION: shred assumes the file system and hardware overwrite data in place.
Although this is common, many platforms operate otherwise.  Also, backups
and mirrors may contain unremovable copies that will let a shredded file
be recovered later.  See the GNU coreutils manual for details.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// ファイルの種類 (`fstat` の `st_mode` から必要な区別だけ)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Regular,
    /// 端末 (`S_ISCHR` かつ `isatty`)。
    Tty,
    /// 端末以外の文字デバイス。
    Char,
    Fifo,
    Socket,
    /// ブロックデバイス等。
    Other,
}

/// `fstat` の結果のうち使うもの。
#[derive(Clone, Copy, Debug)]
pub struct FileInfo {
    pub kind: FileKind,
    /// `st_size`。
    pub size: i64,
    /// gnulib の `ST_BLKSIZE`。
    pub blksize: i64,
}

/// 処理を打ち切る致命的なエラー (GNU が `error (EXIT_FAILURE, ...)` や `xalloc_die` で終了する場合)。
#[derive(Debug)]
struct Fatal(String);

impl From<RandError> for Fatal {
    fn from(e: RandError) -> Self {
        Fatal(e.0)
    }
}

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    run()
}

/// コマンド本体。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let text = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(Command::Run(opts)) => return shred_all(opts, utf8),
        Ok(Command::Help) => HELP.to_owned(),
        Ok(Command::Version) => format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")),
        Err(ArgError::Usage(msg)) => {
            fsh_common::getopt::report_usage_error(PROG, &fsh_common::getopt::UsageError(msg));
            return 1;
        }
        Err(ArgError::Fatal(msg)) => {
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };
    fsh_common::signal::ignore_sigpipe();
    // GNU の close_stdout と同じく、書き込みに失敗したら終了コード 1
    match fsh_common::write_stdout(text.as_bytes()) {
        Ok(()) => 0,
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

/// エラーメッセージ用にファイル名を引用する (gnulib の `quotef`)。
fn quotef(name: &OsStr, utf8: bool) -> String {
    shell_quote_os(name, Style::IfNeeded, utf8)
}

fn report(msg: impl std::fmt::Display) {
    fsh_common::report_error(PROG, msg);
}

/// `qname: what: <errno の文言>` を表示する。
fn report_errno(qname: &str, what: &str, e: &io::Error) {
    report(format!("{qname}: {what}: {}", io_error_message(e)));
}

/// 実行時の状態。
struct Shredder<'a> {
    opts: &'a Options,
    rng: Rng,
    buf: AlignedBuf,
}

/// すべてのファイルを上書きする。終了コードを返す。
fn shred_all(opts: Options, utf8: bool) -> i32 {
    let rng = match &opts.random_source {
        Some(name) => Rng::from_file(name.clone(), utf8)
            .map_err(|e| format!("{}: {}", quotef(name, utf8), io_error_message(&e))),
        None => Rng::from_os().map_err(|e| format!("getrandom: {}", io_error_message(&e))),
    };
    let rng = match rng {
        Ok(r) => r,
        Err(msg) => {
            report(msg);
            return 1;
        }
    };
    let mut s = Shredder {
        opts: &opts,
        rng,
        buf: AlignedBuf::new(),
    };
    let mut ok = true;
    for name in &opts.files {
        let qname = quotef(name, utf8);
        let r = if name == "-" {
            s.wipe_stdout(&qname)
        } else {
            s.wipe_file(name, &qname)
        };
        match r {
            Ok(r) => ok &= r,
            Err(Fatal(msg)) => {
                report(msg);
                return 1;
            }
        }
    }
    i32::from(!ok)
}

/// `buf` の先頭のアドレスの揃え (直接 I/O のため。GNU はページの大きさに揃える)。
const BUF_ALIGN: usize = 4096;

/// GNU の 1 回の書き込みの大きさ (繰り返しの模様・乱数等)。
const PERIODIC_OUTPUT_SIZE: usize = 60 * 1024;
const NONPERIODIC_OUTPUT_SIZE: usize = 64 * 1024;
/// 大きさが分かっているときの 1 回の書き込みの大きさ (GNU の値の倍数にする。
/// 繰り返しの模様は 3 バイト周期と 512 バイトごとの反転が続くよう 1536 の倍数)。
const BIG_FACTOR: usize = 16;
const BUF_SIZE: usize = (NONPERIODIC_OUTPUT_SIZE * BIG_FACTOR).div_ceil(3) * 3;

/// 揃えた書き込み用のバッファ。
struct AlignedBuf {
    mem: Vec<u8>,
    off: usize,
}

impl AlignedBuf {
    fn new() -> Self {
        AlignedBuf {
            mem: Vec::new(),
            off: 0,
        }
    }

    /// 長さ [`BUF_SIZE`] の揃えたバッファ (初めて使うときに確保する)。
    fn get(&mut self) -> &mut [u8] {
        if self.mem.is_empty() {
            self.mem = vec![0; BUF_SIZE + BUF_ALIGN];
            self.off = self.mem.as_ptr().align_offset(BUF_ALIGN).min(BUF_ALIGN);
        }
        &mut self.mem[self.off..self.off + BUF_SIZE]
    }
}

/// `dopass` の結果。
#[derive(Clone, Copy, PartialEq, Eq)]
enum PassResult {
    Ok,
    /// 書き込みのエラー (続ける)。
    WriteError,
    /// その他のエラー (このファイルを打ち切る)。
    OtherError,
}

/// 現在時刻 (秒)。
fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// 進捗の表示の間隔 (秒。GNU の `VERBOSE_UPDATE`)。
const VERBOSE_UPDATE: i64 = 5;

/// GNU の `dosync`。失敗を表示する。失敗が `EIO` なら `Err(true)`、それ以外は `Err(false)`。
fn dosync(file: &File, qname: &str) -> Result<(), bool> {
    sys::sync(file).map_err(|(op, e)| {
        report_errno(qname, &format!("{op} failed"), &e);
        sys::is_io_error(&e)
    })
}

impl Shredder<'_> {
    /// `-` (標準出力) を上書きする (GNU の `wipefd`)。
    fn wipe_stdout(&mut self, qname: &str) -> Result<bool, Fatal> {
        if let Some(e) = fsh_common::stdfds::closed_error(1) {
            report_errno(qname, "fcntl failed", &e);
            return Ok(false);
        }
        let file = match fsh_common::stdout_file() {
            Ok(f) => f,
            Err(e) => {
                report_errno(qname, "fcntl failed", &e);
                return Ok(false);
            }
        };
        match sys::is_append(&file) {
            Err(e) => {
                report_errno(qname, "fcntl failed", &e);
                return Ok(false);
            }
            Ok(true) => {
                report(format!("{qname}: cannot shred append-only file descriptor"));
                return Ok(false);
            }
            Ok(false) => {}
        }
        self.wipe_fd(&file, qname)
    }

    /// 名前で指定したファイルを上書きし、必要なら消す (GNU の `wipefile`)。
    fn wipe_file(&mut self, name: &OsStr, qname: &str) -> Result<bool, Fatal> {
        let mut opened = sys::open_write(name);
        if let Err(e) = &opened {
            if self.opts.force && sys::is_access_denied(e) {
                // chmod に失敗したら、そのエラーを表示する (GNU と同じ)
                opened = sys::make_writable(name).and_then(|()| sys::open_write(name));
            }
        }
        let file = match opened {
            Ok(f) => f,
            Err(e) => {
                report_errno(qname, "failed to open for writing", &e);
                return Ok(false);
            }
        };
        let mut ok = self.wipe_fd(&file, qname)?;
        if let Err(e) = sys::close(file) {
            report_errno(qname, "failed to close", &e);
            ok = false;
        }
        if ok && self.opts.remove != Remove::None {
            ok = wipe_name(name, qname, self.opts);
        }
        Ok(ok)
    }

    /// 開いたファイルを上書きする (GNU の `do_wipefd`)。
    fn wipe_fd(&mut self, file: &File, qname: &str) -> Result<bool, Fatal> {
        let opts = self.opts;
        let n_passes = opts.iterations + u64::from(opts.zero);
        let n = if opts.verbose { n_passes } else { 0 };

        let st = match sys::file_info(file) {
            Ok(st) => st,
            Err(e) => {
                report_errno(qname, "fstat failed", &e);
                return Ok(false);
            }
        };
        if matches!(st.kind, FileKind::Tty | FileKind::Fifo | FileKind::Socket) {
            report(format!("{qname}: invalid file type"));
            return Ok(false);
        }
        if st.kind == FileKind::Regular && st.size < 0 {
            report(format!("{qname}: file has negative size"));
            return Ok(false);
        }

        // -n の上限は usize に収まるようにしている
        let iterations = opts.iterations as usize;
        let mut passes: Vec<i32> = Vec::new();
        if passes.try_reserve_exact(iterations).is_err() {
            return Err(Fatal("memory exhausted".to_owned()));
        }

        let mut i_size = 0i64;
        let mut size: i64 = match opts.size {
            Some(s) => {
                // s は off_t の範囲
                let s = s as i64;
                if st.kind == FileKind::Regular && st.size < st.blksize.min(s) {
                    i_size = st.size;
                }
                s
            }
            None if st.kind == FileKind::Regular => {
                let mut size = st.size;
                if !opts.exact {
                    // ブロックの末尾の余り (slack) も消すため、ブロックの大きさに切り上げる
                    let remainder = size % st.blksize;
                    if size != 0 && size < st.blksize {
                        i_size = size;
                    }
                    if remainder != 0 {
                        let incr = st.blksize - remainder;
                        size += incr.min(i64::MAX - size);
                    }
                }
                size
            }
            None => {
                // lseek の結果が正ならデバイスの大きさ。分からなければ最初のパスで調べる
                match sys::seek_end(file) {
                    Ok(s) if s > 0 => s,
                    _ => -1,
                }
            }
        };

        passes.extend(pattern::genpattern(iterations, &mut self.rng)?);

        let mut ok = true;
        loop {
            let (mut pass_size, pn) = if i_size != 0 {
                let s = i_size;
                i_size = 0;
                (s, 0)
            } else if size != 0 {
                let s = size;
                size = 0;
                (s, n)
            } else {
                break;
            };
            for i in 0..n_passes {
                let kind = passes.get(i as usize).copied().unwrap_or(0);
                match self.do_pass(file, &st, qname, &mut pass_size, kind, i + 1, pn)? {
                    PassResult::Ok => {}
                    PassResult::WriteError => ok = false,
                    PassResult::OtherError => return Ok(false),
                }
            }
        }

        // 中身を解放する。ftruncate の結果は通常ファイル以外では問わない
        if opts.remove != Remove::None {
            if let Err(e) = file.set_len(0) {
                if st.kind == FileKind::Regular {
                    report_errno(qname, "error truncating", &e);
                    return Ok(false);
                }
            }
        }
        Ok(ok)
    }

    /// GNU の `dopass`: `kind` の模様 (負なら乱数) で `*sizep` バイトを書く 1 回のパス。
    ///
    /// `*sizep` が負なら大きさが分からないので、書けなくなった位置 (`ENOSPC`) を大きさとして
    /// `*sizep` に入れる。`n` が 0 なら進捗を表示しない。
    #[expect(clippy::too_many_arguments, reason = "GNU の dopass と同じ引数")]
    fn do_pass(
        &mut self,
        file: &File,
        st: &FileInfo,
        qname: &str,
        sizep: &mut i64,
        kind: i32,
        k: u64,
        n: u64,
    ) -> Result<PassResult, Fatal> {
        let size = *sizep;
        let known = size >= 0;
        let gnu_output_size = if pattern::periodic(kind) {
            PERIODIC_OUTPUT_SIZE
        } else {
            NONPERIODIC_OUTPUT_SIZE
        };
        // 大きさが分からないとき (末尾で読んだ乱数の一部が捨てられる) と、乱数を FILE から
        // 読むとき (FILE が尽きたときにそれまでに書いた量が変わる) は、GNU と同じ内容に
        // なるよう GNU と同じ大きさで書く
        let output_size = if known && !(kind < 0 && self.rng.is_file()) {
            gnu_output_size * BIG_FACTOR
        } else {
            gnu_output_size
        };

        // 小さいときは直接 I/O を使わない (GNU と同じ判断)
        let try_without_directio = 0 < size && (size as u64) < gnu_output_size as u64;
        if !try_without_directio {
            sys::direct_mode(file, true);
        }

        if let Err(e) = sys::rewind(file, st.kind) {
            report_errno(qname, "cannot rewind", &e);
            return Ok(PassResult::OtherError);
        }

        let w = PassWriter {
            file,
            qname,
            output_size,
            try_without_directio,
            k,
            n,
            pass_name: String::new(),
        };
        if kind >= 0 {
            let buf = self.buf.get();
            let fill_size = output_size.div_ceil(3) * 3;
            let lim = if known && size < fill_size as i64 {
                size as usize
            } else {
                fill_size
            };
            pattern::fill(kind, buf, lim);
            let w = PassWriter {
                pass_name: pattern::name(Some(buf)),
                ..w
            };
            return w.run(sizep, &mut FixedChunks(buf));
        }
        let w = PassWriter {
            pass_name: pattern::name(None),
            ..w
        };
        // 大きなファイルでは、乱数を作る間も書けるよう、別のスレッドで乱数を作る。乱数の
        // 消費の量が書き込みの失敗で変わらないよう、FILE から読むときは使わない
        if known && size as u64 > 2 * output_size as u64 && !self.rng.is_file() {
            let rng = &mut self.rng;
            return std::thread::scope(|sc| {
                let (full_tx, full_rx) = std::sync::mpsc::sync_channel(1);
                let (free_tx, free_rx) = std::sync::mpsc::channel::<AlignedBuf>();
                for _ in 0..2 {
                    let _ = free_tx.send(AlignedBuf::new());
                }
                sc.spawn(move || {
                    let mut offset = 0u64;
                    while offset < size as u64 {
                        let lim = (size as u64 - offset).min(output_size as u64) as usize;
                        let Ok(mut b) = free_rx.recv() else { return };
                        let r = rng.fill(&mut b.get()[..lim]);
                        let failed = r.is_err();
                        if full_tx.send(r.map(|()| b)).is_err() || failed {
                            return;
                        }
                        offset += lim as u64;
                    }
                });
                let mut chunks = PipedChunks {
                    full: full_rx,
                    free: free_tx,
                    cur: None,
                };
                w.run(sizep, &mut chunks)
            });
        }
        let mut chunks = RandomChunks {
            rng: &mut self.rng,
            buf: self.buf.get(),
        };
        w.run(sizep, &mut chunks)
    }
}

/// 1 回のパスで書く内容を `lim` バイトずつ渡すもの。
trait Chunks {
    /// 次の `lim` バイト。
    fn next(&mut self, lim: usize) -> Result<&[u8], Fatal>;
}

/// 模様 (同じ内容を繰り返し書く)。
struct FixedChunks<'a>(&'a [u8]);

impl Chunks for FixedChunks<'_> {
    fn next(&mut self, lim: usize) -> Result<&[u8], Fatal> {
        Ok(&self.0[..lim])
    }
}

/// 乱数 (書く前にその都度作る)。
struct RandomChunks<'a> {
    rng: &'a mut Rng,
    buf: &'a mut [u8],
}

impl Chunks for RandomChunks<'_> {
    fn next(&mut self, lim: usize) -> Result<&[u8], Fatal> {
        self.rng.fill(&mut self.buf[..lim])?;
        Ok(&self.buf[..lim])
    }
}

/// 乱数 (別のスレッドが同じ `lim` の列で作ったもの)。
struct PipedChunks {
    full: std::sync::mpsc::Receiver<Result<AlignedBuf, RandError>>,
    free: std::sync::mpsc::Sender<AlignedBuf>,
    cur: Option<AlignedBuf>,
}

impl Chunks for PipedChunks {
    fn next(&mut self, lim: usize) -> Result<&[u8], Fatal> {
        if let Some(b) = self.cur.take() {
            let _ = self.free.send(b);
        }
        match self.full.recv() {
            Ok(Ok(b)) => Ok(&self.cur.insert(b).get()[..lim]),
            Ok(Err(e)) => Err(e.into()),
            // 乱数を作るスレッドは、書く側が受け取る前には終わらない
            Err(_) => Err(Fatal("random data generator stopped".to_owned())),
        }
    }
}

/// 1 回のパスの書き込み (GNU の `dopass` の後半)。
struct PassWriter<'a> {
    file: &'a File,
    qname: &'a str,
    output_size: usize,
    try_without_directio: bool,
    k: u64,
    n: u64,
    pass_name: String,
}

impl PassWriter<'_> {
    fn run(mut self, sizep: &mut i64, chunks: &mut impl Chunks) -> Result<PassResult, Fatal> {
        let (file, qname, k, n) = (self.file, self.qname, self.k, self.n);
        let pass_name = std::mem::take(&mut self.pass_name);
        let mut size = *sizep;
        let output_size = self.output_size;
        let mut write_error = false;

        let mut thresh = 0;
        let mut previous_human_offset = String::new();
        if n != 0 {
            report(format!("{qname}: pass {k}/{n} ({pass_name})..."));
            thresh = now() + VERBOSE_UPDATE;
        }

        let mut offset: i64 = 0;
        loop {
            // 大きさは最初のパスの途中で分かることがある
            let known = size >= 0;
            let mut lim = output_size;
            if known && size - offset < output_size as i64 {
                if size < offset {
                    break;
                }
                lim = (size - offset) as usize;
                if lim == 0 {
                    break;
                }
            }
            let buf = chunks.next(lim)?;
            let mut soff = 0usize;
            while soff < lim {
                let err = match sys::write(file, &buf[soff..lim]) {
                    Ok(0) => None,
                    Ok(w) => {
                        soff += w;
                        continue;
                    }
                    Err(e) => Some(e),
                };
                if !known && err.as_ref().is_none_or(sys::is_no_space) {
                    // デバイスの末尾
                    size = offset + soff as i64;
                    *sizep = size;
                    break;
                }
                let e = err.unwrap_or_else(|| io::Error::from(io::ErrorKind::WriteZero));
                // 直接 I/O が使えない (大きさが揃っていない等) なら、使わずにやり直す
                if !self.try_without_directio && sys::is_invalid(&e) {
                    sys::direct_mode(file, false);
                    self.try_without_directio = true;
                    continue;
                }
                report_errno(
                    qname,
                    &format!("error writing at offset {}", offset as u64 + soff as u64),
                    &e,
                );
                // 不良セクタは飛ばして続ける (lim は末尾以外は SECTOR_SIZE の倍数)
                let mask = pattern::SECTOR_SIZE - 1;
                if sys::is_io_error(&e) && known && (soff | mask) < lim {
                    let soff1 = (soff | mask) + 1;
                    match sys::seek_to(file, offset as u64 + soff1 as u64) {
                        Ok(()) => {
                            soff = soff1;
                            write_error = true;
                            continue;
                        }
                        Err(e) => report_errno(qname, "lseek failed", &e),
                    }
                }
                return Ok(PassResult::OtherError);
            }

            if i64::MAX - offset < soff as i64 {
                report(format!("{qname}: file too large"));
                return Ok(PassResult::OtherError);
            }
            offset += soff as i64;
            let done = offset == size;
            let known = size >= 0;

            if n != 0 && ((done && !previous_human_offset.is_empty()) || thresh <= now()) {
                let opts = AUTOSCALE | SI | BASE_1024 | B;
                let mut human_offset = human_readable(offset as u64, FLOOR | opts, 1, 1);
                if done || previous_human_offset != human_offset {
                    if known {
                        let off = offset as u64;
                        let total = size as u64;
                        let percent = if total == 0 {
                            100
                        } else if off <= u64::MAX / 100 {
                            off * 100 / total
                        } else {
                            off / (total / 100)
                        };
                        let human_size = human_readable(total, opts, 1, 1);
                        if done {
                            human_offset.clone_from(&human_size);
                        }
                        report(format!(
                            "{qname}: pass {k}/{n} ({pass_name})...{human_offset}/{human_size} {percent}%"
                        ));
                    } else {
                        report(format!(
                            "{qname}: pass {k}/{n} ({pass_name})...{human_offset}"
                        ));
                    }
                    previous_human_offset = human_offset;
                    thresh = now() + VERBOSE_UPDATE;
                    // 表示した進捗が正確になるよう同期する
                    match dosync(file, qname) {
                        Ok(()) => {}
                        Err(true) => write_error = true,
                        Err(false) => return Ok(PassResult::OtherError),
                    }
                }
            }
        }

        // 書いた内容を記憶装置へ送る
        match dosync(file, qname) {
            Ok(()) => {}
            Err(true) => write_error = true,
            Err(false) => return Ok(PassResult::OtherError),
        }
        Ok(if write_error {
            PassResult::WriteError
        } else {
            PassResult::Ok
        })
    }
}

/// 名前に使う文字 (GNU の `nameset`)。
const NAMESET: &[u8; 64] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ_.";

/// GNU の `incname`: `name` を `NAMESET` の数字の大きな数として 1 増やす。
/// 最大の値なら偽 (`name` は全部 `0` に戻る)。
fn incname(name: &mut [u8]) -> bool {
    for c in name.iter_mut().rev() {
        let p = NAMESET.iter().position(|x| x == c).unwrap_or(0);
        if let Some(&next) = NAMESET.get(p + 1) {
            *c = next;
            return true;
        }
        *c = NAMESET[0];
    }
    false
}

fn is_slash(b: u8) -> bool {
    b == b'/' || (cfg!(windows) && b == b'\\')
}

/// gnulib の `last_component` の位置と `base_len` (末尾の区切りを除いた長さ)。
fn base_range(name: &[u8]) -> (usize, usize) {
    let mut base = 0;
    let mut saw_slash = false;
    let start = name.iter().take_while(|&&b| is_slash(b)).count();
    for (i, &b) in name.iter().enumerate().skip(start) {
        if is_slash(b) {
            saw_slash = true;
        } else if saw_slash {
            base = i;
            saw_slash = false;
        }
    }
    let base = base.max(start);
    let mut len = name.len() - base;
    while len > 1 && is_slash(name[base + len - 1]) {
        len -= 1;
    }
    (base, len)
}

/// gnulib の `dir_name`: `base` の位置から親ディレクトリの名前を作る。
fn dir_name(name: &[u8], base: usize) -> Vec<u8> {
    let prefix = usize::from(name.first().is_some_and(|&b| is_slash(b)));
    let mut len = base;
    while prefix < len && is_slash(name[len - 1]) {
        len -= 1;
    }
    if len == 0 {
        b".".to_vec()
    } else {
        name[..len].to_vec()
    }
}

/// GNU の `wipename`: 名前を短くしながら変えていき (`--remove=wipe`・`wipesync`)、最後に消す。
fn wipe_name(name: &OsStr, qname: &str, opts: &Options) -> bool {
    let mut oldname = osstr::to_bytes(name).into_owned();
    let (base, base_len) = base_range(&oldname);
    let dir = osstr::from_bytes(&dir_name(&oldname, base));
    let qdir = quotef(&dir, locale::ctype_is_utf8());
    let mut ok = true;
    let dir_file = if opts.remove == Remove::WipeSync {
        sys::open_dir(&dir)
    } else {
        None
    };
    let sync_dir = |ok: &mut bool| {
        if let Some(d) = &dir_file {
            if dosync(d, &qdir).is_err() {
                *ok = false;
            }
        }
    };

    if opts.verbose {
        report(format!("{qname}: removing"));
    }

    if opts.remove != Remove::Unlink {
        let mut first = true;
        for len in (1..=base_len).rev() {
            let mut newname = oldname[..base].to_vec();
            newname.resize(base + len, NAMESET[0]);
            let renamed = loop {
                match sys::rename_noreplace(
                    &osstr::from_bytes(&oldname),
                    &osstr::from_bytes(&newname),
                ) {
                    Ok(()) => break true,
                    Err(e)
                        if e.kind() == io::ErrorKind::AlreadyExists
                            && incname(&mut newname[base..]) => {}
                    Err(_) => break false,
                }
            };
            if renamed {
                sync_dir(&mut ok);
                if opts.verbose {
                    // 新しい名前は選んだ文字だけなので引用しない。元の名前を引用するのは最初だけ
                    let mut msg = if first {
                        qname.as_bytes().to_vec()
                    } else {
                        oldname.clone()
                    };
                    msg.extend_from_slice(b": renamed to ");
                    msg.extend_from_slice(&newname);
                    fsh_common::report_error_bytes(PROG, &msg);
                    first = false;
                }
                oldname = newname;
            }
        }
    }

    match std::fs::remove_file(osstr::from_bytes(&oldname)) {
        Err(e) => {
            report_errno(qname, "failed to remove", &e);
            ok = false;
        }
        Ok(()) if opts.verbose => report(format!("{qname}: removed")),
        Ok(()) => {}
    }
    sync_dir(&mut ok);
    if let Some(d) = dir_file {
        if let Err(e) = sys::close(d) {
            report_errno(&qdir, "failed to close", &e);
            ok = false;
        }
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incname_counts() {
        let mut n = b"00".to_vec();
        assert!(incname(&mut n));
        assert_eq!(n, b"01");
        let mut n = b"0.".to_vec();
        assert!(incname(&mut n));
        assert_eq!(n, b"10");
        let mut n = b"..".to_vec();
        assert!(!incname(&mut n));
        assert_eq!(n, b"00");
    }

    #[test]
    fn name_parts() {
        let parts = |s: &str| {
            let (b, l) = base_range(s.as_bytes());
            (
                String::from_utf8(dir_name(s.as_bytes(), b)).unwrap(),
                s[b..b + l].to_owned(),
            )
        };
        assert_eq!(parts("foo"), (".".into(), "foo".into()));
        assert_eq!(parts("a/foo"), ("a".into(), "foo".into()));
        assert_eq!(parts("a//foo"), ("a".into(), "foo".into()));
        assert_eq!(parts("/foo"), ("/".into(), "foo".into()));
        assert_eq!(parts("//foo"), ("/".into(), "foo".into()));
        assert_eq!(parts("a/b/c"), ("a/b".into(), "c".into()));
    }
}
