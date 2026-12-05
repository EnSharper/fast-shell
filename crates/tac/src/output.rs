//! 標準出力への書き込み。
//!
//! GNU tac は 8192 バイトの独自のバッファに溜め、満杯になるたびに `fwrite` で stdio に渡す。
//! 本実装はより大きなバッファで書き出すが、次の点は GNU と同じ結果になるようにしている。
//!
//! - エラーメッセージを表示する前には、GNU が書き出し済みの量 (8192 バイトの倍数) まで書き出す
//!   (標準出力と標準エラーを同じ先に向けたときの順序が同じになる)。
//! - 書き込みエラーは処理を止めずに覚えておき、終了時に GNU の `close_stdout` と同じ文面で
//!   報告する。errno を付けるかどうかは、GNU の `fwrite` の呼び出しの並びを glibc の stdio が
//!   どう処理するかを (すべての書き込みが失敗するものとして) たどって決める。

use std::fs::File;
use std::io::{self, Write};

use fsh_common::is_broken_pipe;

/// GNU tac の出力バッファの大きさ (`WRITESIZE`)。
const GNU_WRITESIZE: u64 = 8192;

/// 本実装の出力バッファの大きさ (`GNU_WRITESIZE` の倍数)。
const BUF_SIZE: usize = 256 * 1024;

/// 処理を打ち切るエラー。
#[derive(Debug)]
pub enum Fatal {
    /// 読み手が終了した (静かに終了する)。
    BrokenPipe,
    /// その他のエラー (メッセージを表示して終了コード 1 で終了する)。
    Exit(String),
}

/// 標準出力。
pub struct Output {
    file: File,
    buf: Vec<u8>,
    /// これまでに受け取ったバイト数。
    total: u64,
    /// 書き込みで起きたエラー。設定後の出力は数えるだけにする。
    failed: Option<io::Error>,
}

impl Output {
    pub fn new(file: File) -> Self {
        Output {
            file,
            buf: Vec::with_capacity(BUF_SIZE),
            total: 0,
            failed: None,
        }
    }

    /// `data` を出力する。
    #[inline]
    pub fn write(&mut self, data: &[u8]) -> Result<(), Fatal> {
        self.total += data.len() as u64;
        if self.failed.is_some() {
            return Ok(());
        }
        if self.buf.len() + data.len() > BUF_SIZE {
            self.flush_buf(self.buf.len())?;
            if data.len() >= BUF_SIZE {
                let result = self.file.write_all(data);
                return self.handle(result);
            }
        }
        self.buf.extend_from_slice(data);
        Ok(())
    }

    /// エラーメッセージを `tac: MSG` の形で表示する。
    ///
    /// 先に GNU が書き出し済みの量まで出力を書き出す。
    pub fn report_error(&mut self, msg: impl std::fmt::Display) -> Result<(), Fatal> {
        self.flush_gnu_written()?;
        fsh_common::report_error(crate::PROG, msg);
        Ok(())
    }

    /// GNU が書き出し済みの量 (8192 バイトの倍数) まで書き出す
    /// (致命的なエラーで終了するときも GNU のバッファの残りは書き出されない)。
    pub fn flush_gnu_written(&mut self) -> Result<(), Fatal> {
        if self.failed.is_some() {
            return Ok(());
        }
        let pending = self.buf.len() as u64;
        let written_by_gnu = self.total - self.total % GNU_WRITESIZE;
        let done = self.total - pending;
        if written_by_gnu > done {
            // `written_by_gnu - done <= pending` なので usize に収まる
            self.flush_buf((written_by_gnu - done) as usize)?;
        }
        Ok(())
    }

    /// 終了時の処理 (GNU の `close_stdout`)。書き込みエラーがあれば返す
    /// (`Some(エラー)`、errno を表示しない場合は `None`)。
    pub fn finish(mut self) -> Result<(), Option<io::Error>> {
        if self.failed.is_none() {
            if let Err(Fatal::BrokenPipe) = self.flush_buf(self.buf.len()) {
                return Ok(());
            }
        }
        match self.failed.take() {
            None => Ok(()),
            Some(e) if gnu_reports_errno(self.total, stdio_block_size(&self.file)) => Err(Some(e)),
            Some(_) => Err(None),
        }
    }

    /// バッファの先頭 `n` バイトを書き出す。
    fn flush_buf(&mut self, n: usize) -> Result<(), Fatal> {
        if n == 0 {
            return Ok(());
        }
        let result = self.file.write_all(&self.buf[..n]);
        self.buf.drain(..n);
        self.handle(result)
    }

    fn handle(&mut self, result: io::Result<()>) -> Result<(), Fatal> {
        match result {
            Ok(()) => Ok(()),
            Err(e) if is_broken_pipe(&e) => Err(Fatal::BrokenPipe),
            Err(e) => {
                self.failed = Some(e);
                self.buf = Vec::new();
                Ok(())
            }
        }
    }
}

/// GNU tac が合計 `total` バイトを出力して書き込みに失敗したとき、`close_stdout` が
/// errno 付きで報告するか (`write error: ...`) どうか (`write error`)。
///
/// GNU は 8192 バイトごとに `fwrite` し、最後に残りを `fwrite` する。glibc の stdio
/// (バッファの大きさ `block`) は、空きに収まる分をバッファに写し、あふれるとバッファを
/// 書き出してから残りのブロック単位を直接書き、端数をバッファに溜める。書き出しに失敗すると
/// エラーの状態を立て、バッファを空にしてその呼び出しを終える。終了時にバッファに
/// 残りがあれば `fclose` が失敗して errno 付きになり、無ければ errno の無いメッセージになる。
fn gnu_reports_errno(total: u64, block: u64) -> bool {
    let full = total / GNU_WRITESIZE;
    let rest = total % GNU_WRITESIZE;
    let mut allocated = false;
    let mut fill = 0u64;
    let calls = (0..full)
        .map(|_| GNU_WRITESIZE)
        .chain((rest > 0).then_some(rest));
    for n in calls {
        let avail = if allocated { block - fill } else { 0 };
        let copied = avail.min(n);
        fill += copied;
        let remaining = n - copied;
        if remaining == 0 {
            continue;
        }
        if !allocated {
            allocated = true;
        } else if fill > 0 {
            // バッファの書き出しに失敗した (バッファは空になり、残りは捨てられる)
            fill = 0;
            continue;
        }
        if remaining >= block {
            // 直接の書き込みに失敗した
            continue;
        }
        fill = remaining;
    }
    fill > 0
}

/// GNU (glibc) の stdout のバッファの大きさ (`st_blksize`)。
fn stdio_block_size(file: &File) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match file.metadata() {
            Ok(m) if m.blksize() > 0 && m.blksize() <= (usize::MAX / 8 + 1) as u64 => m.blksize(),
            _ => 512,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        4096
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gnu_write_error_message() {
        // GNU tac 9.4 で `> /dev/full` (st_blksize 4096) に出力したときの結果
        assert!(gnu_reports_errno(17, 4096));
        assert!(!gnu_reports_errno(6756, 4096));
        assert!(gnu_reports_errno(12164, 4096));
        assert!(!gnu_reports_errno(135_172, 4096));
        assert!(gnu_reports_errno(135_091, 4096));
        assert!(!gnu_reports_errno(8192, 4096));
        assert!(gnu_reports_errno(8193, 4096));
        assert!(!gnu_reports_errno(16384, 4096));
        assert!(gnu_reports_errno(20000, 4096));
    }
}
