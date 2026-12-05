//! 複数のファイルを連結した入力 (GNU od の `open_next_file` / `check_and_close` /
//! `skip` / `read_block` / `read_char`)。
//!
//! GNU は stdio で読むが、本実装は大きなバッファで読む。次の点は GNU と同じ結果になるように
//! している。
//!
//! - 次のファイルへの切り替え (前のファイルの読み込みエラーの報告と次のファイルを開く際の
//!   エラーの報告) は、今のファイルの残りでは足りない読み込みを求められた時点で行う。
//! - `-N` を指定したときは、GNU (バッファなしの stdio) と同じく必要な量を超えて読まない
//!   (標準入力に残るファイル位置が同じになる)。

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

use fsh_common::quote::{shell_quote, Style};
use fsh_common::{io_error_message, osstr};

/// 読み込みバッファの大きさ。
const BUF_SIZE: usize = 256 * 1024;

/// 読み飛ばしで読むときの 1 回の量 (GNU の `BUFSIZ`)。
const SKIP_CHUNK: usize = 8192;

/// 開いているファイル。
struct Current {
    file: File,
    /// 表示用の名前 (`-` なら `standard input`)。
    display: Vec<u8>,
    /// 標準入力か。
    is_stdin: bool,
    /// 読み込みで起きたエラー。設定後は EOF として扱う。
    error: Option<io::Error>,
    /// EOF に達したか。
    eof: bool,
}

/// 連結した入力。
pub struct Input {
    names: Vec<OsString>,
    next: usize,
    cur: Option<Current>,
    buf: Vec<u8>,
    pos: usize,
    len: usize,
    /// これ以上読んでよいバイト数 (`-N`)。
    limit: Option<u64>,
    utf8: bool,
    /// 前回の [`Input::take_error`] 以降にエラーがあったか。
    error: bool,
}

impl Input {
    pub fn new(names: Vec<OsString>, utf8: bool) -> Input {
        Input {
            names,
            next: 0,
            cur: None,
            buf: Vec::new(),
            pos: 0,
            len: 0,
            limit: None,
            utf8,
            error: false,
        }
    }

    /// 開いているファイルがあるか (GNU の `in_stream != NULL`)。
    pub fn is_open(&self) -> bool {
        self.cur.is_some()
    }

    /// これ以降に読む量の上限を設定する。
    pub fn set_limit(&mut self, limit: Option<u64>) {
        self.limit = limit;
    }

    /// 前回の呼び出し以降に (ファイルを開く・読む際の) エラーがあったかを返し、記録を消す。
    pub fn take_error(&mut self) -> bool {
        std::mem::take(&mut self.error)
    }

    fn quoted(&self, name: &[u8]) -> String {
        shell_quote(name, Style::IfNeeded, self.utf8)
    }

    fn report(&mut self, name: &[u8], err: &io::Error) {
        let msg = format!("{}: {}", self.quoted(name), io_error_message(err));
        fsh_common::report_error(crate::PROG, msg);
        self.error = true;
    }

    /// 次に開けるファイルを開く (`open_next_file`)。開けなかったファイルはエラーを表示して飛ばす。
    pub fn open_next_file(&mut self) {
        while self.next < self.names.len() {
            let name = &self.names[self.next];
            self.next += 1;
            let is_stdin = name == "-";
            let (opened, display) = if is_stdin {
                (fsh_common::stdin_file(), b"standard input".to_vec())
            } else {
                (File::open(name), osstr::to_bytes(name).into_owned())
            };
            match opened {
                Ok(file) => {
                    self.cur = Some(Current {
                        file,
                        display,
                        is_stdin,
                        error: None,
                        eof: false,
                    });
                    return;
                }
                Err(e) => self.report(&display, &e),
            }
        }
    }

    /// 今のファイルを閉じて読み込みエラーを報告し (`check_and_close`)、次のファイルを開く。
    fn advance(&mut self) {
        if let Some(cur) = self.cur.take() {
            if let Some(e) = &cur.error {
                self.report(&cur.display, e);
            }
        }
        self.open_next_file();
    }

    /// バッファに未読のデータがあるようにする。全入力の終わりなら偽。
    pub fn fill(&mut self) -> bool {
        if self.pos < self.len {
            return true;
        }
        loop {
            let Some(cur) = self.cur.as_mut() else {
                return false;
            };
            if cur.eof {
                self.advance();
                continue;
            }
            let want = match self.limit {
                Some(0) => return false,
                Some(n) => n.min(BUF_SIZE as u64) as usize,
                None => BUF_SIZE,
            };
            if self.buf.len() < want {
                self.buf.resize(want, 0);
            }
            match read_retry(&mut cur.file, &mut self.buf[..want]) {
                Ok(0) => cur.eof = true,
                Ok(n) => {
                    if let Some(l) = self.limit.as_mut() {
                        *l -= n as u64;
                    }
                    self.pos = 0;
                    self.len = n;
                    return true;
                }
                Err(e) => {
                    cur.error = Some(e);
                    cur.eof = true;
                }
            }
        }
    }

