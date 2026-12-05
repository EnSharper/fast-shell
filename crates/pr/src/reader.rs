//! 入力ストリーム (C の `FILE` の `getc`・`ungetc` に相当)。
//!
//! GNU の pr は 1 バイトずつ `getc` で読み、改ページ (`\f`) の次の 1 バイトを `ungetc` で戻す。
//! 同じ標準入力を複数の段で読む場合 (`pr -m - -`) もバッファを共有するため、同じ
//! [`Reader`] を共有して同じ順序で読む。

use std::fs::File;
use std::io::{self, Read};

/// `getc` が返す EOF。
pub const EOF: i32 = -1;

/// バッファ付きの入力。
pub struct Reader {
    file: Option<File>,
    buf: Box<[u8]>,
    pos: usize,
    len: usize,
    /// EOF に達した (glibc と同じく、`clearerr` するまで読まない)。
    eof: bool,
    /// 読み込みエラー (`ferror`)。
    error: Option<io::Error>,
    /// 通常ファイル以外 (パイプ・端末) か。読む前に出力を書き出す必要がある。
    pub interactive: bool,
}

impl Reader {
    /// `file` (`None` は読むとエラーになる Windows のディレクトリ) から読む。
    pub fn new(file: Option<File>) -> Self {
        let interactive = match &file {
            Some(f) => !matches!(fsh_common::regular_file_metadata(f), Ok(Some(_))),
            None => false,
        };
        Reader {
            file,
            buf: vec![0; fsh_common::IN_BUF_SIZE].into_boxed_slice(),
            pos: 0,
            len: 0,
            eof: false,
            error: None,
            interactive,
        }
    }

    /// 読むと常に `error` になる入力 (標準入力を複製できなかった場合)。
    pub fn with_error(error: io::Error) -> Self {
        let mut r = Reader::new(None);
        r.error = Some(error);
        r
    }

    /// 開いているファイル。
    pub fn file(&self) -> Option<&File> {
        self.file.as_ref()
    }

    /// 1 バイト読む。EOF か読み込みエラーなら [`EOF`]。
    #[inline(always)]
    pub fn getc(&mut self) -> i32 {
        if self.pos < self.len {
            let c = self.buf[self.pos];
            self.pos += 1;
            return i32::from(c);
        }
        self.getc_slow()
    }

    /// バッファに残っているデータ。
    #[inline(always)]
    pub fn buffered(&self) -> &[u8] {
        &self.buf[self.pos..self.len]
    }

    /// バッファの先頭から `n` バイトを読んだことにする。
    #[inline(always)]
    pub fn consume(&mut self, n: usize) {
        debug_assert!(self.pos + n <= self.len);
        self.pos += n;
    }

    #[cold]
    fn getc_slow(&mut self) -> i32 {
        if self.eof || self.error.is_some() {
            return EOF;
        }
        let Some(file) = self.file.as_mut() else {
            self.error = Some(is_a_directory());
            return EOF;
        };
        loop {
            match file.read(&mut self.buf) {
                Ok(0) => {
                    self.eof = true;
                    return EOF;
                }
                Ok(n) => {
                    self.len = n;
                    self.pos = 1;
                    return i32::from(self.buf[0]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    self.error = Some(e);
                    return EOF;
                }
            }
        }
    }

    /// 直前に読んだ 1 バイトを戻す (`ungetc`)。`c` が [`EOF`] なら何もしない。
    #[inline(always)]
    pub fn ungetc(&mut self, c: i32) {
        if c != EOF {
            debug_assert!(self.pos > 0);
            self.pos -= 1;
        }
    }

    /// 読み込みエラーを取り出し、EOF の状態を解除する (`ferror` と `clearerr`)。
    pub fn take_error(&mut self) -> Option<io::Error> {
        self.eof = false;
        self.error.take()
    }
}

/// Windows でディレクトリを読んだときのエラー (Unix の `EISDIR` と同じ文言にする)。
fn is_a_directory() -> io::Error {
    io::Error::other("Is a directory")
}
