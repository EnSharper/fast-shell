//! 標準出力。
//!
//! `fsh_common::OUT_BUF_SIZE` のバッファに溜めて書き出す。`BufWriter` と同じ役割だが、
//! 1 バイトの追加 ([`Out::push`]) と、バッファより大きいデータの直接の書き込みを
//! 分岐の少ない形で行う。エラーメッセージを表示する前には溜めた出力を書き出す
//! (GNU の `error()` が `stdout` を `fflush` するのと同じ順序にする)。

use std::fs::File;
use std::io::{self, Write};

use fsh_common::OUT_BUF_SIZE;

/// 標準出力。
pub struct Out {
    file: File,
    buf: Vec<u8>,
    /// エラーメッセージの表示前の書き出しで起きたエラー (次の書き込みで返す)。
    deferred: Option<io::Error>,
}

impl Out {
    pub fn new(file: File) -> Self {
        Out {
            file,
            buf: Vec::with_capacity(OUT_BUF_SIZE),
            deferred: None,
        }
    }

    /// `data` を書く。
    #[inline]
    pub fn write(&mut self, data: &[u8]) -> io::Result<()> {
        if data.len() <= OUT_BUF_SIZE - self.buf.len() {
            self.buf.extend_from_slice(data);
            Ok(())
        } else {
            self.write_slow(data)
        }
    }

    #[cold]
    fn write_slow(&mut self, data: &[u8]) -> io::Result<()> {
        self.flush()?;
        if data.len() >= OUT_BUF_SIZE {
            self.file.write_all(data)
        } else {
            self.buf.extend_from_slice(data);
            Ok(())
        }
    }

    /// 1 バイトを書く。
    #[inline]
    pub fn push(&mut self, b: u8) -> io::Result<()> {
        if self.buf.len() >= OUT_BUF_SIZE {
            self.flush()?;
        }
        self.buf.push(b);
        Ok(())
    }

    /// 溜めている出力を書き出す。
    pub fn flush(&mut self) -> io::Result<()> {
        if let Some(e) = self.deferred.take() {
            return Err(e);
        }
        if self.buf.is_empty() {
            return Ok(());
        }
        let r = self.file.write_all(&self.buf);
        self.buf.clear();
        r
    }

    /// 溜めている出力を書き出してから、エラーメッセージを `PROG: MSG` の形で表示する。
    /// 書き出しのエラーは次の書き込み (か終了時の [`Out::flush`]) で返す。
    pub fn report_error(&mut self, msg: &str) {
        if let Err(e) = self.flush() {
            self.deferred = Some(e);
        }
        fsh_common::report_error(crate::PROG, msg);
    }
}