    /// バッファの未読のデータ。
    #[inline]
    pub fn buffered(&self) -> &[u8] {
        &self.buf[self.pos..self.len]
    }

    /// バッファの未読のデータのうち `n` バイトを読んだことにする。
    #[inline]
    pub fn consume(&mut self, n: usize) {
        debug_assert!(self.pos + n <= self.len);
        self.pos += n;
    }

    /// `dst` を埋めるまで読む (`read_block`)。読んだバイト数を返す。
    pub fn read_block(&mut self, dst: &mut [u8]) -> usize {
        let mut filled = 0;
        while filled < dst.len() && self.fill() {
            let avail = self.buffered();
            let n = avail.len().min(dst.len() - filled);
            dst[filled..filled + n].copy_from_slice(&avail[..n]);
            self.consume(n);
            filled += n;
        }
        filled
    }

    /// 1 バイト読む (`read_char`)。全入力の終わりなら `None`。
    #[inline]
    pub fn read_char(&mut self) -> Option<u8> {
        if !self.fill() {
            return None;
        }
        let c = self.buf[self.pos];
        self.pos += 1;
        Some(c)
    }

    /// 終了時の処理。標準入力を読み終えていなければ、glibc の `fclose` と同じく
    /// ファイル位置を読んだところまで戻す (バッファに読み込んだ未使用の分を戻す)。
    pub fn finish(&mut self) {
        let unread = (self.len - self.pos) as i64;
        if let Some(cur) = self.cur.as_mut() {
            if cur.is_stdin && unread > 0 && can_seek(&cur.file) {
                let _ = cur.file.seek(SeekFrom::Current(-unread));
            }
        }
    }

    /// `n` バイト読み飛ばす (`skip`)。読み飛ばしきれなければ `Err(())`。
    ///
    /// 通常ファイルはサイズを見て、そのファイルを丸ごと飛ばすかシークする。
    /// それ以外はシークを試み、できなければ読んで捨てる。
    pub fn skip(&mut self, mut n: u64) -> Result<(), ()> {
        if n == 0 {
            return Ok(());
        }
        debug_assert!(self.pos == self.len, "skip must be called before reading");
        while let Some(cur) = self.cur.as_mut() {
            // (通常ファイルか, サイズ, ブロックの大きさ)
            let stat = match cur.file.metadata() {
                Ok(meta) => Ok((
                    matches!(fsh_common::regular_file_metadata(&cur.file), Ok(Some(_))),
                    meta.len(),
                    block_size(&meta),
                )),
                // Windows ではコンソール等で失敗しうる (CRT の `_fstat` は成功する) ため、
                // 通常ファイルではないものとして扱う
                #[cfg(windows)]
                Err(_) => Ok((false, 0, 0)),
                #[cfg(not(windows))]
                Err(e) => Err(e),
            };
            match stat {
                Ok((regular, size, blksize)) => {
                    if regular && blksize < size {
                        if size < n {
                            n -= size;
                        } else {
                            if let Err(e) = seek_forward(&mut cur.file, n) {
                                cur.error = Some(e);
                                cur.eof = true;
                            }
                            n = 0;
                        }
                    } else if !regular
                        && can_seek(&cur.file)
                        && seek_forward(&mut cur.file, n).is_ok()
                    {
                        n = 0;
                    } else {
                        let mut scratch = vec![0u8; SKIP_CHUNK];
                        while n > 0 {
                            let want = n.min(SKIP_CHUNK as u64) as usize;
                            match read_retry(&mut cur.file, &mut scratch[..want]) {
                                Ok(0) => break,
                                Ok(got) => n -= got as u64,
                                Err(_) => {
                                    // GNU はエラーを記録したまま (報告せずに) このファイルを
                                    // 使い続け、次に読んだときのエラーとして報告する
                                    self.error = true;
                                    n = 0;
                                    break;
                                }
                            }
                        }
                    }
                    if n == 0 {
                        break;
                    }
                }
                Err(e) => {
                    let display = cur.display.clone();
                    self.report(&display, &e);
                }
            }
            self.advance();
        }
        if n != 0 {
            return Err(());
        }
        Ok(())
    }
}

/// シークを試してよいか。
///
/// Windows ではパイプ等に対するシークが失敗せずに何もしない (位置が進まない) ため、
/// ディスク上のファイル以外はシークできないとみなす。Unix では `lseek` の結果に任せる。
fn can_seek(file: &File) -> bool {
    #[cfg(windows)]
    {
        matches!(fsh_common::regular_file_metadata(file), Ok(Some(_)))
    }
    #[cfg(not(windows))]
    {
        let _ = file;
        true
    }
}

/// `ST_BLKSIZE` (Unix 以外は gnulib の既定の 512)。
fn block_size(meta: &std::fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.blksize()
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        512
    }
}

/// 現在位置から `n` バイト進める (`fseeko (f, n, SEEK_CUR)`)。
fn seek_forward(file: &mut File, n: u64) -> io::Result<()> {
    let off = i64::try_from(n).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    file.seek(SeekFrom::Current(off)).map(|_| ())
}

/// EINTR を再試行する `read`。
fn read_retry(file: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        match file.read(buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            r => return r,
        }
    }
}
