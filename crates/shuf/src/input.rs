//! 入力の読み込み。

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Seek};

use fsh_common::osstr;

use crate::rng::{Rand, RandError};

/// 行の並び。各行は区切り (`eol`) で終わる (最後の行に区切りが無ければ補う。GNU と同じ)。
pub struct Lines {
    data: Vec<u8>,
    /// 各行の先頭の位置。末尾に `data.len()` を加えた `行数 + 1` 個。
    starts: Vec<usize>,
}

impl Lines {
    /// `data` を `eol` で行に分ける。
    fn new(mut data: Vec<u8>, eol: u8) -> Self {
        if data.last().is_some_and(|&b| b != eol) {
            data.push(eol);
        }
        let mut starts = Vec::with_capacity(data.len() / 32 + 2);
        advise_huge_pages(starts.spare_capacity_mut());
        starts.push(0);
        starts.extend(memchr::memchr_iter(eol, &data).map(|p| p + 1));
        Lines { data, starts }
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
    pub fn read(file: Option<File>, eol: u8) -> io::Result<Self> {
        let Some(mut file) = file else {
            return Err(fsh_common::is_a_directory());
        };
        let mut data = Vec::new();
        let hint = size_hint(Some(&file));
        if hint < u64::MAX {
            data.reserve_exact(usize::try_from(hint).unwrap_or(0).saturating_add(1));
            advise_huge_pages(data.spare_capacity_mut());
        }
        file.read_to_end(&mut data)?;
        Ok(Lines::new(data, eol))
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
    file: Option<File>,
    eol: u8,
    k: usize,
    rng: &mut R,
) -> Result<Lines, RandError> {
    let Some(mut file) = file else {
        return Err(read_error(&fsh_common::is_a_directory()));
    };
    let mut slots: Vec<Vec<u8>> = Vec::new();
    // 区切りまで読めた行の数
    let mut n: u64 = 0;
    let mut buf = vec![0u8; 1 << 20];
    // buf[start..len] が未処理のデータ
    let mut start = 0;
    let mut len = 0;
    let mut eof = false;
    loop {
        // 1 行を取り出す (足りなければ読む)
        let line_end = loop {
            if let Some(p) = memchr::memchr(eol, &buf[start..len]) {
                break Some(start + p + 1);
            }
            if eof {
                break None;
            }
            if start > 0 {
                buf.copy_within(start..len, 0);
                len -= start;
                start = 0;
            }
            if len == buf.len() {
                buf.resize(buf.len() * 2, 0);
            }
            match file.read(&mut buf[len..]) {
                Ok(0) => eof = true,
                Ok(r) => len += r,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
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
            slots.push(Vec::new());
            slots.len() - 1
        } else {
            let j = rng.choose(n + 1)?;
            if j >= k as u64 {
                n += 1;
                continue;
            }
            j as usize
        };
        let slot = &mut slots[target];
        slot.clear();
        slot.extend_from_slice(&buf[line]);
        if !has_eol {
            slot.push(eol);
        }
        n += 1;
    }
    let total: usize = slots.iter().map(Vec::len).sum();
    let mut data = Vec::with_capacity(total);
    let mut starts = Vec::with_capacity(slots.len() + 1);
    starts.push(0);
    for s in &slots {
        data.extend_from_slice(s);
        starts.push(data.len());
    }
    Ok(Lines { data, starts })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_lines() {
        let l = Lines::new(b"a\nbb\nc".to_vec(), b'\n');
        assert_eq!(l.len(), 3);
        assert_eq!(l.data(), b"a\nbb\nc\n");
        assert_eq!(l.starts(), [0, 2, 5, 7]);
        assert_eq!(Lines::new(Vec::new(), b'\n').len(), 0);
        let l = Lines::from_args(&["x".into(), "".into()], 0);
        assert_eq!(l.data(), b"x\0\0");
        assert_eq!(l.len(), 2);
    }
}
