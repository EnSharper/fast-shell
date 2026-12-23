//! 標準出力への書き込み。
//!
//! 行はバッファ (`Vec<u8>`) に直接組み立て、一定量を超えたら書き出す。

use std::io::{self, Write};

use fsh_common::is_broken_pipe;
use fsh_common::OutFile;

/// これを超えたら書き出す。
const FLUSH_AT: usize = fsh_common::OUT_BUF_SIZE;

/// 処理を打ち切るエラー。
#[derive(Debug)]
pub enum Fatal {
    /// 読み手が終了した (静かに終了する)。
    BrokenPipe,
    /// 書き込みエラー。
    Write(io::Error),
}

/// 標準出力。
pub struct Output {
    file: OutFile,
    pub buf: Vec<u8>,
}

impl Output {
    pub fn new(file: OutFile) -> Self {
        Output {
            file,
            buf: Vec::with_capacity(FLUSH_AT + 4096),
        }
    }

    /// バッファが一定量を超えていれば書き出す。
    #[inline]
    pub fn maybe_flush(&mut self) -> Result<(), Fatal> {
        if self.buf.len() >= FLUSH_AT {
            self.flush()
        } else {
            Ok(())
        }
    }

    /// バッファをすべて書き出す。
    pub fn flush(&mut self) -> Result<(), Fatal> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let result = self.file.write_all(&self.buf);
        self.buf.clear();
        match result {
            Ok(()) => Ok(()),
            Err(e) if is_broken_pipe(&e) => Err(Fatal::BrokenPipe),
            Err(e) => Err(Fatal::Write(e)),
        }
    }
}
