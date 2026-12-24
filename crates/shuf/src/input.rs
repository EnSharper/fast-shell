//! 入力の読み込み。

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Seek};

use fsh_common::osstr;
use fsh_common::pipegrow::InputPipe;
use fsh_common::safeio::safe_read;
use fsh_common::InFile;

use crate::rng::{Rand, RandError};

/// 行の並び。各行は区切り (`eol`) で終わる (最後の行に区切りが無ければ補う。GNU と同じ)。
pub struct Lines {
    data: Vec<u8>,
    /// 各行の先頭の位置。末尾に `data.len()` を加えた `行数 + 1` 個。
    starts: Vec<usize>,
}

impl Lines {
    /// `data` (空か、`eol` で終わる) を `eol` で行に分ける。
    ///
    /// # Errors
    ///
    /// 行の位置の配列を確保できなかった場合 ([`ReadError::NoMemory`])。
    fn new(data: Vec<u8>, eol: u8) -> Result<Self, ReadError> {
        let n_lines = fsh_common::bytes::count_byte(&data, eol);
        let mut starts = Vec::new();
        usize::try_from(n_lines)
            .ok()
            .and_then(|n| n.checked_add(1))
            .and_then(|n| starts.try_reserve_exact(n).ok())
            .ok_or(ReadError::NoMemory)?;
        advise_huge_pages(starts.spare_capacity_mut());
        starts.push(0);
        starts.extend(memchr::memchr_iter(eol, &data).map(|p| p + 1));
        Ok(Lines { data, starts })
    }

    /// `-e` の引数をそれぞれ 1 行とする。
    pub fn from_args(args: &[OsString], eol: u8) -> Self {
        let mut data = Vec::new();
        let mut starts = Vec::with_capacity(args.len() + 1);
        starts.push(0);
        for a in args {
            let a = osstr::to_bytes(a);
            // GNU は C 文字列として扱うため、NUL 以降は無視される (Unix の引数には現れない)
            let a = a.split(|&b| b == 0).next().unwrap_or(&[]);
            data.extend_from_slice(a);
            data.push(eol);
            starts.push(data.len());
        }
        Lines { data, starts }
    }

    /// `file` (`None` は Windows のディレクトリ) の残りをすべて読む。
    ///
    /// # Errors
    ///
    /// 読み込み (読み込み用のバッファの確保を含む) に失敗した場合は [`ReadError::Io`]、
    /// 読めた後に行の位置の配列を確保できなかった場合は [`ReadError::NoMemory`]。
    pub fn read(file: Option<InFile>, eol: u8) -> Result<Self, ReadError> {
        let Some(mut file) = file else {
            return Err(ReadError::Io(fsh_common::is_a_directory()));
        };
        let mut data = Vec::new();
        let hint = size_hint(Some(&file));
        if hint < u64::MAX {
            usize::try_from(hint)
                .ok()
                .and_then(|n| n.checked_add(1))
                .and_then(|n| data.try_reserve_exact(n).ok())
                .ok_or_else(no_memory)
                .map_err(ReadError::Io)?;
            advise_huge_pages(data.spare_capacity_mut());
        }
        let result = if hint < u64::MAX {
            file.read_to_end(&mut data)
        } else {
            InputPipe::new(&file).read_to_end(&mut data)
        };
        match result {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::OutOfMemory => {
                return Err(ReadError::Io(no_memory()))
            }
            Err(e) => return Err(ReadError::Io(e)),
        }
        // GNU の fread_file は末尾に 1 バイトの余裕を確保するので、区切りを補う分の確保の
        // 失敗は読み込みの失敗として扱う
        if data.last().is_some_and(|&b| b != eol) {
            data.try_reserve(1)
                .map_err(|_| ReadError::Io(no_memory()))?;
            data.push(eol);
        }
        Lines::new(data, eol)
    }

