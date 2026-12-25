//! 標準出力への書き込み。
//!
//! 細かい断片 (フィールドや区切り) を [`OUT_BUF_SIZE`] のバッファに溜め、
//! 溜まったときと、入力を 1 回読んで処理し終えたときに書き出す
//! (対話的な入力でもすぐに表示される)。
//!
//! # 書き込みエラーの報告
//!
//! GNU cut は stdio (大きさ `st_blksize` のバッファ) で出力するため、書き込みエラー
//! (`/dev/full` 等) に気付く時点がバッファの状態で変わる。
//!
//! - 出力でバッファがあふれて書き出しに失敗すると、その場で `write error: ...` と表示して終了する。
//! - エラーメッセージの表示 (`error()`) は先に stdout を書き出す。ここで失敗するとエラーの
//!   状態だけが残り、バッファは空になる (処理は続ける)。
//! - 終了時の `close_stdout` は、バッファに残りがあって書き出しに失敗すれば
//!   `write error: ...`、残りが無く以前に失敗していれば errno の無い `write error` と表示する。
//!
//! 本実装は実際の書き込みを GNU とは異なる単位で行うので、GNU のバッファの量だけを数え、
//! 書き込みに失敗した後は GNU が気付く時点で報告する (失敗は以降も続くものとみなす)。

use std::io::{self, Write};

use fsh_common::out::stdio_block_size;
use fsh_common::OutFile;
use fsh_common::{is_broken_pipe, OUT_BUF_SIZE};

/// 書き込みエラーで処理を打ち切る理由。
#[derive(Debug)]
pub enum WriteFailure {
    /// 読み手が終了した (静かに終了する)。
    BrokenPipe,
    /// `write error: ...`。
    Error(io::Error),
    /// errno を表示しない `write error`。
    NoErrno,
    /// 先頭のフィールドを溜めるメモリを確保できない (GNU の `xalloc_die`)。
    NoMemory,
}

/// 短いデータとみなす長さ (この単位で写す)。
const SMALL: usize = 32;

/// 標準出力。
pub struct Out {
    file: OutFile,
    buf: Vec<u8>,
    /// 実際の書き込みで起きたエラー (EPIPE 以外)。以降の出力は捨てる。
    failed: Option<io::Error>,
    /// 読み手が終了した。
    broken_pipe: bool,
    /// GNU の stdio のバッファの大きさ (`st_blksize`)。
    gnu_block: u64,
    /// GNU の stdio のバッファに溜まっている量 (推定)。
    gnu_fill: u64,
    /// GNU で stdout にエラーの状態が残っているか (`ferror`)。
    gnu_error: bool,
    /// GNU ならこの時点までに書き込みエラーで終了している。
    gnu_fatal: bool,
    /// [`Out::append`] でメモリを確保できなかった。以降の出力は捨てる。
    no_memory: bool,
}

impl Out {
    pub fn new(file: impl Into<OutFile>) -> Self {
        let file = file.into();
        let gnu_block = stdio_block_size(&file);
        Out {
            file,
            buf: Vec::with_capacity(OUT_BUF_SIZE + SMALL),
            failed: None,
            broken_pipe: false,
            gnu_block,
            gnu_fill: 0,
            gnu_error: false,
            gnu_fatal: false,
            no_memory: false,
        }
    }

    /// `data` を出力する。
    #[inline]
    pub fn put(&mut self, data: &[u8]) {
        if self.buf.len() + data.len() <= OUT_BUF_SIZE {
            self.buf.extend_from_slice(data);
        } else {
            self.put_slow(data);
        }
    }

    /// `src[start..end]` を出力する。短ければ、長さによらず 32 バイトを写して `memcpy` の呼び出しを
    /// 避ける (余分に写した部分は次の出力で上書きする)。
    #[inline(always)]
    pub fn put_range(&mut self, src: &[u8], start: usize, end: usize) {
        let n = end - start;
        let len = self.buf.len();
        if n <= SMALL && len + n <= OUT_BUF_SIZE {
            if let Some(chunk) = src.get(start..start + SMALL) {
                if let Some(room) = self.buf.spare_capacity_mut().first_chunk_mut::<SMALL>() {
                    // SAFETY: `chunk` と `room` はどちらも 32 バイトで、別の領域。写した 32 バイトの
                    // うち先頭の `n` (32 以下) バイトだけを `buf` に加える。
                    unsafe {
                        room.as_mut_ptr()
                            .cast::<u8>()
                            .copy_from_nonoverlapping(chunk.as_ptr(), SMALL);
                        self.buf.set_len(len + n);
                    }
                    return;
                }
            }
        }
        self.put(&src[start..end]);
    }

