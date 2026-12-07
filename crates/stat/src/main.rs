//! `stat`: ファイルやファイルシステムの状態を表示する (GNU coreutils 互換)。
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
mod fstype;
mod printf;
mod quotearg;
#[cfg(unix)]
#[path = "sys_unix.rs"]
mod sys;
#[cfg(windows)]
#[path = "sys_windows.rs"]
mod sys;

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Write};

use args::{Command, Options};
use fsh_common::filemode::{self, S_IFMT};
use fsh_common::quote::{locale_quote_bytes, shell_quote, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};
use printf::{out_epoch_sec, out_int, out_string, out_uint, out_uint_o, out_uint_x, Sink};
use quotearg::{quotearg, QuotingStyle, QUOTING_STYLE_ARGS};

const PROG: &str = "stat";

const HELP: &str = "\
Usage: stat [OPTION]... FILE...
Display file or file system status.

Mandatory arguments to long options are mandatory for short options too.
  -L, --dereference     follow links
  -f, --file-system     display file system status instead of file status
      --cached=MODE     specify how to use cached attributes;
                          useful on remote file systems. See MODE below
  -c  --format=FORMAT   use the specified FORMAT instead of the default;
                          output a newline after each use of FORMAT
      --printf=FORMAT   like --format, but interpret backslash escapes,
                          and do not output a mandatory trailing newline;
                          if you want a newline, include \\n in FORMAT
  -t, --terse           print the information in terse form
      --help        display this help and exit
      --version     output version information and exit

The MODE argument of --cached can be: always, never, or default.
'always' will use cached attributes if available, while
'never' will try to synchronize with the latest attributes, and
'default' will leave it up to the underlying file system.

The valid format sequences for files (without --file-system):

  %a   permission bits in octal (note '#' and '0' printf flags)
  %A   permission bits and file type in human readable form
  %b   number of blocks allocated (see %B)
  %B   the size in bytes of each block reported by %b
  %C   SELinux security context string
  %d   device number in decimal (st_dev)
  %D   device number in hex (st_dev)
  %Hd  major device number in decimal
  %Ld  minor device number in decimal
  %f   raw mode in hex
  %F   file type
  %g   group ID of owner
  %G   group name of owner
  %h   number of hard links
  %i   inode number
  %m   mount point
  %n   file name
  %N   quoted file name with dereference if symbolic link
  %o   optimal I/O transfer size hint
  %s   total size, in bytes
  %r   device type in decimal (st_rdev)
  %R   device type in hex (st_rdev)
  %Hr  major device type in decimal, for character/block device special files
  %Lr  minor device type in decimal, for character/block device special files
  %t   major device type in hex, for character/block device special files
  %T   minor device type in hex, for character/block device special files
  %u   user ID of owner
  %U   user name of owner
  %w   time of file birth, human-readable; - if unknown
  %W   time of file birth, seconds since Epoch; 0 if unknown
  %x   time of last access, human-readable
  %X   time of last access, seconds since Epoch
  %y   time of last data modification, human-readable
  %Y   time of last data modification, seconds since Epoch
  %z   time of last status change, human-readable
  %Z   time of last status change, seconds since Epoch

Valid format sequences for file systems:

  %a   free blocks available to non-superuser
  %b   total data blocks in file system
  %c   total file nodes in file system
  %d   free file nodes in file system
  %f   free blocks in file system
  %i   file system ID in hex
  %l   maximum length of filenames
  %n   file name
  %s   block size (for faster transfers)
  %S   fundamental block size (for block counts)
  %t   file system type in hex
  %T   file system type in human readable form

--terse is equivalent to the following FORMAT:
    %n %s %b %f %u %g %D %i %h %t %T %X %Y %Z %W %o %C
--terse --file-system is equivalent to the following FORMAT:
    %n %i %l %t %s %S %b %f %a %c %d

NOTE: your shell may have its own version of stat, which usually supersedes
the version described here.  Please refer to your shell's documentation
for details about the options it supports.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// `--terse --file-system` の書式。
const FMT_TERSE_FS: &[u8] = b"%n %i %l %t %s %S %b %f %a %c %d\n";
/// `--terse` の書式 (SELinux が無効な場合)。
const FMT_TERSE_REGULAR: &[u8] = b"%n %s %b %f %u %g %D %i %h %t %T %X %Y %Z %W %o\n";
/// `--terse` の書式 (SELinux が有効な場合)。
const FMT_TERSE_SELINUX: &[u8] = b"%n %s %b %f %u %g %D %i %h %t %T %X %Y %Z %W %o %C\n";
/// `--file-system` の既定の書式。
const FMT_FS: &[u8] = b"  File: \"%n\"\n    ID: %-8i Namelen: %-7l Type: %T\n\
Block size: %-10s Fundamental block size: %S\n\
Blocks: Total: %-10b Free: %-10f Available: %a\n\
Inodes: Total: %-10c Free: %d\n";

/// 時刻 (`struct timespec`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ts {
    pub sec: i64,
    pub nsec: i64,
}

/// ファイルの情報 (`struct stat` と生成時刻)。
#[derive(Clone, Debug, Default)]
pub struct FileStat {
    pub dev: u64,
    pub ino: u64,
    pub mode: u32,
    pub nlink: u64,
    pub uid: u32,
    pub gid: u32,
    pub rdev: u64,
    pub size: i64,
    pub blksize: i64,
    pub blocks: u64,
    pub atime: Ts,
    pub mtime: Ts,
    pub ctime: Ts,
    /// 生成時刻。取れなければ `None` (`%w` は `-`、`%W` は `0`)。
    pub btime: Option<Ts>,
}

