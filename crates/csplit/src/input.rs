//! 入力の行の管理 (GNU csplit の `load_buffer`・`find_line`・`remove_line` に当たる)。
//!
//! 入力は 1 つの大きなバッファに読み、まだ取り出していない行 (`first_available` 以降) の
//! 終端の位置を記録する。取り出した行は、出力ファイルへの書き込みを溜めておく範囲
//! ([`Input::pending`]) に加えるだけでコピーしない。バッファを詰めるときや出力ファイルを
//! 閉じるときに、溜めた範囲をまとめて書き出す。

use std::collections::VecDeque;
use std::io;

use fsh_common::safeio::safe_read;
use fsh_common::InFile;

/// 1 回に読む量。
const CHUNK: usize = 1 << 20;

/// 行の位置 (バッファの中の `start..end`。`end` は改行の直後)。
pub type Line = (usize, usize);

pub struct Input {
    /// `None` は Windows でディレクトリを開いた場合 (読むと `Is a directory` のエラー)。
    file: Option<InFile>,
    buf: Vec<u8>,
    /// `buf` の中の有効なデータの長さ。
    filled: usize,
    /// `buf[0]` の入力の中での位置。
    base: u64,
    /// まだ取り出していない行の終端 (入力の中での位置)。先頭が `first_available` 行目。
    ends: VecDeque<u64>,
    /// 取り出していない最初の行の先頭 (入力の中での位置)。
    head: u64,
    /// 行に分けていないデータの先頭 (入力の中での位置)。
    scanned: u64,
    /// 入力の終わりに達したか。
    eof: bool,
    /// `ends[0]` の行番号。
    pub first_available: u64,
    /// 出力ファイルに書くために溜めている範囲 (入力の中での位置)。
    pub pending: Option<(u64, u64)>,
    /// 改行を探したバイト数の合計。
    #[cfg(test)]
    searched: u64,
}

impl Input {
    pub fn new(file: Option<InFile>) -> Input {
        Input {
            file,
            buf: Vec::new(),
            filled: 0,
            base: 0,
            ends: VecDeque::new(),
            head: 0,
            scanned: 0,
            eof: false,
            first_available: 1,
            pending: None,
            #[cfg(test)]
            searched: 0,
        }
    }

    /// 溜めている範囲のデータ。
    pub fn pending_data(&self) -> Option<&[u8]> {
        let (s, e) = self.pending?;
        Some(&self.buf[(s - self.base) as usize..(e - self.base) as usize])
    }

    /// 行のデータ。
    pub fn line(&self, line: Line) -> &[u8] {
        &self.buf[line.0..line.1]
    }

    /// 行番号の数 (取り出していないもので、すでに行に分けたもの)。
    fn last_line(&self) -> u64 {
        self.first_available + self.ends.len() as u64
    }

    /// 入力を読み、1 行以上を新たに行に分けたら真 (GNU の `load_buffer`)。
    /// 溜めている書き込みが詰める範囲にかかる場合は、先に `flush` で書き出す。
    pub fn load(
        &mut self,
        flush: &mut dyn FnMut(&[u8]) -> Result<(), crate::split::Exit>,
    ) -> Result<bool, LoadError> {
        if self.eof {
            return Ok(false);
        }
        loop {
            self.make_room(flush)?;
            let start = self.filled;
            let n = match &mut self.file {
                Some(f) => safe_read(f, &mut self.buf[start..]),
                None => Err(fsh_common::is_a_directory()),
            }
            .map_err(LoadError::Read)?;
            self.filled += n;
            if n == 0 {
                self.eof = true;
                let end = self.base + self.filled as u64;
                if self.scanned < end {
                    // 改行で終わらない最後の行
                    self.ends.push_back(end);
                    self.scanned = end;
                    return Ok(true);
                }
                return Ok(false);
            }
            // `scanned` から `start` までには改行が無いと分かっているので、読み足した部分だけを探す
            // (`scanned` から探し直すと、長い行では行の長さの 2 乗の時間がかかる)
            let before = self.ends.len();
            #[cfg(test)]
            {
                self.searched += n as u64;
            }
            for i in memchr::memchr_iter(b'\n', &self.buf[start..self.filled]) {
                self.ends.push_back(self.base + (start + i + 1) as u64);
            }
            if let Some(&last) = self.ends.back() {
                self.scanned = self.scanned.max(last);
            }
            if self.ends.len() > before {
                return Ok(true);
            }
        }
    }

