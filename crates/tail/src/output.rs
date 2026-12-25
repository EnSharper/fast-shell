//! 標準出力への書き込み・ヘッダ・エラー表示・入力の残りのコピー (GNU の `dump_remainder`)。
//!
//! # 出力のバッファ
//!
//! GNU の stdio と同じ量 (`st_blksize`)・同じ区切りで溜める ([`Out::write`])。書き込みの失敗に気付く時点と
//! 文面、書き込み先が入力と同じファイルのときに読めるデータ、途中でシグナルを受けて失われる量が
//! GNU と同じになる。GNU と違うのは次の 3 つだけで、どれも GNU と同じかそれより先に書き出す。
//!
//! - 端末への出力。GNU は行ごとに書き出すが、本実装は出力するたびにすべて書き出す。
//! - 長いデータのカーネル内コピーの前 ([`Out::dump`])。
//! - 通常ファイル以外 (パイプ・端末など) を読む前 ([`Out::flush_before_wait`])。溜めたまま待たない。

use std::ffi::OsStr;
use std::fmt::Display;
use std::fs::File;
use std::io::{self, IsTerminal, Write};

use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::OutFile;
use fsh_common::{io_error_message, is_broken_pipe, IN_BUF_SIZE};

use crate::sys::{self, Kind};
use crate::PROG;
use fsh_common::fastcopy;
use fsh_common::out::stdio_block_size;
use fsh_common::safeio::safe_read;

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

/// コピーする量がこれ以下なら、カーネル内コピーを使わず read/write でコピーする。
///
/// 短いコピーでは、カーネル内コピーの準備 (溜めた出力の書き出しと、入出力の `statx` など) の方が、
/// データがユーザー空間を通る分より重い。
const SMALL_COPY: u64 = 16 * 1024;

/// [`Out::dump`] で読む量 (GNU の `dump_remainder` の `n_bytes`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    /// 入力の終わりまで (`COPY_TO_EOF`)。
    ToEof,
    /// 入力の終わりまで。短い ([`SMALL_COPY`] 以下) と分かっているので read/write でコピーする。
    ToEofShort,
    /// 最大このバイト数まで。
    Bytes(u64),
    /// 1 回の読み込みで得られた分だけ (`COPY_A_BUFFER`)。
    OneBuffer,
}

impl Limit {
    /// 残りが多くても `max` バイト (通常ファイルでなければ不明で `None`) の入力の、終わりまで。
    pub fn to_eof(max: Option<u64>) -> Self {
        match max {
            Some(n) if n <= SMALL_COPY => Limit::ToEofShort,
            _ => Limit::ToEof,
        }
    }
}

/// 標準出力。
pub struct Out {
    file: OutFile,
    /// まだ書き出していないデータ (`block` バイト以下)。
    pending: Vec<u8>,
    /// 出力したことがあるか (GNU の stdio のバッファが確保されているか)。
    started: bool,
    /// GNU の stdio のバッファの大きさ (`st_blksize`)。
    block: usize,
    /// 出力先が端末か (溜めない)。
    tty: bool,
    /// 書き出しに失敗したまま続けているか (GNU の `ferror (stdout)`)。
    write_failed: bool,
    /// 次のヘッダが最初のものか (2 つ目以降は前に空行を入れる)。
    first_header: bool,
    /// 入力の読み込みに使い回すバッファ ([`Out::take_buf`]。必要になるまで確保しない)。
    buf: Vec<u8>,
    /// ロケールが UTF-8 か (ファイル名のクォートに影響する)。
    pub utf8: bool,
}

impl Out {
    pub fn new(file: OutFile, utf8: bool) -> Self {
        Out {
            block: usize::try_from(stdio_block_size(&file)).unwrap_or(usize::MAX),
            tty: file.is_terminal(),
            file,
            pending: Vec::new(),
            started: false,
            write_failed: false,
            first_header: true,
            buf: Vec::new(),
            utf8,
        }
    }

    /// 出力先のファイル (バッファを経由しない)。
    pub fn file(&self) -> &File {
        &self.file
    }

