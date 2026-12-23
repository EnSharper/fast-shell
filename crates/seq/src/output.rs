//! 標準出力へのバッファ付きの書き込み。

use fsh_common::OutFile;
use std::io::{self, Write};

/// `fsh_common::OUT_BUF_SIZE` ごとに書き出すバッファ。
///
/// 数値の生成側が `buf` に直接追加し、[`Output::maybe_flush`] で一定量ごとに書き出す
/// (`BufWriter` の `write` の呼び出しを数値ごとに挟まないため)。
pub struct Output {
    file: OutFile,
    pub buf: Vec<u8>,
}

impl Output {
    /// 書き出す量の目安。
    pub const FLUSH_AT: usize = fsh_common::OUT_BUF_SIZE;

    pub fn new(file: OutFile) -> Self {
        Output {
            file,
            buf: Vec::with_capacity(Self::FLUSH_AT + 4096),
        }
    }

    /// バッファが目安の量を超えていれば書き出す。
    #[inline]
    pub fn maybe_flush(&mut self) -> io::Result<()> {
        if self.buf.len() >= Self::FLUSH_AT {
            self.flush()?;
        }
        Ok(())
    }

    /// バッファの内容をすべて書き出す。
    pub fn flush(&mut self) -> io::Result<()> {
        if !self.buf.is_empty() {
            let r = self.file.write_all(&self.buf);
            self.buf.clear();
            r?;
        }
        Ok(())
    }
}