    /// 行数。
    pub fn len(&self) -> usize {
        self.starts.len() - 1
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn starts(&self) -> &[usize] {
        &self.starts
    }
}

/// 大きな領域に透過的なヒュージページ (THP) を使うよう指示する (Linux のみ。ヒントなので
/// 失敗は無視する)。
///
/// 全体を読んでから行を乱順に出力するため、ページフォールトと TLB ミスが多い。2 MiB の
/// ページにするとどちらも大きく減る (THP が `madvise` の設定のシステムでも効く)。
pub fn advise_huge_pages<T>(region: &mut [T]) {
    #[cfg(target_os = "linux")]
    {
        const HUGE: usize = 2 << 20;
        let start = region.as_mut_ptr() as usize;
        let end = start + std::mem::size_of_val(region);
        let aligned_start = start.next_multiple_of(HUGE);
        let aligned_end = end & !(HUGE - 1);
        if aligned_end > aligned_start {
            // SAFETY: `region` の内側の範囲 (ページ境界に揃えたもの) に対する助言だけで、
            // メモリの内容や割り当ては変えない。
            unsafe {
                libc::madvise(
                    aligned_start as *mut libc::c_void,
                    aligned_end - aligned_start,
                    libc::MADV_HUGEPAGE,
                );
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = region;
}

/// [`Lines::read`] のエラー。
#[derive(Debug)]
pub enum ReadError {
    /// 読み込みの失敗 (GNU の `read error: ...`)。
    Io(io::Error),
    /// 行の位置の配列を確保できなかった (GNU の `xnmalloc` の失敗: `memory exhausted`)。
    NoMemory,
}

/// [`Arena`] 等で確保できなかったときのエラー (GNU の `xalloc_die`)。
fn memory_exhausted() -> RandError {
    RandError("memory exhausted".into())
}

/// メモリを確保できなかったときのエラー (GNU の `fread_file` が `ENOMEM` で失敗したときの
/// `read error: Cannot allocate memory` と同じ文言にする)。
fn no_memory() -> io::Error {
    io::Error::new(io::ErrorKind::OutOfMemory, "Cannot allocate memory")
}

/// 入力の残りの大きさ (GNU の `input_size`)。通常ファイルでなければ `u64::MAX`。
/// ファイル位置が末尾より後ろなら 0。
pub fn size_hint(file: Option<&File>) -> u64 {
    let Some(file) = file else {
        return u64::MAX;
    };
    let Ok(Some(meta)) = fsh_common::regular_file_metadata(file) else {
        return u64::MAX;
    };
    let mut f = file;
    match f.stream_position() {
        Ok(pos) => meta.len().saturating_sub(pos),
        Err(_) => u64::MAX,
    }
}

/// 入力の読み込みのエラー。
fn read_error(e: &io::Error) -> RandError {
    RandError(format!("read error: {}", fsh_common::io_error_message(e)))
}

/// reservoir sampling で `k` (1 以上) 行を選ぶ (GNU の `read_input_reservoir_sampling`)。
///
/// 最初の `k` 行はそのまま取り、以降の `m` 行目 (0 始まり) では `choose(m + 1)` を引いて
/// `k` 未満ならその位置の行と入れ替える。GNU は `k` 行を読み終えた後、入力の終わりを
/// 確かめる前にもう 1 回乱数を引く (入力がちょうど `k` 行でも引く) ため、同じにする。
/// 選んだ行は、置き換えた結果の位置の順に並べて返す。
pub fn reservoir<R: Rand>(
    file: Option<InFile>,
    eol: u8,
    k: usize,
    rng: &mut R,
) -> Result<Lines, RandError> {
    let Some(file) = file else {
        return Err(read_error(&fsh_common::is_a_directory()));
    };
    let mut slots = Arena::default();
    // 区切りまで読めた行の数
    let mut n: u64 = 0;
    let mut input = InputPipe::new(&file);
    let mut buf = vec![0u8; 1 << 20];
    // buf[start..len] が未処理のデータ。buf[start..scanned] には区切りが無いことを確かめた
    // (長い行をパイプから少しずつ読むときに、同じ範囲を探し直さないようにする)
    let mut start = 0;
    let mut scanned = 0;
    let mut len = 0;
    let mut eof = false;
    loop {
        // 1 行を取り出す (足りなければ読む)
        let line_end = loop {
            let from = scanned.max(start);
            if let Some(p) = memchr::memchr(eol, &buf[from..len]) {
                break Some(from + p + 1);
            }
            scanned = len;
            if eof {
                break None;
            }
            if start > 0 {
                buf.copy_within(start..len, 0);
                len -= start;
                scanned -= start;
                start = 0;
            }
            if len == buf.len() {
                // GNU は行のバッファを確保できなければ xalloc_die で終了する
                buf.try_reserve_exact(buf.len())
                    .map_err(|_| memory_exhausted())?;
                buf.resize(buf.len() * 2, 0);
            }
            match safe_read(&mut input, &mut buf[len..]) {
                Ok(0) => eof = true,
                Ok(r) => len += r,
                Err(e) => return Err(read_error(&e)),
            }
        };
        // 区切りで終わらない最後の行には区切りを補う
        let (line, has_eol) = match line_end {
            Some(end) => {
                let l = start..end;
                start = end;
                (l, true)
            }
            None if start < len => {
                let l = start..len;
                start = len;
                (l, false)
            }
            None => {
                // 入力の終わり。k 行を取り終えていれば GNU は乱数を 1 回余分に引く
                if slots.len() == k {
                    rng.choose(n + 1)?;
                }
                break;
            }
        };
        let target = if slots.len() < k {
            usize::MAX
        } else {
            let j = rng.choose(n + 1)?;
            if j >= k as u64 {
                n += 1;
                continue;
            }
            j as usize
        };
        slots.put(target, &buf[line], (!has_eol).then_some(eol))?;
        n += 1;
    }
    // 読み込み用のバッファを先に解放してから詰め直す
    drop(buf);
    slots.into_lines()
}

/// reservoir の行の置き場所。行は `data` の末尾に追記し、置き換えられた行の分は
/// 捨てたままにする (多くなったら詰め直す)。行ごとに `Vec` を持つより割り当てと
/// キャッシュミスが少ない。
#[derive(Default)]
struct Arena {
    data: Vec<u8>,
    /// 各行の `data` の中の範囲。
    slots: Vec<(usize, usize)>,
    /// 使っている (置き換えられていない) バイト数。
    live: usize,
}

impl Arena {
    fn len(&self) -> usize {
        self.slots.len()
    }

    /// `index` の行を `line` (と `extra` の 1 バイト) にする。`index` が `usize::MAX` なら
    /// 新しい行として加える。
    ///
    /// # Errors
    ///
    /// メモリを確保できなかった場合 (`memory exhausted`)。
    fn put(&mut self, index: usize, line: &[u8], extra: Option<u8>) -> Result<(), RandError> {
        let start = self.data.len();
        self.data
            .try_reserve(line.len() + 1)
            .map_err(|_| memory_exhausted())?;
        self.data.extend_from_slice(line);
        if let Some(b) = extra {
            self.data.push(b);
        }
        let range = (start, self.data.len());
        self.live += range.1 - range.0;
        if index == usize::MAX {
            self.slots.try_reserve(1).map_err(|_| memory_exhausted())?;
            self.slots.push(range);
        } else {
            let old = std::mem::replace(&mut self.slots[index], range);
            self.live -= old.1 - old.0;
            if self.data.len() > (1 << 20) && self.data.len() / 2 > self.live {
                // 詰めた後も追記するので、使っている分の 2 倍を確保する
                self.compact(self.live.saturating_mul(2))?;
            }
        }
        Ok(())
    }

    /// 置き換えられた行の分を、`capacity` バイトの新しい領域に詰める。
    fn compact(&mut self, capacity: usize) -> Result<(), RandError> {
        let mut data = Vec::new();
        data.try_reserve_exact(capacity.max(self.live))
            .map_err(|_| memory_exhausted())?;
        for r in &mut self.slots {
            let start = data.len();
            data.extend_from_slice(&self.data[r.0..r.1]);
            *r = (start, data.len());
        }
        self.data = data;
        Ok(())
    }

    /// 行の位置の順に並べた [`Lines`] にする。
    fn into_lines(mut self) -> Result<Lines, RandError> {
        // 置き換えが無ければ、行は追加した順に隙間なく並んでいるので詰め直さない
        if self.data.len() != self.live {
            self.compact(self.live)?;
        }
        let mut starts = Vec::new();
        starts
            .try_reserve_exact(self.slots.len() + 1)
            .map_err(|_| memory_exhausted())?;
        starts.push(0);
        starts.extend(self.slots.iter().map(|r| r.1));
        Ok(Lines {
            data: self.data,
            starts,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_lines() {
        let l = Lines::new(b"a\nbb\nc\n".to_vec(), b'\n').unwrap();
        assert_eq!(l.len(), 3);
        assert_eq!(l.data(), b"a\nbb\nc\n");
        assert_eq!(l.starts(), [0, 2, 5, 7]);
        assert_eq!(Lines::new(Vec::new(), b'\n').unwrap().len(), 0);
        let l = Lines::from_args(&["x".into(), "".into()], 0);
        assert_eq!(l.data(), b"x\0\0");
        assert_eq!(l.len(), 2);
    }
}
