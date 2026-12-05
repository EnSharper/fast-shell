//! 標準出力への書き込み。
//!
//! データは読み込んだ単位ですぐに書き出す (対話的な入力でもすぐに表示される)。
//! ファイル名のヘッダだけは次のデータと一緒に書き出すために溜めておく。
//!
//! # 書き込みエラーのメッセージ
//!
//! GNU head は stdio で出力するため、書き込みエラー (`/dev/full` 等) の報告のされ方が
//! stdio のバッファ (大きさ `st_blksize`) の状態で変わる。
//!
//! - データの `fwrite` でバッファがあふれて書き出しに失敗すると、その場で
//!   `error writing 'standard output': ...` と表示して終了する。
//! - エラーメッセージの表示 (`error()`) は先に stdout を `fflush` する。ここで失敗すると
//!   エラーの状態だけが残り、バッファは空になる (処理は続ける)。
//! - 終了時の `close_stdout` は、バッファに残りがあって書き出しに失敗すれば
//!   `write error: ...`、残りが無く以前に失敗していれば errno の無い `write error` と表示する。
//!
//! 本実装は実際の書き込みをすぐに行う (失敗するかどうかは GNU より先にわかる) ので、
//! GNU のバッファの量だけを数えて同じ時点・同じ文面でエラーを報告する。

use std::fs::File;
use std::io::{self, Write};

use fsh_common::{is_broken_pipe, OUT_BUF_SIZE};

/// 処理を打ち切るエラー。
#[derive(Debug)]
pub enum Fatal {
    /// 読み手が終了した (静かに終了する)。
    BrokenPipe,
    /// 書き込みエラー (`error writing 'standard output': ...`)。
    Write(io::Error),
    /// その他のエラー (メッセージを表示して終了コード 1 で終了する)。
    Exit(String),
}

/// 標準出力。
pub struct Output {
    file: File,
    /// まだ書き出していないデータ (ヘッダ)。
    pending: Vec<u8>,
    /// 実際の書き込みで起きたエラー。設定後の出力は捨てる (GNU と同じ時点で報告する)。
    failed: Option<io::Error>,
    /// GNU の stdio のバッファに溜まっている量 (推定)。
    gnu_fill: u64,
    /// GNU の stdio のバッファの大きさ (`st_blksize`)。
    gnu_block: u64,
    /// GNU で stdout にエラーの状態が残っているか (`ferror`)。
    gnu_error: bool,
}

impl Output {
    pub fn new(file: File) -> Self {
        let gnu_block = stdio_block_size(&file);
        Output {
            file,
            pending: Vec::new(),
            failed: None,
            gnu_fill: 0,
            gnu_block,
            gnu_error: false,
        }
    }

    /// ファイル名のヘッダ等を溜める (次の [`Output::write`] か [`Output::flush`] で書き出す)。
    pub fn buffer(&mut self, data: &[u8]) {
        // GNU の printf は失敗しても終了しない
        let _ = self.account(data.len() as u64, false);
        if self.failed.is_none() {
            self.pending.extend_from_slice(data);
        }
    }

    /// `data` を書き出す。
    pub fn write(&mut self, data: &[u8]) -> Result<(), Fatal> {
        if data.is_empty() {
            return Ok(());
        }
        if self.failed.is_none() {
            let result = if self.pending.is_empty() {
                self.file.write_all(data)
            } else if self.pending.len() + data.len() <= OUT_BUF_SIZE {
                // ヘッダと短いデータは 1 回の書き込みにまとめる
                self.pending.extend_from_slice(data);
                let r = self.file.write_all(&self.pending);
                self.pending.clear();
                r
            } else {
                let r = self.file.write_all(&self.pending);
                self.pending.clear();
                r.and_then(|()| self.file.write_all(data))
            };
            self.handle(result)?;
        }
        self.account(data.len() as u64, true)
    }

    /// 溜めているデータを書き出す。
    pub fn flush(&mut self) -> Result<(), Fatal> {
        if self.pending.is_empty() || self.failed.is_some() {
            return Ok(());
        }
        let result = self.file.write_all(&self.pending);
        self.pending.clear();
        self.handle(result)
    }

    /// カーネル内コピーに使う出力先。溜めているデータは先に書き出す。
    /// 書き込みエラーの後は `None` (以降の出力は [`Output::write`] で数えるだけにする)。
    pub fn direct(&mut self) -> Result<Option<&File>, Fatal> {
        self.flush()?;
        Ok(if self.failed.is_none() {
            Some(&self.file)
        } else {
            None
        })
    }

    /// カーネル内コピーで `n` バイトを書き出したことを記録する。
    pub fn add_copied(&mut self, n: u64) {
        // 書き込みは成功しているので、バッファの量を進めるだけ
        self.gnu_fill = (self.gnu_fill + n % self.gnu_block) % self.gnu_block;
    }

    /// エラーメッセージを `head: MSG` の形で表示する。
    ///
    /// GNU の `error()` と同じく、先に溜めている出力を書き出す。
    pub fn report_error(&mut self, msg: impl std::fmt::Display) {
        if self.failed.is_none() && !self.pending.is_empty() {
            let result = self.file.write_all(&self.pending);
            self.pending.clear();
            if let Err(e) = result {
                self.failed = Some(e);
            }
        }
        if self.gnu_fill > 0 {
            if self.failed.is_some() {
                self.gnu_error = true;
            }
            self.gnu_fill = 0;
        }
        fsh_common::report_error(crate::PROG, msg);
    }

    /// 終了時の処理 (GNU の `close_stdout`)。書き込みエラーがあれば返す
    /// (`Some(エラー)`、errno を表示しない場合は `None`)。
    pub fn finish(mut self) -> Result<(), Option<io::Error>> {
        if let Err(Fatal::Write(e)) = self.flush() {
            return Err(Some(e));
        }
        match self.failed.take() {
            Some(e) if self.gnu_fill > 0 || !self.gnu_error => Err(Some(e)),
            Some(_) => Err(None),
            None => Ok(()),
        }
    }

    fn handle(&mut self, result: io::Result<()>) -> Result<(), Fatal> {
        match result {
            Ok(()) => Ok(()),
            Err(e) if is_broken_pipe(&e) => Err(Fatal::BrokenPipe),
            Err(e) => {
                self.failed = Some(e);
                Ok(())
            }
        }
    }

    /// GNU の stdio で `n` バイトを出力したときのバッファの動きをたどる。
    /// `fwrite` (データ) で書き出しが失敗する時点なら `Fatal::Write` を返す。
    fn account(&mut self, n: u64, fwrite: bool) -> Result<(), Fatal> {
        let block = self.gnu_block;
        let flushes = if self.gnu_fill == 0 {
            n >= block
        } else {
            self.gnu_fill + n > block
        };
        if !flushes {
            self.gnu_fill += n;
            return Ok(());
        }
        // バッファを埋めて書き出し、ブロック単位で直接書き、残りを溜める
        self.gnu_fill = (self.gnu_fill + n) % block;
        if self.failed.is_some() {
            if fwrite {
                return Err(Fatal::Write(self.failed.take().expect("失敗している")));
            }
            self.gnu_error = true;
            self.gnu_fill = 0;
        }
        Ok(())
    }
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
