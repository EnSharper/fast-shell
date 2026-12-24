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

use std::io::{self, Write};

use fsh_common::is_broken_pipe;
use fsh_common::out::stdio_block_size;
use fsh_common::OutFile;

/// GNU tac の出力バッファの大きさ (`WRITESIZE`)。
const GNU_WRITESIZE: u64 = 8192;

/// 本実装の出力バッファの大きさ (`GNU_WRITESIZE` の倍数)。
const BUF_SIZE: usize = 256 * 1024;

/// 短いレコードを写す単位 ([`Output::write_range`])。
const SMALL: usize = 32;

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
    file: OutFile,
    /// 出力バッファ (`BUF_SIZE` バイトと、余分に写す分の余白 `SMALL` バイト)。
    /// 先頭の `len` バイトが未出力のデータ。
    buf: Box<[u8]>,
    len: usize,
    /// 書き出した (か書き込みエラーの後に捨てた) バイト数。`len` は含めない。
    done: u64,
    /// 書き込みで起きたエラー。設定後の出力は数えるだけにする。
    failed: Option<io::Error>,
}

impl Output {
    pub fn new(file: OutFile) -> Self {
        Output {
            file,
            buf: vec![0; BUF_SIZE + SMALL].into_boxed_slice(),
            len: 0,
            done: 0,
            failed: None,
        }
    }

    /// これまでに受け取ったバイト数。
    fn total(&self) -> u64 {
        self.done + self.len as u64
    }

    /// `data` を出力する。
    #[inline]
    pub fn write(&mut self, data: &[u8]) -> Result<(), Fatal> {
        if self.failed.is_some() {
            self.done += data.len() as u64;
            return Ok(());
        }
        if data.len() > BUF_SIZE - self.len {
            self.flush_buf(self.len)?;
            if data.len() >= BUF_SIZE {
                self.done += data.len() as u64;
                let result = self.file.write_all(data);
                return self.handle(result);
            }
        }
        let end = self.len + data.len();
        copy_bytes(&mut self.buf[self.len..end], data);
        self.len = end;
        Ok(())
    }

    /// `src[start..end]` を出力する。短ければ `src` の `end` より後ろも含めて固定長で写し
    /// (出力したことにはならない)、可変長の `memcpy` の呼び出しを避ける。
    #[inline(always)]
    pub fn write_range(&mut self, src: &[u8], start: usize, end: usize) -> Result<(), Fatal> {
        let n = end - start;
        if n <= SMALL
            && src.len() - start >= SMALL
            && n <= BUF_SIZE - self.len
            && self.failed.is_none()
        {
            self.buf[self.len..self.len + SMALL].copy_from_slice(&src[start..start + SMALL]);
            self.len += n;
            return Ok(());
        }
        self.write(&src[start..end])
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
        let total = self.total();
        let written_by_gnu = total - total % GNU_WRITESIZE;
        if written_by_gnu > self.done {
            // `written_by_gnu - self.done <= self.len` なので usize に収まる
            self.flush_buf((written_by_gnu - self.done) as usize)?;
        }
        Ok(())
    }

    /// 終了時の処理 (GNU の `close_stdout`)。書き込みエラーがあれば返す
    /// (`Some(エラー)`、errno を表示しない場合は `None`)。
    pub fn finish(mut self) -> Result<(), Option<io::Error>> {
        if self.failed.is_none() {
            if let Err(Fatal::BrokenPipe) = self.flush_buf(self.len) {
                return Ok(());
            }
        }
        match self.failed.take() {
            None => Ok(()),
            Some(e) if gnu_reports_errno(self.total(), stdio_block_size(&self.file)) => {
                Err(Some(e))
            }
            Some(_) => Err(None),
        }
    }

    /// バッファの先頭 `n` バイトを書き出す。
    fn flush_buf(&mut self, n: usize) -> Result<(), Fatal> {
        if n == 0 {
            return Ok(());
        }
        let result = self.file.write_all(&self.buf[..n]);
        self.buf.copy_within(n..self.len, 0);
        self.len -= n;
        self.done += n as u64;
        self.handle(result)
    }

    fn handle(&mut self, result: io::Result<()>) -> Result<(), Fatal> {
        match result {
            Ok(()) => Ok(()),
            Err(e) if is_broken_pipe(&e) => Err(Fatal::BrokenPipe),
            Err(e) => {
                self.failed = Some(e);
                // バッファは確保したままにする (失敗した直後の `write` がこの後で写すため)
                self.done += self.len as u64;
                self.len = 0;
                Ok(())
            }
        }
    }
}

/// `src` を同じ長さの `dst` に写す。
///
/// レコードは短いことが多いので、64 バイト以下は前後から重ねて固定長で写す
/// (`copy_from_slice` の可変長の `memcpy` の呼び出しを避ける)。
#[inline(always)]
fn copy_bytes(dst: &mut [u8], src: &[u8]) {
    let n = src.len();
    if (8..=64).contains(&n) {
        if n >= 32 {
            dst[..32].copy_from_slice(&src[..32]);
            dst[n - 32..].copy_from_slice(&src[n - 32..]);
        } else if n >= 16 {
            dst[..16].copy_from_slice(&src[..16]);
            dst[n - 16..].copy_from_slice(&src[n - 16..]);
        } else {
            dst[..8].copy_from_slice(&src[..8]);
            dst[n - 8..].copy_from_slice(&src[n - 8..]);
        }
    } else {
        dst.copy_from_slice(src);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_bytes_all_lengths() {
        let src: Vec<u8> = (0..200u8).collect();
        for n in 0..=src.len() {
            let mut dst = vec![0xff; n];
            copy_bytes(&mut dst, &src[..n]);
            assert_eq!(dst, src[..n], "n = {n}");
        }
    }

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