    /// 1 バイトを出力する。
    #[inline]
    pub fn byte(&mut self, b: u8) {
        if self.buf.len() >= OUT_BUF_SIZE {
            self.flush();
        }
        self.buf.push(b);
    }

    #[cold]
    fn put_slow(&mut self, data: &[u8]) {
        self.flush();
        if data.len() >= OUT_BUF_SIZE {
            self.write_out(data);
        } else {
            self.buf.extend_from_slice(data);
        }
    }

    /// 溜めている出力を書き出す。
    pub fn flush(&mut self) {
        if !self.buf.is_empty() {
            let buf = std::mem::take(&mut self.buf);
            self.write_out(&buf);
            self.buf = buf;
            self.buf.clear();
        }
    }

    fn write_out(&mut self, data: &[u8]) {
        if self.failed.is_none() && !self.broken_pipe && !self.no_memory {
            match self.file.write_all(data) {
                Ok(()) => {}
                Err(e) if is_broken_pipe(&e) => self.broken_pipe = true,
                Err(e) => self.failed = Some(e),
            }
        }
        self.account(data.len() as u64);
    }

    /// 溜めているフィールド `field` に `data` を加える。確保できなければそれまでの出力を書き出し、
    /// 次の [`Out::check`] を [`WriteFailure::NoMemory`] にする。
    pub fn append(&mut self, field: &mut Vec<u8>, data: &[u8]) {
        // 2 倍にできなければ必要な分だけ広げる
        if field
            .try_reserve(data.len())
            .or_else(|_| field.try_reserve_exact(data.len()))
            .is_err()
        {
            self.flush();
            self.no_memory = true;
            return;
        }
        field.extend_from_slice(data);
    }

    /// GNU の stdio で `n` バイトを出力したときのバッファの動きをたどる。
    fn account(&mut self, n: u64) {
        let total = self.gnu_fill + n;
        if total > self.gnu_block {
            // バッファがあふれて書き出す (残りは溜める)
            if self.failed.is_some() {
                self.gnu_fatal = true;
            }
            self.gnu_fill = (total - 1) % self.gnu_block + 1;
        } else {
            self.gnu_fill = total;
        }
    }

    /// 書き出した結果、処理を打ち切るべきか (GNU ならこの時点までに終了しているか)。
    pub fn check(&mut self) -> Result<(), WriteFailure> {
        if self.broken_pipe {
            return Err(WriteFailure::BrokenPipe);
        }
        if self.no_memory {
            return Err(WriteFailure::NoMemory);
        }
        if self.gnu_fatal {
            if let Some(e) = self.failed.take() {
                return Err(WriteFailure::Error(e));
            }
        }
        Ok(())
    }

    /// エラーメッセージを表示する前の書き出し (GNU の `error()` の中の `fflush`)。
    pub fn flush_before_error(&mut self) -> Result<(), WriteFailure> {
        self.flush();
        self.check()?;
        if self.gnu_fill > 0 {
            if self.failed.is_some() {
                self.gnu_error = true;
            }
            self.gnu_fill = 0;
        }
        Ok(())
    }

    /// 終了時の処理 (GNU の `close_stdout`)。
    pub fn close(&mut self) -> Result<(), WriteFailure> {
        self.flush();
        self.check()?;
        match self.failed.take() {
            None => Ok(()),
            Some(e) if self.gnu_fill > 0 || !self.gnu_error => Err(WriteFailure::Error(e)),
            Some(_) => Err(WriteFailure::NoErrno),
        }
    }

    /// これまでに起きた書き込みエラー (テスト用)。
    #[cfg(test)]
    pub fn failed(&self) -> bool {
        self.failed.is_some() || self.broken_pipe
    }
}
