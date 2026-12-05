//! 標準出力。
//!
//! `fsh_common::OUT_BUF_SIZE` のバッファに溜めて書き出す。整形の処理は GNU の `putchar` と
//! 同じく書き込みの結果を確かめずに書けるよう、書き込みエラーは最初のものを記録しておき、
//! [`Out::failed`] と [`Out::finish`] で返す。エラーメッセージを表示する前には溜めた出力を
//! 書き出す (GNU の `error()` が `stdout` を `fflush` するのと同じ順序にする)。
//!
//! 短い語や空白は固定長 (16 バイト) のコピーで書く ([`Out::write_padded`]・[`Out::spaces`])。
//! 書く前に 16 バイトの空きを確保するため、コピーはバッファの `OUT_BUF_SIZE` の内側に収まる
//! (後ろの [`SLACK`] バイトの余白は安全のための余裕)。固定長のコピーに必要なのは入力側で、
//! `write_padded` には書く長さより後ろに 16 バイト以上読める領域 (段落のバッファの余白) を渡す。

use std::fs::File;
use std::io::{self, Write};

use fsh_common::OUT_BUF_SIZE;

/// 固定長のコピーの大きさ (バッファの後ろの余白)。
pub const SLACK: usize = 16;

/// 標準出力。
pub struct Out {
    file: File,
    /// `OUT_BUF_SIZE + SLACK` バイト。`len` より後ろは意味を持たない。
    buf: Box<[u8]>,
    len: usize,
    /// 最初の書き込みエラー。以降は書き込まない。
    error: Option<io::Error>,
}

impl Out {
    pub fn new(file: File) -> Self {
        Out {
            file,
            buf: vec![0; OUT_BUF_SIZE + SLACK].into_boxed_slice(),
            len: 0,
            error: None,
        }
    }

    /// 少なくとも `n` バイト (`n <= OUT_BUF_SIZE`) を書ける空きを作る。
    #[inline(always)]
    fn reserve(&mut self, n: usize) {
        if OUT_BUF_SIZE - self.len < n {
            self.flush();
        }
    }

    /// `data` を書く。
    #[inline]
    pub fn write(&mut self, data: &[u8]) {
        if data.len() <= OUT_BUF_SIZE - self.len {
            self.buf[self.len..self.len + data.len()].copy_from_slice(data);
            self.len += data.len();
        } else {
            self.write_slow(data);
        }
    }

    #[cold]
    fn write_slow(&mut self, data: &[u8]) {
        self.flush();
        if data.len() >= OUT_BUF_SIZE {
            self.write_file(data);
        } else {
            self.buf[..data.len()].copy_from_slice(data);
            self.len = data.len();
        }
    }

    /// `padded` の先頭 `len` バイトを書く。`padded` は `len` より長くてよく、
    /// [`SLACK`] バイト以上あれば短いデータを固定長のコピーで書く。
    #[inline(always)]
    pub fn write_padded(&mut self, padded: &[u8], len: usize) {
        if len <= SLACK && padded.len() >= SLACK {
            self.reserve(SLACK);
            let l = self.len;
            self.buf[l..l + SLACK].copy_from_slice(&padded[..SLACK]);
            self.len = l + len;
        } else {
            self.write(&padded[..len]);
        }
    }

    /// 1 バイトを書く。
    #[inline(always)]
    pub fn push(&mut self, b: u8) {
        self.reserve(1);
        self.buf[self.len] = b;
        self.len += 1;
    }

    /// `n` 個の空白を書く。
    #[inline(always)]
    pub fn spaces(&mut self, n: usize) {
        if n <= SLACK {
            self.reserve(SLACK);
            let l = self.len;
            self.buf[l..l + SLACK].copy_from_slice(&[b' '; SLACK]);
            self.len = l + n;
        } else {
            self.spaces_slow(n);
        }
    }

    #[cold]
    fn spaces_slow(&mut self, mut n: usize) {
        while n > 0 {
            self.reserve(1);
            let k = n.min(OUT_BUF_SIZE - self.len);
            self.buf[self.len..self.len + k].fill(b' ');
            self.len += k;
            n -= k;
        }
    }

    /// 溜めている出力を書き出す。
    #[cold]
    pub fn flush(&mut self) {
        if self.len > 0 {
            let len = std::mem::take(&mut self.len);
            if self.error.is_none() {
                if let Err(e) = self.file.write_all(&self.buf[..len]) {
                    self.error = Some(e);
                }
            }
        }
    }

    fn write_file(&mut self, data: &[u8]) {
        if self.error.is_none() {
            if let Err(e) = self.file.write_all(data) {
                self.error = Some(e);
            }
        }
    }

    /// 書き込みエラーが起きたか。
    pub fn failed(&self) -> bool {
        self.error.is_some()
    }

    /// 溜めている出力を書き出し、それまでの最初の書き込みエラーを返す。
    pub fn finish(&mut self) -> io::Result<()> {
        self.flush();
        match self.error.take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// 溜めている出力を書き出してから、エラーメッセージを `PROG: MSG` の形で表示する。
    pub fn report_error(&mut self, msg: &str) {
        self.flush();
        fsh_common::report_error(crate::PROG, msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(f: impl FnOnce(&mut Out)) -> Vec<u8> {
        let path = std::env::temp_dir().join(format!(
            "fmt-out-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let mut out = Out::new(File::create(&path).unwrap());
        f(&mut out);
        out.finish().unwrap();
        drop(out);
        let data = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        data
    }

    #[test]
    fn writes_across_buffer_boundary() {
        let mut expected = Vec::new();
        let data = collect(|out| {
            let padded = *b"abcdefghijklmnopqrstuvwxyz";
            for i in 0..50_000 {
                let n = i % 20;
                out.write_padded(&padded, n);
                expected.extend_from_slice(&padded[..n]);
                out.spaces(i % 19);
                expected.resize(expected.len() + i % 19, b' ');
                out.push(b'\n');
                expected.push(b'\n');
                if i % 1000 == 0 {
                    let big = vec![b'x'; OUT_BUF_SIZE + 3];
                    out.write(&big);
                    expected.extend_from_slice(&big);
                    out.spaces(OUT_BUF_SIZE * 2 + 1);
                    expected.resize(expected.len() + OUT_BUF_SIZE * 2 + 1, b' ');
                }
            }
        });
        assert!(data == expected);
    }
}
