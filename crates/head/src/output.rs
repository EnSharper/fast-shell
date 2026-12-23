//! 標準出力への書き込み。
//!
//! 通常ファイルを処理している間だけ ([`Output::set_hold`])、GNU の stdio と同じ量・同じ区切りで
//! 溜めて、まとめて書き出す (多数のファイルの短い出力で、ファイルごとに `write` を呼ばない)。
//! 溜めるのは GNU もまだ書き出していない分だけなので、書き込みの失敗に気付く時点も、途中で
//! シグナルを受けて失われる量も GNU と変わらない。出力先が入力と同じファイルのときに読めるデータも、
//! 通常ファイルだけの短いコピーなら GNU と同じになる (次の段落の書き出しと、長いデータのカーネル内コピーの
//! 前の書き出しは GNU より先なので、それらがあると異なる場合がある)。
//!
//! 読み込みで待つ可能性がある入力 (パイプ・端末など) では、データを読み込んだ単位ですぐに書き出す
//! (対話的な入力でもすぐに表示される)。その入力を読む前と、エラーを表示する前には、溜めた分を
//! 書き出す。端末への出力も溜めない。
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
//! 本実装の実際の書き込みは GNU と同じかそれより先になる (失敗するかどうかは GNU より先にわかる) ので、
//! GNU のバッファの量を数えて同じ時点・同じ文面でエラーを報告する。

use std::fs::File;
use std::io::{self, IsTerminal, Write};

use fsh_common::out::stdio_block_size;
use fsh_common::OutFile;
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
    file: OutFile,
    /// まだ書き出していないデータ。GNU の stdio もまだ書き出していない分だけを溜めるので、
    /// 長さは `gnu_fill` 以下。
    pending: Vec<u8>,
    /// ヘッダだけでなくデータも溜めるか ([`Output::set_hold`])。
    hold: bool,
    /// 読み込みに使い回すバッファ ([`Output::take_buf`])。
    read_buf: Vec<u8>,
    /// 実際の書き込みで起きたエラー。設定後の出力は捨てる (GNU と同じ時点で報告する)。
    failed: Option<io::Error>,
    /// GNU の stdio のバッファに溜まっている量 (推定)。
    gnu_fill: u64,
    /// GNU の stdio のバッファが確保されているか (出力したことがあるか)。
    gnu_started: bool,
    /// GNU の stdio のバッファの大きさ (`st_blksize`)。
    gnu_block: u64,
    /// GNU で stdout にエラーの状態が残っているか (`ferror`)。
    gnu_error: bool,
}

impl Output {
    pub fn new(file: OutFile) -> Self {
        let gnu_block = stdio_block_size(&file);
        Output {
            file,
            pending: Vec::new(),
            hold: false,
            read_buf: Vec::new(),
            failed: None,
            gnu_fill: 0,
            gnu_started: false,
            gnu_block,
            gnu_error: false,
        }
    }

    /// 出力先が端末か。GNU の stdio は端末には行ごとに書き出すので、溜めずに書く。
    pub fn is_terminal(&self) -> bool {
        self.file.is_terminal()
    }

    /// 入力の読み込みに使う `len` バイト以上のバッファを取り出す。前の入力の中身が残っている
    /// 場合がある。使い終わったら [`Output::return_buf`] で戻すと、次の入力で使い回す
    /// (多数の短い入力で、確保してゼロで埋める手間を省く)。
    pub fn take_buf(&mut self, len: usize) -> Vec<u8> {
        let mut buf = std::mem::take(&mut self.read_buf);
        if buf.is_empty() {
            // ゼロで埋めた領域を直接確保する (大きいときに、使わない部分に触れない)
            buf = vec![0; len];
        } else if buf.len() < len {
            buf.resize(len, 0);
        }
        buf
    }

    /// [`Output::take_buf`] で取り出したバッファを戻す。
    pub fn return_buf(&mut self, buf: Vec<u8>) {
        self.read_buf = buf;
    }

    /// 続くデータを溜めるか (通常ファイルの短い出力をまとめる)。
    ///
    /// 偽にすると、溜めている分を書き出す。読み込みで待つ可能性がある入力の前に偽にすること。
    pub fn set_hold(&mut self, hold: bool) -> Result<(), Fatal> {
        self.hold = hold;
        if hold {
            Ok(())
        } else {
            self.flush()
        }
    }

    /// ファイル名のヘッダを出力する。続くデータと一緒に書き出すために、[`Output::set_hold`] に
    /// よらず溜める。
    pub fn header(&mut self, data: &[u8]) -> Result<(), Fatal> {
        self.put(data, true)?;
        // GNU の printf は、書き出しに失敗しても終了しない
        let _ = self.account(data.len() as u64, false);
        Ok(())
    }

