//! 入力の読み込み (ファイルを開く・行ごとに読む) と、エラーの表示形式。

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read};

use fsh_common::io_error_message;
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::safeio::safe_read;
use fsh_common::InFile;

use crate::word::be_word;

/// 処理を中断する理由。
#[derive(Debug)]
pub enum Failure {
    /// `sort: MSG` を表示して終了コード 2 で終了する。
    Fatal(Vec<u8>),
    /// 出力先のパイプが閉じられた (静かに終了する)。
    BrokenPipe,
}

impl Failure {
    pub fn fatal(msg: impl Into<Vec<u8>>) -> Failure {
        Failure::Fatal(msg.into())
    }
}

/// GNU の `sort_die (message, file)`: `MESSAGE: FILE: strerror`。
/// `file` が `None` なら標準出力。
pub fn die(message: &str, file: Option<&OsStr>, err: &io::Error, utf8: bool) -> Failure {
    let name = match file {
        Some(f) => shell_quote_os(f, Style::IfNeeded, utf8),
        None => shell_quote_os(OsStr::new("standard output"), Style::IfNeeded, utf8),
    };
    Failure::fatal(format!("{message}: {name}: {}", io_error_message(err)))
}

/// 入力ファイル `name` (`-` は標準入力) を開く。
pub fn open(name: &OsStr, utf8: bool) -> Result<Input, Failure> {
    open_raw(name).map_err(|e| die("open failed", Some(name), &e, utf8))
}

/// 入力ファイル `name` を開く (エラーは呼び出し元で表示する)。
pub fn open_raw(name: &OsStr) -> io::Result<Input> {
    let file = fsh_common::open_input(name)?;
    Ok(Input {
        file,
        name: name.to_owned(),
    })
}

/// 記述子が足りないことを表す OS のエラー番号。
pub fn too_many_files_errno() -> i32 {
    #[cfg(unix)]
    {
        libc::EMFILE
    }
    #[cfg(not(unix))]
    {
        // ERROR_TOO_MANY_OPEN_FILES
        4
    }
}

/// 記述子が足りずに開けなかったか (`EMFILE`・`ENFILE`)。
pub fn too_many_files(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        matches!(e.raw_os_error(), Some(libc::EMFILE | libc::ENFILE))
    }
    #[cfg(windows)]
    {
        // ERROR_TOO_MANY_OPEN_FILES
        e.raw_os_error() == Some(4)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = e;
        false
    }
}

/// 開いた入力。Windows でディレクトリを開いた場合は `file` が `None` (読むとエラー)。
pub struct Input {
    pub file: Option<InFile>,
    pub name: OsString,
}

impl Input {
    /// 通常ファイルならその大きさ。
    pub fn size_hint(&self) -> Option<u64> {
        let f = self.file.as_ref()?;
        fsh_common::regular_file_metadata(f)
            .ok()
            .flatten()
            .map(|m| m.len())
    }

    /// 最大 `limit` バイトを読み、`data` の後ろに加える。`limit` より少なければ入力の終わり。
    ///
    /// `Read for Input` を通すと、標準ライブラリが読み込む前に `data` の空きを 0 で埋める
    /// (`Read::read_buf` の既定の実装) ので、ファイルから直接読む。
    pub fn read_up_to(&mut self, limit: usize, data: &mut Vec<u8>) -> io::Result<usize> {
        match &self.file {
            Some(f) => {
                let f: &File = f;
                f.take(limit as u64).read_to_end(data)
            }
            None => Err(fsh_common::is_a_directory()),
        }
    }
}

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.file {
            Some(f) => f.read(buf),
            None => Err(fsh_common::is_a_directory()),
        }
    }
}

/// `head` の中の最初の `c` の位置。短い行の区切りを、`memchr` を呼ばずに探すのに使う。
#[inline(always)]
fn find_in_head(c: u8, head: &[u8; 8]) -> Option<usize> {
    const LOW: u64 = u64::from_ne_bytes([0x01; 8]);
    const HIGH: u64 = u64::from_ne_bytes([0x80; 8]);
    // `c` のバイトが 0 になる。最初の 0 のバイトの位置は正しく求まる (それより後ろの
    // バイトは、桁の借りで誤ることがある)
    let x = u64::from_le_bytes(*head) ^ (LOW * u64::from(c));
    let found = x.wrapping_sub(LOW) & !x & HIGH;
    (found != 0).then(|| found.trailing_zeros() as usize / 8)
}

/// [`line_code`] に入る行の先頭のバイト数。
pub const CODE_BYTES: usize = 7;
/// 行に続きがあることを表す、[`line_code`] の最下位のバイトの値。
pub const CODE_MORE: u64 = CODE_BYTES as u64 + 1;

