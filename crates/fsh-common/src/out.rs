//! 標準出力のバッファ ([`Out`])。
//!
//! [`OUT_BUF_SIZE`] のバッファに溜めて書き出す。`BufWriter` と同じ役割だが、
//! 1 バイトの追加 ([`Out::push`]) やバッファより大きいデータの直接の書き込みを分岐の少ない
//! 形で行う。短いデータ ([`Out::write_range`]・[`Out::spaces`]) は長さによらず 32 バイト単位で
//! コピーし (余分にコピーした部分は次の書き込みで上書きする)、`memcpy` の呼び出しを避ける。
//! エラーメッセージを表示する前には溜めた出力を書き出す ([`Out::report_error`]。GNU の
//! `error()` が `stdout` を `fflush` するのと同じ順序にする)。

use std::fs::File;
use std::io::{self, Write};

use crate::OUT_BUF_SIZE;

/// 短いデータとみなす長さ (この単位でコピーする)。
const SMALL: usize = 32;

/// 標準出力。
pub struct Out {
    /// エラーメッセージに付けるプログラム名。
    prog: &'static str,
    file: File,
    /// 出力のバッファ。`OUT_BUF_SIZE` の後ろに、余分にコピーする分の余白を持つ。
    buf: Box<[u8]>,
    /// `buf` に溜めているバイト数 (`OUT_BUF_SIZE` 以下)。
    len: usize,
    /// エラーメッセージの表示前の書き出しで起きたエラー (次の書き込みで返す)。
    deferred: Option<io::Error>,
}

impl Out {
    /// `file` (通常は [`crate::stdout_file`]) に書き出す `Out` を作る。`prog` は
    /// [`Out::report_error`] でエラーメッセージに付けるプログラム名。
    pub fn new(prog: &'static str, file: File) -> Self {
        Out {
            prog,
            file,
            buf: vec![0; OUT_BUF_SIZE + SMALL].into_boxed_slice(),
            len: 0,
            deferred: None,
        }
    }

    /// `data` を書く。
    #[inline]
    pub fn write(&mut self, data: &[u8]) -> io::Result<()> {
        if data.len() <= OUT_BUF_SIZE - self.len {
            self.buf[self.len..self.len + data.len()].copy_from_slice(data);
            self.len += data.len();
            Ok(())
        } else {
            self.write_slow(data)
        }
    }

    /// `src[start..end]` を書く。短ければ `src` の `end` より後ろも 32 バイト単位で
    /// コピーする (書いたことにはならない)。
    ///
    /// # Panics
    ///
    /// `start > end` か `end > src.len()` の場合。
    #[inline(always)]
    pub fn write_range(&mut self, src: &[u8], start: usize, end: usize) -> io::Result<()> {
        let n = end - start;
        if n <= SMALL && src.len() - start >= SMALL && n <= OUT_BUF_SIZE - self.len {
            self.buf[self.len..self.len + SMALL].copy_from_slice(&src[start..start + SMALL]);
            self.len += n;
            return Ok(());
        }
        self.write(&src[start..end])
    }

    #[cold]
    fn write_slow(&mut self, data: &[u8]) -> io::Result<()> {
        self.flush()?;
        if data.len() >= OUT_BUF_SIZE {
            self.file.write_all(data)
        } else {
            self.buf[..data.len()].copy_from_slice(data);
            self.len = data.len();
            Ok(())
        }
    }

    /// 1 バイトを書く。
    #[inline(always)]
    pub fn push(&mut self, b: u8) -> io::Result<()> {
        if self.len >= OUT_BUF_SIZE {
            self.flush()?;
        }
        self.buf[self.len] = b;
        self.len += 1;
        Ok(())
    }

    /// `data` の先頭の `n` (2 以下) バイトを書く。
    #[inline(always)]
    pub fn push2(&mut self, data: [u8; 2], n: usize) -> io::Result<()> {
        debug_assert!(n <= 2);
        if self.len + 2 > OUT_BUF_SIZE {
            self.flush()?;
        }
        self.buf[self.len..self.len + 2].copy_from_slice(&data);
        self.len += n;
        Ok(())
    }

    /// 空白を `n` 個書く。
    #[inline(always)]
    pub fn spaces(&mut self, n: u64) -> io::Result<()> {
        const SPACES: [u8; SMALL] = [b' '; SMALL];
        if n <= SMALL as u64 && n as usize <= OUT_BUF_SIZE - self.len {
            self.buf[self.len..self.len + SMALL].copy_from_slice(&SPACES);
            self.len += n as usize;
            return Ok(());
        }
        self.spaces_slow(n)
    }

    #[cold]
    fn spaces_slow(&mut self, mut n: u64) -> io::Result<()> {
        static SPACES: [u8; OUT_BUF_SIZE] = [b' '; OUT_BUF_SIZE];
        while n > 0 {
            let k = n.min(OUT_BUF_SIZE as u64) as usize;
            self.write(&SPACES[..k])?;
            n -= k as u64;
        }
        Ok(())
    }

    /// 溜めている出力を書き出す。
    pub fn flush(&mut self) -> io::Result<()> {
        if let Some(e) = self.deferred.take() {
            return Err(e);
        }
        if self.len == 0 {
            return Ok(());
        }
        let r = self.file.write_all(&self.buf[..self.len]);
        self.len = 0;
        r
    }

    /// 溜めている出力を書き出してから、エラーメッセージを `prog: msg` の形で表示する
    /// ([`crate::report_error`])。書き出しのエラーは次の書き込み (か終了時の [`Out::flush`])
    /// で返す。
    pub fn report_error(&mut self, msg: impl std::fmt::Display) {
        if let Err(e) = self.flush() {
            self.deferred = Some(e);
        }
        crate::report_error(self.prog, msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `f` で書いた出力をファイルから読み戻す。
    fn written(name: &str, f: impl FnOnce(&mut Out)) -> Vec<u8> {
        let path = std::env::temp_dir().join(format!("{name}-out-{}", std::process::id()));
        let mut out = Out::new("fsh-common", File::create(&path).unwrap());
        f(&mut out);
        out.flush().unwrap();
        drop(out);
        let data = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        data
    }

    #[test]
    fn small_and_large_writes() {
        let src: Vec<u8> = (0..100u8).collect();
        let mut expected = Vec::new();
        let data = written("fsh-common", |out| {
            for i in 0..5000usize {
                let (s, e) = (i % 70, i % 70 + i % 31);
                out.write_range(&src, s, e).unwrap();
                expected.extend_from_slice(&src[s..e]);
                out.spaces((i % 40) as u64).unwrap();
                expected.resize(expected.len() + i % 40, b' ');
                out.push2(*b"\t\t", i % 3).unwrap();
                expected.extend_from_slice(&b"\t\t"[..i % 3]);
                out.push(b'x').unwrap();
                expected.push(b'x');
            }
            out.spaces(200_000).unwrap();
            expected.resize(expected.len() + 200_000, b' ');
            out.write(&src).unwrap();
            expected.extend_from_slice(&src);
        });
        assert!(data == expected);
    }
}