    /// `data` を出力する (GNU の `fwrite`)。
    ///
    /// 溜めている分と合わせてバッファに収まれば溜める。収まらなければ、バッファの大きさの倍数だけ
    /// 書き出して、残りを溜める。出力先が端末なら溜めない。
    pub fn write(&mut self, data: &[u8]) -> Result<(), Fatal> {
        let total = self.pending.len() + data.len();
        // バッファをちょうど埋める量は、次の出力か終了まで書き出さない。ただし最初の出力では、
        // バッファがまだ無いのですぐに書き出す (glibc の `_IO_new_file_xsputn`)
        let fits = total < self.block || (total == self.block && self.started);
        self.started |= !data.is_empty();
        let later = if fits {
            data
        } else {
            // 残る量は `block` 未満で、溜めている分は `block` 以下なので、`data` の長さを超えない
            let (now, later) = data.split_at(data.len() - total % self.block);
            if now.len() <= self.block {
                self.pending.extend_from_slice(now);
                self.write_pending()?;
            } else {
                self.write_pending()?;
                self.file.write_all(now)?;
            }
            later
        };
        self.pending.extend_from_slice(later);
        if self.tty {
            self.write_pending()?;
        }
        Ok(())
    }

    /// 溜めている出力を書き出す。失敗したら、書けなかった分は溜めたままにする。
    fn write_pending(&mut self) -> io::Result<()> {
        let mut done = 0;
        let mut result = Ok(());
        while done < self.pending.len() {
            match self.file.write(&self.pending[done..]) {
                Ok(0) => {
                    result = Err(io::ErrorKind::WriteZero.into());
                    break;
                }
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        self.pending.drain(..done);
        result
    }

    /// 溜めている出力を書き出す (GNU の `fflush`)。失敗したら、溜めていた分は捨てる。
    pub fn flush(&mut self) -> Result<(), Fatal> {
        self.write_pending().map_err(|e| {
            self.pending.clear();
            match Fatal::from(e) {
                Fatal::Write(e) => Fatal::Flush(e),
                other => other,
            }
        })
    }

    /// 終了時の処理 (GNU の `close_stdout`)。溜めている出力を書き出し、それまでの分も含めて
    /// 書き込みの失敗があれば表示する。
    pub fn finish(&mut self) -> Result<(), Fatal> {
        match self.flush() {
            Err(Fatal::Flush(e)) => fsh_common::report_write_error(PROG, &e),
            Err(e) => return Err(e),
            Ok(()) if self.write_failed => fsh_common::report_close_stdout_write_error(PROG),
            Ok(()) => return Ok(()),
        }
        Err(Fatal::Exit(1))
    }

    /// 読み込みで待つ前とカーネル内コピーの前に、溜めている出力を書き出す。
    ///
    /// 書き込みエラー (読み手の終了以外) では何もしない。書けなかった分は溜めたままなので、
    /// 次に書き出すときに改めてエラーになる (GNU はここでは書き出さないので、入力を読まずに
    /// 終了しないようにする)。
    pub fn flush_before_wait(&mut self) -> Result<(), Fatal> {
        match self.write_pending() {
            Err(e) if is_broken_pipe(&e) => Err(Fatal::BrokenPipe),
            _ => Ok(()),
        }
    }

    /// 入力の読み込みに使う `len` バイト以上のバッファを取り出す。前の入力の中身が残っている
    /// 場合がある。使い終わったら [`Out::return_buf`] で戻すと、次の入力で使い回す
    /// (多数の短い入力で、確保してゼロで埋める手間を省く)。
    pub fn take_buf(&mut self, len: usize) -> Vec<u8> {
        let mut buf = std::mem::take(&mut self.buf);
        if buf.is_empty() {
            // ゼロで埋めた領域を直接確保する (大きいときに、使わない部分に触れない)
            buf = vec![0; len];
        } else if buf.len() < len {
            buf.resize(len, 0);
        }
        buf
    }

    /// [`Out::take_buf`] で取り出したバッファを戻す。
    pub fn return_buf(&mut self, buf: Vec<u8>) {
        self.buf = buf;
    }

    /// `==> NAME <==` を出力する (2 つ目以降は前に空行を入れる)。
    pub fn header(&mut self, pretty: &OsStr) -> Result<(), Fatal> {
        let start: &[u8] = if self.first_header {
            b"==> "
        } else {
            b"\n==> "
        };
        self.first_header = false;
        for part in [start, &fsh_common::osstr::to_bytes(pretty), b" <==\n"] {
            match self.write(part) {
                // GNU の printf は、書き出しに失敗しても終了しない
                Err(Fatal::Write(_)) => {
                    self.pending.clear();
                    self.write_failed = true;
                }
                r => r?,
            }
        }
        Ok(())
    }

    /// `tail: MSG` を標準エラーに出力する。glibc の `error` と同じく、
    /// 先に標準出力を書き出して出力の順序を保つ。書き出しに失敗しても表示して続け、終了時に報告する。
    pub fn error(&mut self, msg: impl Display) -> Result<(), Fatal> {
        match self.flush() {
            Err(Fatal::Flush(_)) => self.write_failed = true,
            r => r?,
        }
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
            Limit::ToEof | Limit::ToEofShort => u64::MAX,
            Limit::Bytes(0) => return Ok(0),
            Limit::Bytes(n) => n,
            Limit::OneBuffer => IN_BUF_SIZE as u64,
        };
        let short = limit == Limit::ToEofShort || remaining <= SMALL_COPY;
        // ヘッダが要る場合と 1 回だけ読む場合 (ブロッキングの追従)、短い場合はカーネル内コピーを使わない
        let mut in_kernel = header.is_none() && limit != Limit::OneBuffer && !short;
        // 短くない場合だけ調べる
        let kind = if short || limit == Limit::OneBuffer {
            Kind::Regular
        } else {
            sys::fstat(input).map_or(Kind::Other, |st| st.kind)
        };
        if in_kernel {
            self.flush_before_wait()?;
            // 溜めた分を書けなければ、GNU と同じ時点でエラーになるよう read/write でコピーする
            in_kernel = self.pending.is_empty();
        }
        if in_kernel {
            let (outcome, copied) = fastcopy::copy_limited(input, &self.file, remaining);
            total += copied;
            if remaining != u64::MAX {
                remaining -= copied;
            }
            match outcome {
                fastcopy::Outcome::Done => return Ok(total),
                fastcopy::Outcome::BrokenPipe => return Err(Fatal::BrokenPipe),
                fastcopy::Outcome::Fallback => {}
                fastcopy::Outcome::ReadFailed(e) => {
                    self.read_error(pretty, &io::Error::from_raw_os_error(e))?;
                    return Err(Fatal::Exit(1));
                }
                fastcopy::Outcome::WriteFailed(e) => {
                    return Err(Fatal::Write(io::Error::from_raw_os_error(e)));
                }
            }
        }
        let cap = if short {
            SMALL_COPY as usize
        } else {
            IN_BUF_SIZE
        };
        let mut buf = self.take_buf(cap);
        let mut header = header;
        while remaining > 0 {
            if kind != Kind::Regular {
                // データの到着を待つ可能性がある
                self.flush_before_wait()?;
            }
            let want = remaining.min(cap as u64) as usize;
            let n = match safe_read(input, &mut buf[..want]) {
                Ok(n) => n,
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
            self.write(&buf[..n])?;
            total += n as u64;
            if limit == Limit::OneBuffer {
                break;
            }
            if remaining != u64::MAX {
                remaining -= n as u64;
            }
        }
        self.return_buf(buf);
        Ok(total)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// 書き出しの区切りが、GNU の stdio (glibc) と同じになる。
    #[test]
    fn writes_at_the_same_points_as_stdio() {
        let path = std::env::temp_dir().join(format!("fsh-tail-output-{}", std::process::id()));
        let file = File::create(&path).unwrap();
        let written = || std::fs::metadata(&path).unwrap().len() as usize;
        let mut out = Out::new(file.into(), true);
        let block = out.block;
        let mut write = |n: usize| {
            out.write(&vec![b'x'; n]).unwrap();
            written()
        };
        // 最初の出力がちょうどバッファの大きさなら、すぐに書き出す
        assert_eq!(write(block), block);
        // 2 回目からは、ちょうど埋まっても次の出力まで書き出さない
        assert_eq!(write(block), block);
        assert_eq!(write(1), 2 * block);
        assert_eq!(write(block - 1), 2 * block);
        // あふれたら、バッファの大きさの倍数だけを書き出す
        assert_eq!(write(3 * block + 7), 6 * block);
        assert_eq!(write(block - 7), 6 * block);
        out.flush().unwrap();
        assert_eq!(written(), 7 * block);
        let _ = std::fs::remove_file(&path);
    }
}