/// 行の先頭の 7 バイト (足りなければ 0 で埋める) と、行の長さ (最大 [`CODE_MORE`])。
/// 値が異なれば行の順序も同じで、等しくて続きが無ければ行も等しい。
pub fn line_code(line: &[u8]) -> u64 {
    be_word(line) & !0xff | (line.len() as u64).min(CODE_MORE)
}

/// 行ごとに読む (マージと `-c` で使う)。
pub struct LineReader {
    reader: Box<dyn Read + Send>,
    buf: Vec<u8>,
    pos: usize,
    filled: usize,
    eof: bool,
    eol: u8,
}

/// 行を読むバッファの最小の大きさ。
const MIN_LINE_BUF: usize = 4096;

impl LineReader {
    pub fn new(reader: Box<dyn Read + Send>, eol: u8, bufsize: usize) -> LineReader {
        // 確保できなければ小さくする (メモリの上限が厳しいときに中断しない)
        let mut size = bufsize.max(MIN_LINE_BUF);
        while size > MIN_LINE_BUF && Vec::<u8>::new().try_reserve_exact(size).is_err() {
            size /= 2;
        }
        LineReader {
            reader,
            buf: vec![0; size],
            pos: 0,
            filled: 0,
            eof: false,
            eol,
        }
    }

    /// 次の行が区切りまでバッファにあれば、読み足さずにその範囲を返す。前に返した範囲も
    /// 有効なまま。
    #[inline]
    pub fn next_buffered(&mut self) -> Option<(usize, usize)> {
        let start = self.pos;
        let rest = &self.buf[start..self.filled];
        let short = rest
            .first_chunk::<8>()
            .and_then(|head| find_in_head(self.eol, head));
        let len = match short {
            Some(len) => len,
            None => memchr::memchr(self.eol, rest)?,
        };
        self.pos = start + len + 1;
        Some((start, start + len))
    }

    /// [`LineReader::next_buffered`] と同じ。行の [`line_code`] も返す。
    ///
    /// バッファの残りが 8 バイトより少ないときも `None` を返す。
    #[inline]
    pub fn next_coded(&mut self) -> Option<((usize, usize), u64)> {
        let start = self.pos;
        let rest = &self.buf[start..self.filled];
        let head = rest.first_chunk::<8>()?;
        let word = u64::from_be_bytes(*head);
        let (len, code) = match find_in_head(self.eol, head) {
            Some(len) => (len, word & !(!0 >> (8 * len)) | len as u64),
            None => (
                8 + memchr::memchr(self.eol, &rest[8..])?,
                word & !0xff | CODE_MORE,
            ),
        };
        self.pos = start + len + 1;
        Some(((start, start + len), code))
    }

    /// 次の行の範囲 (行末の区切りを含まない) を返す。範囲は次の呼び出しまで有効。
    pub fn next_line(&mut self) -> io::Result<Option<(usize, usize)>> {
        let mut searched = self.pos;
        loop {
            if let Some(p) = memchr::memchr(self.eol, &self.buf[searched..self.filled]) {
                let start = self.pos;
                let end = searched + p;
                self.pos = end + 1;
                return Ok(Some((start, end)));
            }
            if self.eof {
                if self.pos < self.filled {
                    let start = self.pos;
                    self.pos = self.filled;
                    return Ok(Some((start, self.filled)));
                }
                return Ok(None);
            }
            // 未処理の部分を先頭に寄せ、足りなければ広げて読み足す
            if self.pos > 0 {
                self.buf.copy_within(self.pos..self.filled, 0);
                self.filled -= self.pos;
                self.pos = 0;
            }
            searched = self.filled;
            if self.filled == self.buf.len() {
                self.grow()?;
            }
            let n = safe_read(&mut *self.reader, &mut self.buf[self.filled..])?;
            if n == 0 {
                self.eof = true;
            }
            self.filled += n;
        }
    }

    /// 長い行のためにバッファを広げる。倍に広げられなければ増やす量を減らしていき、
    /// 最小の量も確保できなければ `ErrorKind::OutOfMemory` (OS のエラー番号なし) を返す。
    fn grow(&mut self) -> io::Result<()> {
        let len = self.buf.len();
        let mut extra = len;
        while self.buf.try_reserve_exact(extra).is_err() {
            if extra <= MIN_LINE_BUF {
                return Err(io::Error::new(
                    io::ErrorKind::OutOfMemory,
                    "memory exhausted",
                ));
            }
            extra = (extra / 2).max(MIN_LINE_BUF);
        }
        self.buf.resize(len + extra, 0);
        Ok(())
    }

    pub fn buf(&self) -> &[u8] {
        &self.buf
    }
}
