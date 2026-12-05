//! 入力ファイルの読み込み (GNU の stdio の `getc` に当たる部分)。

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};

use fsh_common::out::Out;
use fsh_common::scan;

/// バッファ付きの入力。
pub struct Reader {
    /// `None` は Windows で開けなかったディレクトリ (読むと `Is a directory` になる)。
    file: Option<File>,
    /// 通常ファイルか (通常ファイル以外は、読み込みで待つ前に溜めた出力を書き出す)。
    regular: bool,
    buf: Vec<u8>,
    /// バッファの大きさ (最初の読み込みで確保する)。
    buf_size: usize,
    pos: usize,
    end: usize,
    /// 入力の終わり (かエラー) に達した。
    eof: bool,
    /// 読み込みエラー (GNU の `ferror`)。
    err: Option<io::Error>,
}

/// `name` (`-` は標準入力) を開く。Windows ではディレクトリを開くとアクセス拒否になるため、
/// Unix (開けるが読むと EISDIR) と同じく読み込みエラーになる入力にする。
pub fn open(name: &OsStr, buf_size: usize) -> io::Result<Reader> {
    let opened = if name == "-" {
        fsh_common::stdin_file()
    } else {
        File::open(name)
    };
    match opened {
        Ok(file) => Ok(Reader::new(Some(file), buf_size)),
        Err(e)
            if cfg!(windows)
                && e.kind() == io::ErrorKind::PermissionDenied
                && fs::metadata(name).is_ok_and(|m| m.is_dir()) =>
        {
            Ok(Reader::new(None, buf_size))
        }
        Err(e) => Err(e),
    }
}

impl Reader {
    fn new(file: Option<File>, buf_size: usize) -> Self {
        let regular = file
            .as_ref()
            .is_some_and(|f| matches!(fsh_common::regular_file_metadata(f), Ok(Some(_))));
        Reader {
            file,
            regular,
            buf: Vec::new(),
            buf_size,
            pos: 0,
            end: 0,
            eof: false,
            err: None,
        }
    }

    /// 読んでいないデータがあるか。無ければ読み込み、入力の終わりかエラーなら偽。
    /// 待つ可能性がある入力では、読む前に `out` を書き出す (エラーはそのまま返す)。
    #[inline]
    pub fn fill(&mut self, out: &mut Out) -> io::Result<bool> {
        if self.pos < self.end {
            return Ok(true);
        }
        self.fill_slow(out)
    }

    #[cold]
    fn fill_slow(&mut self, out: &mut Out) -> io::Result<bool> {
        if self.eof {
            return Ok(false);
        }
        if !self.regular {
            out.flush()?;
        }
        if self.buf.is_empty() {
            self.buf = vec![0; self.buf_size];
        }
        self.pos = 0;
        self.end = 0;
        let result = match self.file.as_mut() {
            None => Err(io::Error::other("Is a directory")),
            Some(file) => loop {
                match file.read(&mut self.buf) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    r => break r,
                }
            },
        };
        match result {
            Ok(0) => self.eof = true,
            Ok(n) => self.end = n,
            Err(e) => {
                self.eof = true;
                self.err = Some(e);
            }
        }
        Ok(self.end > 0)
    }

    /// 読んでいないデータ (空でないことを [`Reader::fill`] で確認してから使う)。
    #[inline]
    pub fn data_mut(&mut self) -> &mut [u8] {
        &mut self.buf[self.pos..self.end]
    }

    /// 読んでいないデータをすべて使った。
    #[inline]
    pub fn consume_all(&mut self) {
        self.pos = self.end;
    }

    /// 行の区切り `delim` の直前までを `out` に書き、区切りを読み飛ばす。
    /// 区切りが無ければ入力の終わり (かエラー) まで書く。
    #[inline]
    pub fn copy_line(&mut self, out: &mut Out, delim: u8) -> io::Result<()> {
        loop {
            let data = &self.buf[self.pos..self.end];
            // 読み込んだデータの後ろもバッファの中なら読む (短い行で 1 バイトずつ調べないため)
            if let Some(i) = scan::find_in(delim, &self.buf, self.pos, data.len()) {
                out.write(&data[..i])?;
                self.pos += i + 1;
                return Ok(());
            }
            out.write(data)?;
            self.pos = self.end;
            if !self.fill(out)? {
                return Ok(());
            }
        }
    }

    /// 読み込みエラーを取り出す。
    pub fn take_error(&mut self) -> Option<io::Error> {
        self.err.take()
    }

    /// 入力の終わりの状態を消す (GNU の `clearerr`。端末なら続きを読める)。
    pub fn clear_eof(&mut self) {
        self.eof = false;
        self.err = None;
    }
}
