//! 出力先 (ファイル・フィルタのパイプ・標準出力) と、stdio を模したバッファ。

use fsh_common::OutFile;
use std::fs::File;
use std::io::{self, Write};

use fsh_common::process::{Child, ChildStdin};

use crate::sys;

/// 致命的なエラー。`main` で表示して終了する。
#[derive(Debug)]
pub enum Fatal {
    /// `split: MSG` を表示して `code` で終了する。
    Exit { msg: Vec<u8>, code: u8 },
    /// 標準出力の読み手が終了した (静かに終了する)。
    BrokenPipe,
}

impl Fatal {
    /// 終了コード 1 のエラー。
    pub fn new(msg: impl Into<Vec<u8>>) -> Fatal {
        Fatal::Exit {
            msg: msg.into(),
            code: 1,
        }
    }
}

/// 書き込み先。
pub enum Target {
    File(OutFile),
    Pipe(ChildStdin),
    /// 起動に失敗したフィルタ (書き込むと EPIPE になる)。
    Dead,
}

impl Target {
    /// `full_write` 相当。
    pub fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        match self {
            Target::File(f) => f.write_all(data),
            Target::Pipe(p) => p.write_all(data),
            Target::Dead => {
                if data.is_empty() {
                    Ok(())
                } else {
                    Err(sys::epipe())
                }
            }
        }
    }

    /// 出力先を閉じ、ファイルなら `close` のエラーを返す (パイプの `close` は失敗しない)。
    pub fn close(self) -> io::Result<()> {
        match self {
            Target::File(f) => f.close(),
            Target::Pipe(_) | Target::Dead => Ok(()),
        }
    }

    pub fn as_file(&self) -> Option<&File> {
        match self {
            Target::File(f) => Some(f),
            _ => None,
        }
    }
}

/// glibc の `FILE` の全バッファリング (と行バッファリング) を模した書き込み。
///
/// 書き込みの区切り (どの時点で `write` が呼ばれるか) を GNU に合わせることで、
/// `--verbose` の表示とフィルタの出力の順序や、フィルタが終了したことに気付く時点を揃える。
pub struct Stream {
    pub target: Target,
    buf: Vec<u8>,
    cap: usize,
    line_buffered: bool,
}

impl Stream {
    pub fn new(target: Target, cap: usize, line_buffered: bool) -> Stream {
        Stream {
            target,
            buf: Vec::new(),
            cap: cap.max(1),
            line_buffered,
        }
    }

    /// `fclose` 相当 (書き出しに失敗しても閉じ、最初のエラーを返す)。
    pub fn close(mut self) -> io::Result<()> {
        let flushed = self.flush();
        flushed.and(self.target.close())
    }

    /// `fwrite` 相当 (glibc の `_IO_new_file_xsputn` と同じ区切りで書く)。
    pub fn write(&mut self, data: &[u8]) -> io::Result<()> {
        if self.line_buffered {
            self.buf.extend_from_slice(data);
            if data.contains(&b'\n') || self.buf.len() >= self.cap {
                return self.flush();
            }
            return Ok(());
        }
        let space = self.cap - self.buf.len().min(self.cap);
        if data.len() <= space {
            if self.buf.capacity() == 0 {
                self.buf.reserve_exact(self.cap);
            }
            self.buf.extend_from_slice(data);
            return Ok(());
        }
        let (head, rest) = data.split_at(space);
        self.buf.extend_from_slice(head);
        self.flush()?;
        let direct = if self.cap >= 128 {
            rest.len() - rest.len() % self.cap
        } else {
            rest.len()
        };
        self.target.write_all(&rest[..direct])?;
        if self.buf.capacity() == 0 {
            self.buf.reserve_exact(self.cap);
        }
        self.buf.extend_from_slice(&rest[direct..]);
        Ok(())
    }

    /// バッファを書き出す。失敗した場合もバッファは捨てる。
    pub fn flush(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let r = self.target.write_all(&self.buf);
        self.buf.clear();
        r
    }

    /// まだ書き出していない内容。
    pub fn pending(&self) -> &[u8] {
        &self.buf
    }
}

/// フィルタの子プロセスの状態。
pub enum ChildState {
    None,
    Running(Child),
    /// 起動に失敗した (GNU では子プロセスが終了コード 1 で終わる)。
    SpawnFailed,
}