    /// `data` を書き出す ([`Output::set_hold`] で溜めることにしていれば溜める)。
    pub fn write(&mut self, data: &[u8]) -> Result<(), Fatal> {
        if data.is_empty() {
            return Ok(());
        }
        self.put(data, self.hold)?;
        self.account(data.len() as u64, true)
    }

    /// 溜めている分に続けて `data` を書き出す。`hold` なら、GNU の stdio でもバッファに残る分は
    /// 書き出さずに溜める。
    fn put(&mut self, data: &[u8], hold: bool) -> Result<(), Fatal> {
        if self.failed.is_some() {
            return Ok(());
        }
        let (flushes, fill) = self.fill_after(data.len() as u64);
        if hold && !flushes {
            self.pending.extend_from_slice(data);
            return Ok(());
        }
        // GNU が書き出した後に残る量 `fill` は、`data` の長さを超えない
        let keep = if hold { fill as usize } else { 0 };
        let (now, later) = data.split_at(data.len() - keep);
        let result = if self.pending.is_empty() {
            self.file.write_all(now)
        } else if self.pending.len() + now.len() <= OUT_BUF_SIZE {
            // 溜めている分と短いデータは 1 回の書き込みにまとめる
            self.pending.extend_from_slice(now);
            self.file.write_all(&self.pending)
        } else {
            self.file
                .write_all(&self.pending)
                .and_then(|()| self.file.write_all(now))
        };
        self.pending.clear();
        self.handle(result)?;
        if self.failed.is_none() {
            self.pending.extend_from_slice(later);
        }
        Ok(())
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
        self.gnu_started |= n > 0;
    }

    /// エラーメッセージを `head: MSG` の形で表示する。
    ///
    /// GNU の `error()` と同じく、先に溜めている出力を書き出す。読み手が終了していれば、
    /// 表示せずに [`Fatal::BrokenPipe`] を返す (GNU はここで SIGPIPE により終了する)。
    pub fn report_error(&mut self, msg: impl std::fmt::Display) -> Result<(), Fatal> {
        self.flush()?;
        if self.gnu_fill > 0 {
            if self.failed.is_some() {
                self.gnu_error = true;
            }
            self.gnu_fill = 0;
        }
        fsh_common::report_error(crate::PROG, msg);
        Ok(())
    }

    /// 終了時の処理 (GNU の `close_stdout`)。書き込みエラーがあれば返す
    /// (`Some(エラー)`、errno を表示しない場合は `None`)。
    pub fn finish(mut self) -> Result<(), Option<io::Error>> {
        if self.flush().is_err() {
            // `flush` が返すのは `Fatal::BrokenPipe` だけ
            return Err(Some(io::ErrorKind::BrokenPipe.into()));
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

    /// GNU の stdio で続けて `n` バイトを出力したとき、書き出しが起きるかと、その後にバッファに
    /// 溜まっている量。
    fn fill_after(&self, n: u64) -> (bool, u64) {
        let block = self.gnu_block;
        let total = self.gnu_fill + n;
        // バッファをちょうど埋める量は、次の出力か終了まで書き出さない。ただし最初の出力では、
        // バッファがまだ無いのですぐに書き出す
        let flushes = total > block || (total == block && !self.gnu_started);
        // 書き出すときは、バッファを埋めて書き出し、ブロック単位で直接書き、残りを溜める
        (flushes, if flushes { total % block } else { total })
    }

    /// GNU の stdio で `n` バイトを出力したときのバッファの動きをたどる。
    /// `fwrite` (データ) で書き出しが失敗する時点なら `Fatal::Write` を返す。
    fn account(&mut self, n: u64, fwrite: bool) -> Result<(), Fatal> {
        let (flushes, fill) = self.fill_after(n);
        self.gnu_fill = fill;
        self.gnu_started |= n > 0;
        if !flushes {
            return Ok(());
        }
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// 書き出しの区切りが、GNU の stdio (glibc) と同じになる。
    #[test]
    fn writes_at_the_same_points_as_stdio() {
        let path = std::env::temp_dir().join(format!("fsh-head-output-{}", std::process::id()));
        let file = File::create(&path).unwrap();
        let written = || std::fs::metadata(&path).unwrap().len() as usize;
        let mut out = Output::new(file.into());
        out.set_hold(true).unwrap();
        let block = usize::try_from(out.gnu_block).unwrap();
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