/// ファイルシステムの情報 (`struct statfs`)。
#[derive(Clone, Debug, Default)]
pub struct FsStat {
    pub fsid: u64,
    /// ファイル名の最大長。取れなければ `None` (`?` と表示する)。
    pub namelen: Option<u64>,
    /// 種類 (マジック番号)。取れなければ `None` (`?` と表示する)。
    pub ftype: Option<u64>,
    pub type_name: Vec<u8>,
    pub blocks: i64,
    pub bfree: i64,
    pub bavail: i64,
    pub bsize: u64,
    /// 基本ブロックサイズ。0 なら `bsize` を使う。
    pub frsize: u64,
    pub files: u64,
    pub ffree: i64,
}

/// 地方時に分解した時刻 (`struct tm` の必要な部分)。
#[derive(Clone, Copy, Debug, Default)]
pub struct Tm {
    pub year: i64,
    pub mon: u32,
    pub mday: u32,
    pub hour: u32,
    pub min: u32,
    pub sec: u32,
    /// UTC からの差 (秒)。
    pub gmtoff: i64,
    /// タイムゾーンの略称が `-` で始まるか (差が 0 なら `%z` を `-0000` にする。nstrftime と同じ)。
    pub zone_minus: bool,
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
    // 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let out = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(Command::Help) => HELP.as_bytes().to_vec(),
        Ok(Command::Version) => {
            format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).into_bytes()
        }
        Ok(Command::Run(opts)) => return run_stat(opts, utf8),
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    match fsh_common::write_stdout(&out) {
        Ok(()) => 0,
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

/// 致命的なエラー (その場で終了する)。
enum Fatal {
    /// 読み手が終了した (静かに終了する)。
    BrokenPipe,
    /// メッセージを表示して終了コード 1 で終了する。
    Message(String),
}

/// 各ファイルを処理し、終了コードを返す。
fn run_stat(opts: Options, utf8: bool) -> i32 {
    let file = match fsh_common::stdout_file() {
        Ok(f) => f,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            return 1;
        }
    };
    let mut app = App::new(file, &opts, utf8);
    let (format, format2) = match &opts.format {
        Some(f) => {
            if f.format.windows(2).any(|w| w == b"%N") {
                app.quoting = app.getenv_quoting_style();
            }
            (f.format.clone(), f.format.clone())
        }
        None => (
            default_format(opts.file_system, opts.terse, false),
            default_format(opts.file_system, opts.terse, true),
        ),
    };
    let mut ok = true;
    let result = (|| -> Result<(), Fatal> {
        for name in &opts.files {
            ok &= if opts.file_system {
                app.do_statfs(name, &format)?
            } else {
                app.do_stat(name, &format, &format2)?
            };
        }
        Ok(())
    })();
    match result {
        Ok(()) => {}
        Err(Fatal::BrokenPipe) => return i32::from(!ok),
        Err(Fatal::Message(msg)) => {
            if app.error(msg).is_err() {
                return 1;
            }
            ok = false;
        }
    }
    let clean = app.out.clean && app.out.buf.is_empty();
    match app.out.finish() {
        Ok(()) => i32::from(!ok),
        Err(e) if is_broken_pipe(&e) => i32::from(!ok),
        // GNU の close_stdout は、最後の fclose で書き出すものが無ければ (エラーメッセージの前の
        // fflush で失敗していた場合) 原因を付けない
        Err(_) if clean => {
            fsh_common::report_close_stdout_write_error(PROG);
            1
        }
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

/// 既定の書式 (stat.c の `default_format`)。`device` は特殊ファイル用か。
fn default_format(fs: bool, terse: bool, device: bool) -> Vec<u8> {
    if fs {
        return if terse { FMT_TERSE_FS } else { FMT_FS }.to_vec();
    }
    if terse {
        return if sys::selinux_enabled() {
            FMT_TERSE_SELINUX
        } else {
            FMT_TERSE_REGULAR
        }
        .to_vec();
    }
    let mut f = b"  File: %N\n  Size: %-10s\tBlocks: %-10b IO Block: %-6o %F\n".to_vec();
    if device {
        f.extend_from_slice(b"Device: %Hd,%Ld\tInode: %-10i  Links: %-5h Device type: %Hr,%Lr\n");
    } else {
        f.extend_from_slice(b"Device: %Hd,%Ld\tInode: %-10i  Links: %h\n");
    }
    f.extend_from_slice(b"Access: (%04a/%10.10A)  Uid: (%5u/%8U)   Gid: (%5g/%8G)\n");
    if sys::selinux_enabled() {
        f.extend_from_slice(b"Context: %C\n");
    }
    f.extend_from_slice(b"Access: %x\nModify: %y\nChange: %z\n Birth: %w\n");
    f
}

/// 標準出力 (GNU の `stdout`)。最初の書き込みエラーを覚え、以降は書かない。
struct Output {
    file: File,
    buf: Vec<u8>,
    error: Option<io::Error>,
    /// 直前の書き出しがエラーメッセージの前の書き出しで、その後に出力が無いか。
    clean: bool,
    /// 読み手が終了した (以降は書かない)。
    broken: bool,
}

impl printf::Sink for Output {
    fn put(&mut self, s: &[u8]) {
        // 0 バイトの出力は「エラーメッセージの後の出力」に数えない (`%.0N` 等)
        if self.broken || s.is_empty() {
            return;
        }
        self.clean = false;
        self.buf.extend_from_slice(s);
        if self.buf.len() >= fsh_common::OUT_BUF_SIZE {
            self.drain();
        }
    }

    fn fill(&mut self, b: u8, mut n: u64) {
        if n == 0 {
            return;
        }
        self.clean = false;
        // 巨大な幅でもメモリに溜めず、バッファの大きさずつ書き出す
        while n > 0 && !self.broken {
            let room = fsh_common::OUT_BUF_SIZE - self.buf.len().min(fsh_common::OUT_BUF_SIZE - 1);
            let k = n.min(room as u64) as usize;
            self.buf.resize(self.buf.len() + k, b);
            n -= k as u64;
            if self.buf.len() >= fsh_common::OUT_BUF_SIZE {
                self.drain();
            }
        }
    }
}

impl Output {
    /// 溜めた出力を書き出す。読み手が終了していたら `BrokenPipe`。
    fn flush(&mut self) -> Result<(), Fatal> {
        if self.broken {
            self.buf.clear();
            return Err(Fatal::BrokenPipe);
        }
        if !self.buf.is_empty() {
            if self.error.is_none() {
                if let Err(e) = self.file.write_all(&self.buf) {
                    if is_broken_pipe(&e) {
                        self.buf.clear();
                        self.broken = true;
                        return Err(Fatal::BrokenPipe);
                    }
                    self.error = Some(e);
                }
            }
            self.buf.clear();
        }
        Ok(())
    }

    /// バッファが一杯になったときの書き出し。読み手の終了は `broken` に記録する
    /// (呼び出し側が [`Output::flush`] 等で `BrokenPipe` として受け取る)。
    fn drain(&mut self) {
        let _ = self.flush();
    }

    /// 書き出して、それまでの書き込みエラーを返す。
    fn finish(&mut self) -> io::Result<()> {
        if self.flush().is_err() {
            return Err(io::Error::from(io::ErrorKind::BrokenPipe));
        }
        match self.error.take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

/// `%` の書式の対象。
enum Target<'a> {
    File {
        st: &'a FileStat,
        /// 標準入力 (`-`) か。
        stdin: bool,
    },
    Fs(&'a FsStat),
}

/// statx に渡すマスク (`STATX_*`)。
mod mask {
    pub const TYPE: u32 = 0x1;
    pub const MODE: u32 = 0x2;
    pub const NLINK: u32 = 0x4;
    pub const UID: u32 = 0x8;
    pub const GID: u32 = 0x10;
    pub const ATIME: u32 = 0x20;
    pub const MTIME: u32 = 0x40;
    pub const CTIME: u32 = 0x80;
    pub const INO: u32 = 0x100;
    pub const SIZE: u32 = 0x200;
    pub const BLOCKS: u32 = 0x400;
    pub const BTIME: u32 = 0x800;
}

/// 書式の 1 文字に必要な statx のマスク (stat.c の `fmt_to_mask`)。
fn fmt_to_mask(c: u8) -> u32 {
    use mask::*;
    match c {
        b'N' | b'd' | b'D' | b'a' | b'A' | b't' | b'T' => MODE,
        b'i' => INO,
        b'f' => MODE | TYPE,
        b'F' => TYPE,
        b'h' => NLINK,
        b'u' | b'U' => UID,
        b'g' | b'G' => GID,
        b'm' => MODE | INO,
        b's' => SIZE,
        b'b' => BLOCKS,
        b'w' | b'W' => BTIME,
        b'x' | b'X' => ATIME,
        b'y' | b'Y' => MTIME,
        b'z' | b'Z' => CTIME,
        _ => 0,
    }
}

/// `%` から変換文字の手前までの長さ (stat.c の `format_code_offset`)。
fn format_code_offset(directive: &[u8]) -> usize {
    let mut i = 1;
    while directive.get(i).is_some_and(|c| b"'-+ #0I".contains(c)) {
        i += 1;
    }
    while directive.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    if directive.get(i) == Some(&b'.') {
        i += 1;
        while directive.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    i
}

/// 書式全体に必要な statx のマスク (stat.c の `format_to_mask`)。
fn format_to_mask(format: &[u8]) -> u32 {
    let mut mask = 0;
    let mut i = 0;
    while i < format.len() {
        if format[i] == b'%' {
            i += format_code_offset(&format[i..]);
            match format.get(i) {
                Some(&c) => mask |= fmt_to_mask(c),
                None => break,
            }
        }
        i += 1;
    }
    mask
}

/// ファイルの種類の名前 (gnulib の `file_type`)。
fn file_type(st: &FileStat) -> &'static str {
    match st.mode & S_IFMT {
        filemode::S_IFREG if st.size == 0 => "regular empty file",
        filemode::S_IFREG => "regular file",
        filemode::S_IFDIR => "directory",
        filemode::S_IFLNK => "symbolic link",
        filemode::S_IFBLK => "block special file",
        filemode::S_IFCHR => "character special file",
        filemode::S_IFIFO => "fifo",
        filemode::S_IFSOCK => "socket",
        _ => "weird file",
    }
}

/// 年を 4 桁 (負なら符号を含めて 4 文字) で書く (gnulib の `nstrftime` の `%Y`)。
fn push_year(out: &mut Vec<u8>, year: i64) {
    if year < 0 {
        out.extend_from_slice(format!("-{:03}", year.unsigned_abs()).as_bytes());
    } else {
        out.extend_from_slice(format!("{year:04}").as_bytes());
    }
}

/// 地方時の `%Y-%m-%d %H:%M:%S` と ` %z` (変換できなければ `None`)。
type LocalParts = Option<(Vec<u8>, [u8; 6])>;

/// 人が読む形式の時刻 (stat.c の `human_time`。`%Y-%m-%d %H:%M:%S.%N %z`) を作る。
///
/// `sec` を地方時に変換する ([`fsh_common::datetime::localtime_os`])。変換できなければ `None`。
///
/// 32 ビットの `time_t` のターゲット (i686 の Linux) では、範囲外の時刻は変換できない。
fn localtime(sec: i64) -> Option<Tm> {
    // localtime_r は tzset を呼ぶとは限らないため、最初の変換の前に一度だけ呼ぶ
    // (起動時ではなく時刻を表示するときに TZ を読む。GNU の human_time と同じ)
    #[cfg(unix)]
    {
        static TZSET: std::sync::Once = std::sync::Once::new();
        TZSET.call_once(fsh_common::datetime::sys::tzset);
    }
    let tm = fsh_common::datetime::localtime_os(sec)?;
    Some(Tm {
        year: i64::from(tm.year) + 1900,
        mon: (tm.mon + 1) as u32,
        mday: tm.mday as u32,
        hour: tm.hour as u32,
        min: tm.min as u32,
        sec: tm.sec as u32,
        gmtoff: tm.gmtoff,
        zone_minus: tm.zone.first() == Some(&b'-'),
    })
}

/// 同じ秒の時刻は地方時への変換をやり直さない (多くのファイルで時刻が重なるため)。
#[derive(Default)]
struct HumanTime {
    /// 直前に変換した秒と、その地方時。
    last: Option<(i64, LocalParts)>,
    buf: Vec<u8>,
}

impl HumanTime {
    fn format(&mut self, t: Ts) -> &[u8] {
        if self.last.as_ref().is_none_or(|(sec, _)| *sec != t.sec) {
            let parts = localtime(t.sec).map(|tm| {
                let mut date = Vec::with_capacity(24);
                push_year(&mut date, tm.year);
                date.extend_from_slice(
                    format!(
                        "-{:02}-{:02} {:02}:{:02}:{:02}",
                        tm.mon, tm.mday, tm.hour, tm.min, tm.sec
                    )
                    .as_bytes(),
                );
                let mins = tm.gmtoff.unsigned_abs() / 60;
                let (h, m) = ((mins / 60).min(99) as u8, (mins % 60) as u8);
                let zone = [
                    b' ',
                    if tm.gmtoff < 0 || (tm.gmtoff == 0 && tm.zone_minus) {
                        b'-'
                    } else {
                        b'+'
                    },
                    b'0' + h / 10,
                    b'0' + h % 10,
                    b'0' + m / 10,
                    b'0' + m % 10,
                ];
                (date, zone)
            });
            self.last = Some((t.sec, parts));
        }
        self.buf.clear();
        match self.last.as_ref().and_then(|(_, p)| p.as_ref()) {
            Some((date, zone)) => {
                self.buf.extend_from_slice(date);
                self.buf.push(b'.');
                push_nanos(&mut self.buf, t.nsec);
                self.buf.extend_from_slice(zone);
            }
            None => {
                self.buf.extend_from_slice(t.sec.to_string().as_bytes());
                self.buf.push(b'.');
                push_nanos(&mut self.buf, t.nsec);
            }
        }
        &self.buf
    }
}

/// ナノ秒を 9 桁で書く。
fn push_nanos(out: &mut Vec<u8>, nsec: i64) {
    if (0..1_000_000_000).contains(&nsec) {
        let mut d = [b'0'; 9];
        let mut n = nsec as u32;
        for c in d.iter_mut().rev() {
            *c = b'0' + (n % 10) as u8;
            n /= 10;
        }
        out.extend_from_slice(&d);
    } else {
        out.extend_from_slice(format!("{nsec:09}").as_bytes());
    }
}

/// gnulib の `last_component` (先頭の `/` と末尾の `/` を除いた最後の要素の位置)。
#[cfg(unix)]
fn last_component(f: &[u8]) -> usize {
    let mut base = f.iter().take_while(|&&c| c == b'/').count();
    let mut last_was_slash = false;
    for (p, &c) in f.iter().enumerate().skip(base) {
        if c == b'/' {
            last_was_slash = true;
        } else if last_was_slash {
            base = p;
            last_was_slash = false;
        }
    }
    base
}

/// gnulib の `dir_name` (Unix)。
#[cfg(unix)]
fn dir_name(f: &[u8]) -> Vec<u8> {
    let prefix = usize::from(f.first() == Some(&b'/'));
    let mut len = last_component(f);
    while prefix < len && f[len - 1] == b'/' {
        len -= 1;
    }
    if len == 0 {
        b".".to_vec()
    } else {
        f[..len].to_vec()
    }
}

/// ID から名前への検索結果 (見つからなければ `UNKNOWN`)。
///
/// `BTreeMap` を使う (`HashMap` の乱数の初期化を避ける。項目が多くても探索は対数時間)。
#[derive(Default)]
struct NameCache(std::collections::BTreeMap<u32, Option<Vec<u8>>>);

impl NameCache {
    fn get(&mut self, id: u32, lookup: fn(u32) -> Option<Vec<u8>>) -> &[u8] {
        self.0
            .entry(id)
            .or_insert_with(|| lookup(id))
            .as_deref()
            .unwrap_or(b"UNKNOWN")
    }
}

struct App {
    out: Output,
    utf8: bool,
    follow: bool,
    cached: args::Cached,
    /// `--printf` (バックスラッシュのエスケープを解釈し、末尾に改行を付けない)。
    printf: bool,
    /// 各ファイルの出力の後ろに改行を付けるか (`-c` だけ。既定の書式は改行を含む)。
    trailing_newline: bool,
    /// `%N` の引用の方式。
    quoting: QuotingStyle,
    /// ユーザー名の検索結果 (同じ ID を何度も引かないようにする)。
    users: NameCache,
    /// グループ名の検索結果。
    groups: NameCache,
    time: HumanTime,
    /// マウントの一覧 (`%m` で初めて読む)。
    #[cfg(unix)]
    mounts: Option<Vec<sys::MountEntry>>,
}

impl App {
    fn new(file: File, opts: &Options, utf8: bool) -> App {
        App {
            out: Output {
                file,
                buf: Vec::with_capacity(fsh_common::OUT_BUF_SIZE),
                error: None,
                clean: false,
                broken: false,
            },
            utf8,
            follow: opts.dereference,
            cached: opts.cached,
            printf: opts.format.as_ref().is_some_and(|f| f.printf),
            trailing_newline: opts.format.as_ref().is_some_and(|f| !f.printf),
            quoting: QuotingStyle::Literal,
            users: NameCache::default(),
            groups: NameCache::default(),
            time: HumanTime::default(),
            #[cfg(unix)]
            mounts: None,
        }
    }

    /// 溜めた出力を書き出してからエラーメッセージを表示する (GNU の `error` と同じ順序)。
    fn error(&mut self, msg: impl std::fmt::Display) -> Result<(), Fatal> {
        self.out.flush()?;
        self.out.clean = true;
        fsh_common::report_error(PROG, msg);
        Ok(())
    }

    /// [`App::error`] のバイト列版。
    fn error_bytes(&mut self, msg: &[u8]) -> Result<(), Fatal> {
        self.out.flush()?;
        self.out.clean = true;
        fsh_common::report_error_bytes(PROG, msg);
        Ok(())
    }

    fn quoteaf(&self, name: &[u8]) -> String {
        shell_quote(name, Style::Always, self.utf8)
    }

    /// 環境変数 `QUOTING_STYLE` の方式 (stat.c の `getenv_quoting_style`)。
    fn getenv_quoting_style(&mut self) -> QuotingStyle {
        let Some(v) = std::env::var_os("QUOTING_STYLE") else {
            return QuotingStyle::ShellEscapeAlways;
        };
        let v = osstr::to_bytes(&v).into_owned();
        match fsh_common::argmatch::argmatch(&v, QUOTING_STYLE_ARGS) {
            Ok(s) => s,
            Err(_) => {
                fsh_common::report_error(
                    PROG,
                    format!(
                        "ignoring invalid value of environment variable QUOTING_STYLE: {}",
                        locale_quote_bytes(&v, self.utf8)
                    ),
                );
                QuotingStyle::ShellEscapeAlways
            }
        }
    }

    /// 1 つのファイルの情報を表示する (stat.c の `do_stat`)。成功なら `true`。
    fn do_stat(&mut self, name: &OsStr, format: &[u8], format2: &[u8]) -> Result<bool, Fatal> {
        let stdin = name == "-";
        let r = if stdin {
            match fsh_common::stdfds::closed_error(0) {
                Some(e) => Err(e),
                None => sys::stat(None, self.follow, self.cached, format_to_mask(format)),
            }
        } else {
            sys::stat(Some(name), self.follow, self.cached, format_to_mask(format))
        };
        let st = match r {
            Ok(st) => st,
            Err(e) => {
                let msg = if stdin {
                    format!("cannot stat standard input: {}", io_error_message(&e))
                } else {
                    format!(
                        "cannot {} {}: {}",
                        sys::STAT_NAME,
                        self.quoteaf(&osstr::to_bytes(name)),
                        io_error_message(&e)
                    )
                };
                self.error(msg)?;
                return Ok(false);
            }
        };
        let kind = st.mode & S_IFMT;
        let format = if kind == filemode::S_IFBLK || kind == filemode::S_IFCHR {
            format2
        } else {
            format
        };
        let fail = self.print_it(format, name, &Target::File { st: &st, stdin })?;
        Ok(!fail)
    }

    /// 1 つのファイルシステムの情報を表示する (stat.c の `do_statfs`)。成功なら `true`。
    fn do_statfs(&mut self, name: &OsStr, format: &[u8]) -> Result<bool, Fatal> {
        let bytes = osstr::to_bytes(name);
        if name == "-" {
            let msg = format!(
                "using {} to denote standard input does not work in file system mode",
                self.quoteaf(&bytes)
            );
            self.error(msg)?;
            return Ok(false);
        }
        let fs = match sys::statfs(name) {
            Ok(fs) => fs,
            Err(e) => {
                let msg = format!(
                    "cannot read file system information for {}: {}",
                    self.quoteaf(&bytes),
                    io_error_message(&e)
                );
                self.error(msg)?;
                return Ok(false);
            }
        };
        let fail = self.print_it(format, name, &Target::Fs(&fs))?;
        Ok(!fail)
    }

    /// 書式を解釈して出力する (stat.c の `print_it`)。失敗した指定子があれば `true`。
    fn print_it(
        &mut self,
        format: &[u8],
        name: &OsStr,
        target: &Target<'_>,
    ) -> Result<bool, Fatal> {
        let is_stat = matches!(target, Target::File { .. });
        let mut fail = false;
        let mut i = 0;
        while i < format.len() {
            match format[i] {
                b'%' => {
                    let len = format_code_offset(&format[i..]);
                    let prefix = &format[i..i + len];
                    let fmt_char = format.get(i + len).copied();
                    i += len;
                    match fmt_char {
                        None | Some(b'%') => {
                            if 1 < len {
                                let mut dest = prefix.to_vec();
                                dest.extend(fmt_char);
                                return Err(Fatal::Message(format!(
                                    "{}: invalid directive",
                                    locale_quote_bytes(&dest, self.utf8)
                                )));
                            }
                            self.out.put(b"%");
                            if fmt_char.is_none() {
                                break;
                            }
                        }
                        Some(c) => {
                            let mut m = c;
                            let mut modifier = 0;
                            if (c == b'H' || c == b'L')
                                && is_stat
                                && matches!(format.get(i + 1), Some(b'd' | b'r'))
                            {
                                modifier = c;
                                m = format[i + 1];
                                i += 1;
                            }
                            fail |= match target {
                                Target::File { st, stdin } => {
                                    self.print_stat(prefix, modifier, m, name, st, *stdin)?
                                }
                                Target::Fs(fs) => {
                                    self.print_statfs(prefix, m, name, fs);
                                    false
                                }
                            };
                        }
                    }
                }
                b'\\' if self.printf => {
                    i += 1;
                    match format.get(i).copied() {
                        Some(c @ b'0'..=b'7') => {
                            let mut v = u32::from(c - b'0');
                            let mut n = 1;
                            while n < 3 {
                                match format.get(i + 1) {
                                    Some(&d @ b'0'..=b'7') => {
                                        v = v * 8 + u32::from(d - b'0');
                                        i += 1;
                                        n += 1;
                                    }
                                    _ => break,
                                }
                            }
                            self.out.put(&[v as u8]);
                        }
                        Some(b'x') if format.get(i + 1).is_some_and(u8::is_ascii_hexdigit) => {
                            i += 1;
                            let mut v = hex_value(format[i]);
                            if format.get(i + 1).is_some_and(u8::is_ascii_hexdigit) {
                                i += 1;
                                v = v * 16 + hex_value(format[i]);
                            }
                            self.out.put(&[v]);
                        }
                        None => {
                            self.error("warning: backslash at end of format")?;
                            self.out.put(b"\\");
                            break;
                        }
                        Some(c) => {
                            let e = match c {
                                b'a' => 0x07,
                                b'b' => 0x08,
                                b'e' => 0x1b,
                                b'f' => 0x0c,
                                b'n' => b'\n',
                                b'r' => b'\r',
                                b't' => b'\t',
                                b'v' => 0x0b,
                                b'"' | b'\\' => c,
                                _ => {
                                    let mut msg = b"warning: unrecognized escape '\\".to_vec();
                                    msg.push(c);
                                    msg.push(b'\'');
                                    self.error_bytes(&msg)?;
                                    c
                                }
                            };
                            self.out.put(&[e]);
                        }
                    }
                }
                c => self.out.put(&[c]),
            }
            i += 1;
        }
        if self.trailing_newline {
            self.out.put(b"\n");
        }
        if self.out.broken {
            return Err(Fatal::BrokenPipe);
        }
        Ok(fail)
    }

    /// ファイルシステムの指定子 1 つを出力する (stat.c の `print_statfs`)。
    fn print_statfs(&mut self, prefix: &[u8], m: u8, name: &OsStr, fs: &FsStat) {
        let out = &mut self.out;
        match m {
            b'n' => out_string(out, prefix, &osstr::to_bytes(name)),
            b'i' => out_uint_x(out, prefix, fs.fsid),
            b'l' => match fs.namelen {
                Some(n) => {
                    out_uint(out, prefix, n);
                }
                None => out_string(out, prefix, b"?"),
            },
            b't' => match fs.ftype {
                Some(t) => out_uint_x(out, prefix, t),
                None => out.put(b"?"),
            },
            b'T' => out_string(out, prefix, &fs.type_name),
            b'b' => {
                out_int(out, prefix, fs.blocks);
            }
            b'f' => {
                out_int(out, prefix, fs.bfree);
            }
            b'a' => {
                out_int(out, prefix, fs.bavail);
            }
            b's' => {
                out_uint(out, prefix, fs.bsize);
            }
            b'S' => {
                let frsize = if fs.frsize == 0 { fs.bsize } else { fs.frsize };
                out_uint(out, prefix, frsize);
            }
            b'c' => {
                out_uint(out, prefix, fs.files);
            }
            b'd' => {
                out_int(out, prefix, fs.ffree);
            }
            _ => out.put(b"?"),
        }
    }

    /// ファイルの指定子 1 つを出力する (stat.c の `print_stat`)。失敗したら `true`。
    fn print_stat(
        &mut self,
        prefix: &[u8],
        modifier: u8,
        m: u8,
        name: &OsStr,
        st: &FileStat,
        stdin: bool,
    ) -> Result<bool, Fatal> {
        let _ = stdin;
        match m {
            b'n' => out_string(&mut self.out, prefix, &osstr::to_bytes(name)),
            b'N' => {
                let bytes = osstr::to_bytes(name);
                let q = quotearg(&bytes, self.quoting, self.utf8);
                out_string(&mut self.out, prefix, &q);
                if st.mode & S_IFMT == filemode::S_IFLNK {
                    match sys::read_link(name) {
                        Ok(target) => {
                            self.out.put(b" -> ");
                            let q = quotearg(&target, self.quoting, self.utf8);
                            out_string(&mut self.out, prefix, &q);
                            // GNU は最初の out_string で接頭辞を書き換えたまま使い回すため、
                            // 取り除いたフラグがちょうど 1 つなら変換文字の `s` が余分に残る
                            let stripped = prefix[1..]
                                .iter()
                                .take_while(|c| b"'-+ #0I".contains(c))
                                .filter(|&&c| c != b'-')
                                .count();
                            if stripped == 1 {
                                self.out.put(b"s");
                            }
                        }
                        Err(e) => {
                            let msg = format!(
                                "cannot read symbolic link {}: {}",
                                self.quoteaf(&bytes),
                                io_error_message(&e)
                            );
                            self.error(msg)?;
                            return Ok(true);
                        }
                    }
                }
            }
            b'd' | b'r' => {
                let dev = if m == b'd' { st.dev } else { st.rdev };
                let v = match modifier {
                    b'H' => sys::major(dev),
                    b'L' => sys::minor(dev),
                    _ => dev,
                };
                out_uint(&mut self.out, prefix, v);
            }
            b'D' => out_uint_x(&mut self.out, prefix, st.dev),
            b'R' => out_uint_x(&mut self.out, prefix, st.rdev),
            b'i' => {
                out_uint(&mut self.out, prefix, st.ino);
            }
            b'a' => out_uint_o(&mut self.out, prefix, u64::from(st.mode & 0o7777)),
            b'A' => {
                let s = filemode::filemodestring(st.mode);
                out_string(&mut self.out, prefix, &s[..10]);
            }
            b'f' => out_uint_x(&mut self.out, prefix, u64::from(st.mode)),
            b'F' => out_string(&mut self.out, prefix, file_type(st).as_bytes()),
            b'h' => {
                out_uint(&mut self.out, prefix, st.nlink);
            }
            b'u' => {
                out_uint(&mut self.out, prefix, u64::from(st.uid));
            }
            b'U' => {
                let s = self.users.get(st.uid, sys::user_name);
                out_string(&mut self.out, prefix, s);
            }
            b'g' => {
                out_uint(&mut self.out, prefix, u64::from(st.gid));
            }
            b'G' => {
                let s = self.groups.get(st.gid, sys::group_name);
                out_string(&mut self.out, prefix, s);
            }
            b'm' => return self.out_mount_point(prefix, name, st),
            b's' => {
                // POSIX の ls と同じく、負のサイズも符号無しで表示する
                out_uint(&mut self.out, prefix, st.size as u64);
            }
            b't' => out_uint_x(&mut self.out, prefix, sys::major(st.rdev)),
            b'T' => out_uint_x(&mut self.out, prefix, sys::minor(st.rdev)),
            b'B' => {
                out_uint(&mut self.out, prefix, 512);
            }
            b'b' => {
                out_uint(&mut self.out, prefix, st.blocks);
            }
            b'o' => {
                // gnulib の ST_BLKSIZE (範囲外なら DEV_BSIZE)
                let max = (usize::MAX / 8 + 1) as u64;
                let b = st.blksize;
                let v = if 0 < b && (b as u64) <= max {
                    b as u64
                } else {
                    512
                };
                out_uint(&mut self.out, prefix, v);
            }
            b'w' => match st.btime.filter(|t| t.nsec >= 0) {
                Some(t) => out_string(&mut self.out, prefix, self.time.format(t)),
                None => out_string(&mut self.out, prefix, b"-"),
            },
            b'W' => {
                let t = st.btime.filter(|t| t.nsec >= 0).unwrap_or_default();
                out_epoch_sec(&mut self.out, prefix, t.sec, t.nsec);
            }
            b'x' | b'y' | b'z' => {
                let t = match m {
                    b'x' => st.atime,
                    b'y' => st.mtime,
                    _ => st.ctime,
                };
                out_string(&mut self.out, prefix, self.time.format(t));
            }
            b'X' | b'Y' | b'Z' => {
                let t = match m {
                    b'X' => st.atime,
                    b'Y' => st.mtime,
                    _ => st.ctime,
                };
                out_epoch_sec(&mut self.out, prefix, t.sec, t.nsec);
            }
            b'C' => {
                let (ctx, fail) = match sys::security_context(name, self.follow) {
                    Ok(c) => (c, false),
                    Err(e) => {
                        let msg = format!(
                            "failed to get security context of {}: {}",
                            self.quoteaf(&osstr::to_bytes(name)),
                            io_error_message(&e)
                        );
                        self.error(msg)?;
                        (b"?".to_vec(), true)
                    }
                };
                out_string(&mut self.out, prefix, &ctx);
                return Ok(fail);
            }
            _ => self.out.put(b"?"),
        }
        Ok(false)
    }

    /// マウントポイントを出力する (stat.c の `out_mount_point`)。失敗したら `true`。
    #[cfg(unix)]
    fn out_mount_point(
        &mut self,
        prefix: &[u8],
        name: &OsStr,
        st: &FileStat,
    ) -> Result<bool, Fatal> {
        let mut fail = true;
        let mut bp: Option<Vec<u8>> = None;
        let mut mp: Option<Vec<u8>> = None;
        'print: {
            if self.follow || st.mode & S_IFMT != filemode::S_IFLNK {
                match std::fs::canonicalize(name) {
                    Err(e) => {
                        let msg = format!(
                            "failed to canonicalize {}: {}",
                            self.quoteaf(&osstr::to_bytes(name)),
                            io_error_message(&e)
                        );
                        self.error(msg)?;
                        break 'print;
                    }
                    Ok(resolved) => {
                        bp = self.find_bind_mount(&osstr::to_bytes(resolved.as_os_str()))?;
                        if bp.is_some() {
                            fail = false;
                            break 'print;
                        }
                    }
                }
            }
            if let Some(m) = self.find_mount_point(name, st)? {
                bp = self.find_bind_mount(&m)?;
                mp = Some(m);
                fail = false;
            }
        }
        let s: &[u8] = bp.as_deref().or(mp.as_deref()).unwrap_or(b"?");
        out_string(&mut self.out, prefix, s);
        Ok(fail)
    }

    /// マウントポイントを出力する (Windows はボリュームのルート)。失敗したら `true`。
    #[cfg(windows)]
    fn out_mount_point(
        &mut self,
        prefix: &[u8],
        name: &OsStr,
        _st: &FileStat,
    ) -> Result<bool, Fatal> {
        let (s, fail) = match sys::volume_root(name) {
            Ok(mut w) => {
                w.pop();
                (String::from_utf16_lossy(&w).into_bytes(), false)
            }
            Err(e) => {
                let msg = format!(
                    "failed to canonicalize {}: {}",
                    self.quoteaf(&osstr::to_bytes(name)),
                    io_error_message(&e)
                );
                self.error(msg)?;
                (b"?".to_vec(), true)
            }
        };
        out_string(&mut self.out, prefix, &s);
        Ok(fail)
    }

    /// bind マウントの元 (stat.c の `find_bind_mount`)。
    #[cfg(unix)]
    fn find_bind_mount(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>, Fatal> {
        use std::os::unix::fs::MetadataExt;
        if self.mounts.is_none() {
            match sys::mount_list() {
                Ok(list) => self.mounts = Some(list),
                Err(e) => {
                    self.mounts = Some(Vec::new());
                    self.error(format!(
                        "cannot read table of mounted file systems: {}",
                        io_error_message(&e)
                    ))?;
                }
            }
        }
        let Ok(name_stats) = std::fs::metadata(osstr::from_bytes(name)) else {
            return Ok(None);
        };
        for me in self.mounts.as_deref().unwrap_or_default() {
            if me.dummy && me.devname.first() == Some(&b'/') && me.mountdir == name {
                if let Ok(dev_stats) = std::fs::metadata(osstr::from_bytes(&me.devname)) {
                    if dev_stats.dev() == name_stats.dev() && dev_stats.ino() == name_stats.ino() {
                        return Ok(Some(me.devname.clone()));
                    }
                }
            }
        }
        Ok(None)
    }

    /// 親をたどってマウントポイントを探す (coreutils の `find_mount_point`)。
    #[cfg(unix)]
    fn find_mount_point(&mut self, name: &OsStr, st: &FileStat) -> Result<Option<Vec<u8>>, Fatal> {
        use std::os::unix::fs::MetadataExt;
        let cwd = match sys::SavedCwd::save() {
            Ok(c) => c,
            Err(e) => {
                self.error(format!(
                    "cannot get current directory: {}",
                    io_error_message(&e)
                ))?;
                return Ok(None);
            }
        };
        let mut mp = None;
        let mut last: (u64, u64);
        'done: {
            if st.mode & S_IFMT == filemode::S_IFDIR {
                last = (st.dev, st.ino);
                if let Err(e) = std::env::set_current_dir(name) {
                    let msg = format!(
                        "cannot change to directory {}: {}",
                        self.quoteaf(&osstr::to_bytes(name)),
                        io_error_message(&e)
                    );
                    self.error(msg)?;
                    return Ok(None);
                }
            } else {
                let dir = dir_name(&osstr::to_bytes(name));
                if let Err(e) = std::env::set_current_dir(osstr::from_bytes(&dir)) {
                    let msg = format!(
                        "cannot change to directory {}: {}",
                        self.quoteaf(&dir),
                        io_error_message(&e)
                    );
                    self.error(msg)?;
                    return Ok(None);
                }
                match std::fs::metadata(".") {
                    Ok(m) => last = (m.dev(), m.ino()),
                    Err(e) => {
                        let msg = format!(
                            "cannot stat current directory (now {}): {}",
                            self.quoteaf(&dir),
                            io_error_message(&e)
                        );
                        self.error(msg)?;
                        break 'done;
                    }
                }
            }
            loop {
                let m = match std::fs::metadata("..") {
                    Ok(m) => m,
                    Err(e) => {
                        let msg = format!("cannot stat '..': {}", io_error_message(&e));
                        self.error(msg)?;
                        break 'done;
                    }
                };
                if m.dev() != last.0 || m.ino() == last.1 {
                    break;
                }
                if let Err(e) = std::env::set_current_dir("..") {
                    let msg = format!("cannot change to directory '..': {}", io_error_message(&e));
                    self.error(msg)?;
                    break 'done;
                }
                last = (m.dev(), m.ino());
            }
            mp = std::env::current_dir()
                .ok()
                .map(|p| osstr::to_bytes(p.as_os_str()).into_owned());
        }
        if let Err(e) = cwd.restore() {
            return Err(Fatal::Message(format!(
                "failed to return to initial working directory: {}",
                io_error_message(&e)
            )));
        }
        Ok(mp)
    }
}

/// 16 進数の 1 文字の値。
fn hex_value(c: u8) -> u8 {
    match c {
        b'a'..=b'f' => c - b'a' + 10,
        b'A'..=b'F' => c - b'A' + 10,
        _ => c - b'0',
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks() {
        assert_eq!(format_to_mask(b"%s %10.3Y %"), mask::SIZE | mask::MTIME);
        assert_eq!(format_to_mask(b"%Hd %w"), mask::BTIME);
        assert_eq!(format_code_offset(b"%-#5.3x"), 6);
    }

    #[cfg(unix)]
    #[test]
    fn dir_names() {
        assert_eq!(dir_name(b"a/b"), b"a");
        assert_eq!(dir_name(b"a"), b".");
        assert_eq!(dir_name(b"/a"), b"/");
        assert_eq!(dir_name(b"a/b/"), b"a");
        assert_eq!(dir_name(b"a//b"), b"a");
        assert_eq!(dir_name(b"/"), b"/");
    }

    /// バッファの大きさを超える埋め草も、バッファを広げずに分けて書き出す。
    #[test]
    fn output_fill_is_chunked() {
        let path = std::env::temp_dir().join(format!("fsh-stat-fill-{}", std::process::id()));
        let file = File::create(&path).unwrap();
        let mut out = Output {
            file,
            buf: Vec::with_capacity(fsh_common::OUT_BUF_SIZE),
            error: None,
            clean: true,
            broken: false,
        };
        out.fill(b'x', 0);
        out.put(b"");
        assert!(out.clean, "0 バイトの出力は clean を変えない");
        let n = 3 * fsh_common::OUT_BUF_SIZE as u64 + 5;
        out.put(b"ab");
        out.fill(b'x', n);
        assert!(out.buf.len() <= fsh_common::OUT_BUF_SIZE);
        assert!(!out.clean);
        assert!(out.finish().is_ok());
        let data = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(data.len() as u64, n + 2);
        assert!(data.starts_with(b"abx") && data.iter().skip(2).all(|&c| c == b'x'));
    }

    #[test]
    fn years() {
        let mut v = Vec::new();
        push_year(&mut v, 999);
        push_year(&mut v, -5);
        assert_eq!(v, b"0999-005");
    }
}
