//! レコードを逆順に出力する処理 (GNU tac の `tac_seekable` の移植)。
//!
//! ファイルの末尾から `read_size` バイトずつ前へ読み、バッファの中で区切りを後ろから探す。
//! 区切りが見つかるたびにその後ろのレコードを出力し、見つからなければ前のブロックを読み足す。
//!
//! GNU の出力は、正規表現の区切り (`-r`) や自分自身と重なりうる区切り (`-s aa` 等) では
//! ブロックの境界の位置で変わる (境界をまたぐ一致の扱いが異なる)。そのような区切りでは
//! GNU と同じ大きさ (8192 バイトから) と同じ境界でブロックを読む。それ以外の区切りでは
//! 結果が境界によらない (GNU が未出力のデータの外にある古い内容を読んでしまう場合を除く。
//! README の「GNU との差異」を参照) ので、大きなブロックで読み、[`RevScanner`] で高速に探す。
//! 区切りの比較は常に未出力のデータ (`past_end` まで) の中だけで行う。

use std::io::{self, Read, Seek, SeekFrom};

use fsh_common::io_error_message;
use fsh_common::quote::{shell_quote, Style};
use fsh_common::regex::Regex;
use fsh_common::safeio::{full_read, safe_read};
use fsh_common::scan::RevScanner;

use crate::output::{Fatal, Output};

/// GNU の初期の `read_size` (`INITIAL_READSIZE`)。
const GNU_INITIAL_READSIZE: usize = 8192;

/// 境界によらない区切りで使う `read_size`。
const FAST_READSIZE: usize = 1024 * 1024;

/// 区切り。
pub enum Separator {
    /// 文字列 (`-s`)。
    Literal(Vec<u8>),
    /// 正規表現 (`-r`)。
    Regex(Box<Regex>),
}

/// 複数のファイルにまたがって保つ状態 (GNU では大域変数)。
pub struct Tac {
    sep: Separator,
    /// 区切りを後ろのレコードの先頭に付ける (`-b`)。
    before: bool,
    /// 一度に読む量。GNU と同じく、長いレコードで倍になり、ファイルの先頭で縮むことがあり、
    /// 次のファイルに引き継ぐ。
    read_size: usize,
    buf: Vec<u8>,
    utf8: bool,
}

/// 区切りの一致の結果。
enum Found {
    /// 位置と長さ。
    At(usize, usize),
    None,
}

impl Tac {
    pub fn new(sep: Separator, before: bool, utf8: bool) -> Self {
        let read_size = match &sep {
            Separator::Literal(sep) if !has_border(sep) => FAST_READSIZE,
            Separator::Literal(sep) => {
                // GNU: sentinel_length (区切りの長さ) が read_size / 2 以上なら倍にする
                let mut rs = GNU_INITIAL_READSIZE;
                while sep.len() >= rs / 2 {
                    rs *= 2;
                }
                rs
            }
            Separator::Regex(_) => GNU_INITIAL_READSIZE,
        };
        Tac {
            sep,
            before,
            read_size,
            buf: Vec::new(),
            utf8,
        }
    }

