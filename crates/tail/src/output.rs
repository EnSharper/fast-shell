//! 標準出力への書き込み・ヘッダ・エラー表示・入力の残りのコピー (GNU の `dump_remainder`)。

use std::ffi::OsStr;
use std::fmt::Display;
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};

use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, IN_BUF_SIZE, OUT_BUF_SIZE};

use crate::{sys, PROG};
use fsh_common::fastcopy;

/// 処理を打ち切るエラー。
#[derive(Debug)]
pub enum Fatal {
    /// 出力先のパイプの読み手が終了した (静かに終了する)。
    BrokenPipe,
    /// 標準出力への書き込みエラー (`error writing 'standard output'`)。
    Write(io::Error),
    /// 標準出力のバッファを書き出すときのエラー (GNU の `fflush` / `close_stdout` の
    /// `write error`)。
    Flush(io::Error),
    /// メッセージは表示済み。この終了コードで終了する。
    Exit(u8),
}

impl From<io::Error> for Fatal {
    fn from(e: io::Error) -> Self {
        if is_broken_pipe(&e) {
            Fatal::BrokenPipe
        } else {
            Fatal::Write(e)
        }
    }
}

/// [`Out::dump`] で読む量 (GNU の `dump_remainder` の `n_bytes`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    /// 入力の終わりまで (`COPY_TO_EOF`)。
    ToEof,
    /// 最大このバイト数まで。
    Bytes(u64),
    /// 1 回の読み込みで得られた分だけ (`COPY_A_BUFFER`)。
    OneBuffer,
}

/// 標準出力。
pub struct Out {
    w: BufWriter<File>,
    /// 次のヘッダが最初のものか (2 つ目以降は前に空行を入れる)。
    first_header: bool,
    /// read/write でコピーするときのバッファ (必要になるまで確保しない)。
    buf: Vec<u8>,
    /// ロケールが UTF-8 か (ファイル名のクォートに影響する)。
    pub utf8: bool,
}

impl Out {
    pub fn new(file: File, utf8: bool) -> Self {
        Out {
            w: BufWriter::with_capacity(OUT_BUF_SIZE, file),
            first_header: true,
            buf: Vec::new(),
            utf8,
        }
    }

    /// 出力先のファイル (バッファを経由しない)。
    pub fn file(&self) -> &File {
        self.w.get_ref()
    }

    pub fn write(&mut self, data: &[u8]) -> Result<(), Fatal> {
        Ok(self.w.write_all(data)?)
    }

    pub fn flush(&mut self) -> Result<(), Fatal> {
        self.w.flush().map_err(|e| match Fatal::from(e) {
            Fatal::Write(e) => Fatal::Flush(e),
            other => other,
        })
    }

    /// `==> NAME <==` を出力する (2 つ目以降は前に空行を入れる)。
    pub fn header(&mut self, pretty: &OsStr) -> Result<(), Fatal> {
        if !self.first_header {
            self.write(b"\n")?;
        }
        self.first_header = false;
        self.write(b"==> ")?;
        self.write(&fsh_common::osstr::to_bytes(pretty))?;
        self.write(b" <==\n")
    }

    /// `tail: MSG` を標準エラーに出力する。glibc の `error` と同じく、
    /// 先に標準出力を書き出して出力の順序を保つ。
    pub fn error(&mut self, msg: impl Display) -> Result<(), Fatal> {
        self.flush()?;
        fsh_common::report_error(PROG, msg);
        Ok(())
    }

    /// 常にクォートする (gnulib の `quoteaf`)。
    pub fn quoteaf(&self, name: &OsStr) -> String {
        shell_quote_os(name, Style::Always, self.utf8)
    }

    /// 必要な場合だけクォートする (gnulib の `quotef`)。
    pub fn quotef(&self, name: &OsStr) -> String {
        shell_quote_os(name, Style::IfNeeded, self.utf8)
    }

    /// `error reading NAME: ...` を表示する。
    pub fn read_error(&mut self, pretty: &OsStr, err: &io::Error) -> Result<(), Fatal> {
        let msg = format!(
            "error reading {}: {}",
            self.quoteaf(pretty),
            io_error_message(err)
        );
        self.error(msg)
    }

    /// 入力の現在位置から `limit` までを出力し、読んだバイト数を返す (GNU の `dump_remainder`)。
    ///
    /// 読み込みエラーは表示して終了する (`EAGAIN` なら読めた分で終える)。
    /// `header` が `Some` なら、1 バイト以上読めたときに先にヘッダを出力する。
    pub fn dump(
        &mut self,
        input: &mut File,
        limit: Limit,
        pretty: &OsStr,
        header: Option<&OsStr>,
    ) -> Result<u64, Fatal> {
        let mut total = 0u64;
        let mut remaining = match limit {
            Limit::ToEof => u64::MAX,
            Limit::Bytes(0) => return Ok(0),
            Limit::Bytes(n) => n,
            Limit::OneBuffer => IN_BUF_SIZE as u64,
        };
        // ヘッダが要る場合と 1 回だけ読む場合 (ブロッキングの追従) はカーネル内コピーを使わない
        if header.is_none() && limit != Limit::OneBuffer {
            self.flush()?;
            let (outcome, copied) = fastcopy::copy_limited(input, self.w.get_ref(), remaining);
            total += copied;
            if remaining != u64::MAX {
                remaining -= copied;
            }
            match outcome {
                fastcopy::Outcome::Done => return Ok(total),
                fastcopy::Outcome::BrokenPipe => return Err(Fatal::BrokenPipe),
                fastcopy::Outcome::Fallback => {}
            }
        }
        if self.buf.is_empty() {
            self.buf.resize(IN_BUF_SIZE, 0);
        }
        let mut header = header;
        while remaining > 0 {
            let want = remaining.min(self.buf.len() as u64) as usize;
            let n = match input.read(&mut self.buf[..want]) {
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if sys::is_eagain(&e) => break,
                Err(e) => {
                    self.read_error(pretty, &e)?;
                    return Err(Fatal::Exit(1));
                }
            };
            if n == 0 {
                break;
            }
            if let Some(h) = header.take() {
                self.header(h)?;
            }
            self.w.write_all(&self.buf[..n])?;
            total += n as u64;
            if limit == Limit::OneBuffer {
                break;
            }
            if remaining != u64::MAX {
                remaining -= n as u64;
            }
        }
        Ok(total)
    }
}