    /// 読み込む場所を空ける。取り出し済みのデータは書き出してから捨てる。
    fn make_room(
        &mut self,
        flush: &mut dyn FnMut(&[u8]) -> Result<(), crate::split::Exit>,
    ) -> Result<(), LoadError> {
        // 小さな入力のために最初は小さく確保し、倍々に大きくする
        let need = if self.buf.len() < CHUNK {
            1 << 16
        } else {
            CHUNK
        };
        if self.buf.len() - self.filled >= need {
            return Ok(());
        }
        let dead = (self.head - self.base) as usize;
        if dead > 0 && dead >= self.filled / 2 {
            if let Some(data) = self.pending_data() {
                flush(data).map_err(LoadError::Exit)?;
                self.pending = None;
            }
            self.buf.copy_within(dead..self.filled, 0);
            self.filled -= dead;
            self.base = self.head;
        }
        if self.buf.len() - self.filled < need {
            let min_len = self.filled.checked_add(need).ok_or(LoadError::NoMemory)?;
            let mut new_len = min_len.max(self.buf.len().saturating_mul(2));
            // 倍の大きさを確保できなければ (32 ビットのアドレス空間など)、必要な分だけで試す。
            // それも失敗したら、GNU の xalloc_die (csplit.c で定義され、cleanup_fatal を呼ぶ)
            // と同じ扱いにする。
            if self
                .buf
                .try_reserve_exact(new_len - self.buf.len())
                .is_err()
            {
                new_len = min_len;
                if self
                    .buf
                    .try_reserve_exact(new_len - self.buf.len())
                    .is_err()
                {
                    return Err(LoadError::NoMemory);
                }
            }
            self.buf.resize(new_len, 0);
        }
        Ok(())
    }

    /// 行番号 `n` の行を返す。入力に無ければ `None` (GNU の `find_line`)。
    pub fn find_line(
        &mut self,
        n: u64,
        flush: &mut dyn FnMut(&[u8]) -> Result<(), crate::split::Exit>,
    ) -> Result<Option<Line>, LoadError> {
        if n < self.first_available {
            return Ok(None);
        }
        while n >= self.last_line() {
            if !self.load(flush)? {
                return Ok(None);
            }
        }
        let k = (n - self.first_available) as usize;
        let start = if k == 0 { self.head } else { self.ends[k - 1] };
        let end = self.ends[k];
        Ok(Some((
            (start - self.base) as usize,
            (end - self.base) as usize,
        )))
    }

    /// 取り出していない最初の行の番号。入力が尽きていれば `None`。
    pub fn first_line(
        &mut self,
        flush: &mut dyn FnMut(&[u8]) -> Result<(), crate::split::Exit>,
    ) -> Result<Option<u64>, LoadError> {
        if self.ends.is_empty() && !self.load(flush)? {
            return Ok(None);
        }
        Ok(Some(self.first_available))
    }

    /// 最初の行を取り出し、その行番号と位置を返す (GNU の `remove_line`)。
    pub fn remove_line(
        &mut self,
        flush: &mut dyn FnMut(&[u8]) -> Result<(), crate::split::Exit>,
    ) -> Result<Option<(u64, u64, u64)>, LoadError> {
        if self.ends.is_empty() && !self.load(flush)? {
            return Ok(None);
        }
        let Some(end) = self.ends.pop_front() else {
            return Ok(None);
        };
        let start = self.head;
        self.head = end;
        let n = self.first_available;
        self.first_available += 1;
        Ok(Some((n, start, end)))
    }

    /// 取り出した行 `start..end` を書き込む範囲に加える。続いていなければ、先に溜めている
    /// 範囲を `flush` で書き出す。
    pub fn save(
        &mut self,
        start: u64,
        end: u64,
        flush: &mut dyn FnMut(&[u8]) -> Result<(), crate::split::Exit>,
    ) -> Result<(), crate::split::Exit> {
        match self.pending {
            Some((s, e)) if e == start => self.pending = Some((s, end)),
            Some(_) => {
                if let Some(data) = self.pending_data() {
                    flush(data)?;
                }
                self.pending = Some((start, end));
            }
            None => self.pending = Some((start, end)),
        }
        Ok(())
    }
}

/// 読み込みの失敗。
pub enum LoadError {
    Read(io::Error),
    /// バッファを広げられなかった (GNU の `xalloc_die` に相当)。
    NoMemory,
    /// 溜めていた書き込みに失敗した。
    Exit(crate::split::Exit),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 何回に分けて読んでも、改行を探すのは 1 バイトにつき 1 回だけ (長い行でも行の長さに比例する時間)。
    #[test]
    fn long_line_is_searched_once() {
        let dir = std::env::temp_dir().join(format!("fsh-csplit-input-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("long");
        let mut data = b"head\n".to_vec();
        data.resize(5 * CHUNK + 123, b'a');
        data.extend_from_slice(b"\nx\ntail");
        std::fs::write(&path, &data).unwrap();

        let mut input = Input::new(Some(InFile::open(&path).unwrap()));
        let mut flush = |_: &[u8]| Ok(());
        let mut lines = Vec::new();
        while let Ok(Some((_, start, end))) = input.remove_line(&mut flush) {
            lines.push((start as usize, end as usize));
        }
        std::fs::remove_dir_all(&dir).unwrap();
        let long_end = 5 * CHUNK + 124;
        let len = data.len();
        assert_eq!(
            lines,
            [
                (0, 5),
                (5, long_end),
                (long_end, long_end + 2),
                (long_end + 2, len)
            ]
        );
        assert_eq!(input.searched, len as u64);
    }
}