    /// 位置 `file_pos` (末尾) まであるファイルを逆順に出力する。全体を処理できたら `Ok(true)`。
    pub fn tac_seekable<R: Read + Seek>(
        &mut self,
        input: &mut R,
        name: &[u8],
        mut file_pos: u64,
        out: &mut Output,
    ) -> Result<bool, Fatal> {
        let sep_len = match &self.sep {
            Separator::Literal(sep) => sep.len(),
            Separator::Regex(_) => 0,
        };
        let mut first_time = true;
        // 最初の読み込みで端数を読み、残りを read_size の倍数にする
        let remainder = file_pos % self.read_size as u64;
        // 最初の読み込みの量。端数がわかっていれば、それより 1 バイトだけ多く読めば足りる
        // (小さなファイルで大きなバッファを確保しない)
        let mut want = self.read_size;
        if remainder != 0 {
            file_pos -= remainder;
            want = want.min(remainder as usize + 1);
            if let Err(e) = input.seek(SeekFrom::Start(file_pos)) {
                self.seek_failed(out, name, &e)?;
            }
        }

        // 末尾を後ろから探す (サイズが目安でしかない proc 等のファイル向け)
        let mut saved = loop {
            self.ensure_capacity(want);
            match safe_read(input, &mut self.buf[..want]) {
                Ok(0) if file_pos != 0 => {
                    let rs = self.read_size as i64;
                    if let Err(e) = input.seek(SeekFrom::Current(-rs)) {
                        self.seek_failed(out, name, &e)?;
                    }
                    file_pos -= self.read_size as u64;
                    want = self.read_size;
                }
                other => break other,
            }
        };
        // 末尾を前へ探す
        while let Ok(n) = saved {
            if n != self.read_size {
                break;
            }
            match safe_read(input, &mut self.buf[..self.read_size]) {
                Ok(0) => break,
                Ok(n) => {
                    file_pos += n as u64;
                    saved = Ok(n);
                }
                Err(e) => saved = Err(e),
            }
        }
        let saved = match saved {
            Ok(n) => n,
            Err(e) => {
                self.read_error(out, name, Some(&e))?;
                return Ok(false);
            }
        };

        let mut past_end = saved;
        // 区切りを探し始める位置 (GNU の match_start)。文字列の区切りでは負になりうる
        let mut match_start = past_end as isize;
        if sep_len > 0 {
            match_start -= sep_len as isize - 1;
        }

        loop {
            let found = match &self.sep {
                // 文字列の区切りでは、バッファ内の一致をまとめて後ろからたどる
                Separator::Literal(sep) => {
                    if match_start >= 1 {
                        // 開始位置が match_start - 1 以下で、past_end を超えない一致
                        let end = (match_start as usize - 1 + sep_len).min(past_end);
                        if let [byte] = sep[..] {
                            // 1 バイトの区切りは見つけた位置がそのまま一致になる
                            // (残りの比較や重なりの判定が要らない)
                            for start in RevScanner::new(&self.buf[..end], byte, None) {
                                emit_record(
                                    &self.buf,
                                    out,
                                    self.before,
                                    start,
                                    1,
                                    &mut past_end,
                                    &mut first_time,
                                )?;
                            }
                        } else {
                            let mut limit = end;
                            for start in RevScanner::new(&self.buf[..end], sep[0], Some(sep[1])) {
                                // 直前に見つけた区切りと重ならないもの (GNU と同じ)
                                if start + sep_len > limit
                                    || self.buf[start + 2..start + sep_len] != sep[2..]
                                {
                                    continue;
                                }
                                emit_record(
                                    &self.buf,
                                    out,
                                    self.before,
                                    start,
                                    sep_len,
                                    &mut past_end,
                                    &mut first_time,
                                )?;
                                limit = start;
                            }
                        }
                    }
                    Found::None
                }
                Separator::Regex(re) => {
                    // glibc の regoff_t (int) に収まらない長さは扱えない
                    let i = match_start as usize;
                    if i > i32::MAX as usize {
                        return Err(Fatal::Exit("record too large".into()));
                    }
                    // glibc の re_search が -2 を返した場合 (GNU と同じ文面で終了する)
                    re.search_backward(&self.buf[..i])
                        .map_err(|_| Fatal::Exit("error in regular expression search".into()))?
                        .map_or(Found::None, |(s, e)| Found::At(s, e - s))
                }
            };
            match found {
                Found::None => {
                    if file_pos == 0 {
                        // ファイルの先頭に達した
                        out.write(&self.buf[..past_end])?;
                        return Ok(true);
                    }
                    let saved = past_end;
                    if saved > self.read_size {
                        self.read_size = self
                            .read_size
                            .checked_mul(2)
                            .ok_or_else(|| Fatal::Exit("memory exhausted".into()))?;
                    }
                    // 1 つ前のブロックの先頭へ戻る
                    if file_pos >= self.read_size as u64 {
                        file_pos -= self.read_size as u64;
                    } else {
                        // file_pos < read_size なので usize に収まる
                        self.read_size = file_pos as usize;
                        file_pos = 0;
                    }
                    if let Err(e) = input.seek(SeekFrom::Start(file_pos)) {
                        self.seek_failed(out, name, &e)?;
                    }
                    // 未出力のレコードを後ろへずらして、前に読む場所を空ける
                    let rs = self.read_size;
                    self.ensure_capacity(rs + saved);
                    self.buf.copy_within(..saved, rs);
                    past_end = rs + saved;
                    match_start = if sep_len > 0 {
                        rs as isize
                    } else {
                        past_end as isize
                    };
                    match full_read(input, &mut self.buf[..rs]) {
                        (n, None) if n == rs => {}
                        (_, None) => {
                            self.read_error(out, name, None)?;
                            return Ok(false);
                        }
                        (_, Some(e)) => {
                            self.read_error(out, name, Some(&e))?;
                            return Ok(false);
                        }
                    }
                }
                Found::At(start, len) => {
                    emit_record(
                        &self.buf,
                        out,
                        self.before,
                        start,
                        len,
                        &mut past_end,
                        &mut first_time,
                    )?;
                    // 正規表現では一致の開始位置より前から探す
                    match_start = start as isize;
                }
            }
        }
    }

    fn ensure_capacity(&mut self, n: usize) {
        if self.buf.len() < n {
            self.buf.resize(n, 0);
        }
    }

    fn quoted(&self, name: &[u8]) -> String {
        shell_quote(name, Style::IfNeeded, self.utf8)
    }

    fn seek_failed(&self, out: &mut Output, name: &[u8], e: &io::Error) -> Result<(), Fatal> {
        out.report_error(format!(
            "{}: seek failed: {}",
            self.quoted(name),
            io_error_message(e)
        ))
    }

    fn read_error(
        &self,
        out: &mut Output,
        name: &[u8],
        e: Option<&io::Error>,
    ) -> Result<(), Fatal> {
        let msg = match e {
            Some(e) => format!("{}: read error: {}", self.quoted(name), io_error_message(e)),
            None => format!("{}: read error", self.quoted(name)),
        };
        out.report_error(msg)
    }
}

/// 位置 `start` の長さ `len` の区切りで終わる (`-b` なら始まる) レコードを出力する。
#[inline(always)]
fn emit_record(
    buf: &[u8],
    out: &mut Output,
    before: bool,
    start: usize,
    len: usize,
    past_end: &mut usize,
    first_time: &mut bool,
) -> Result<(), Fatal> {
    if before {
        out.write_range(buf, start, *past_end)?;
        *past_end = start;
    } else {
        let match_end = start + len;
        // ファイルの末尾の区切りなら空のレコードは出力しない
        if !*first_time || match_end != *past_end {
            out.write_range(buf, match_end, *past_end)?;
        }
        *past_end = match_end;
        *first_time = false;
    }
    Ok(())
}

/// 区切りが自分自身と重なりうるか (真の接頭辞と接尾辞が一致するか)。
fn has_border(sep: &[u8]) -> bool {
    (1..sep.len()).any(|k| sep[..k] == sep[sep.len() - k..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn border() {
        assert!(!has_border(b"\n"));
        assert!(!has_border(b"ab"));
        assert!(!has_border(b"abc"));
        assert!(has_border(b"aa"));
        assert!(has_border(b"abca"));
        assert!(has_border(b"abab"));
    }
}
