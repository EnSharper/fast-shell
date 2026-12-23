//! 標準出力へのバッファ付きの書き込み。
//!
//! GNU printf は stdio に書き、書き込みの失敗は終了時の `close_stdout` でまとめて報告する
//! (途中で失敗しても処理を続ける)。同じく、失敗を記録して以降の出力を捨て、最後に報告する。

use fsh_common::OutFile;
use std::io::{self, Write};

/// `fsh_common::OUT_BUF_SIZE` ごとに書き出すバッファ。
pub struct Output {
    file: Option<OutFile>,
    pub buf: Vec<u8>,
    /// 最初の書き込みエラー。
    error: Option<io::Error>,
    /// 標準出力を取得できなかったときのエラー (書き込むときに `error` にする)。
    open_error: Option<io::Error>,
    /// glibc の `printf` が `EOVERFLOW` で失敗した (幅・精度が `INT_MAX` を超えた)。
    /// GNU では stdout のエラー表示が立ち、終了時に `write error` になる。
    pub overflow: bool,
}

/// 書き込みの結果の報告。
pub enum Finish {
    Ok,
    /// 読み手が先に終了した (静かに終了する)。
    BrokenPipe,
    /// `write error` (エラーの説明があれば付ける)。
    Error(Option<String>),
}

impl Output {
    /// 書き出す量の目安。
    pub const FLUSH_AT: usize = fsh_common::OUT_BUF_SIZE;

    pub fn new() -> Self {
        let (file, open_error) = match fsh_common::stdout_file() {
            Ok(f) => (Some(f), None),
            Err(e) => (None, Some(e)),
        };
        Output {
            file,
            buf: Vec::with_capacity(Self::FLUSH_AT + 4096),
            error: None,
            open_error,
            overflow: false,
        }
    }

    /// バッファが目安の量を超えていれば書き出す。
    #[inline]
    pub fn maybe_flush(&mut self) {
        if self.buf.len() >= Self::FLUSH_AT {
            self.flush();
        }
    }

    /// `b` を `n` 個追加する (少しずつ書き出す)。
    pub fn repeat(&mut self, b: u8, mut n: usize) {
        while n > 0 {
            let c = n.min(Self::FLUSH_AT);
            self.buf.resize(self.buf.len() + c, b);
            self.maybe_flush();
            n -= c;
        }
    }

    /// バッファの内容をすべて書き出す。失敗したら記録し、以降の出力は捨てる。
    /// 読み手が先に終了した場合は、その場で静かに終了する。
    pub fn flush(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        if self.error.is_none() {
            if let Some(e) = self.open_error.take() {
                self.error = Some(e);
            } else if let Some(f) = self.file.as_mut() {
                if let Err(e) = f.write_all(&self.buf) {
                    if fsh_common::is_broken_pipe(&e) {
                        fsh_common::closeout::exit(0);
                    }
                    self.error = Some(e);
                }
            }
        }
        self.buf.clear();
    }

    /// すべて書き出して結果を返す (GNU の `close_stdout`)。
    pub fn finish(&mut self) -> Finish {
        self.flush();
        match &self.error {
            Some(e) if fsh_common::is_broken_pipe(e) => Finish::BrokenPipe,
            Some(e) => Finish::Error(Some(fsh_common::io_error_message(e))),
            None if self.overflow => Finish::Error(None),
            None => Finish::Ok,
        }
    }
}
