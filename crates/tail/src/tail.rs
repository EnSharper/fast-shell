//! 1 つの入力の末尾 (または `+NUM` 以降) を出力する処理 (GNU の `tail_lines` / `tail_bytes`)。
//!
//! - 通常ファイルの `-n NUM`: 末尾から大きめのブロックで逆向きに読み、区切りの数を SIMD で
//!   数えてブロックごと読み飛ばす。出力の開始位置が決まったら、そこから末尾までを
//!   カーネル内でコピーする。
//! - 通常ファイルの `-c NUM` / `-c +NUM`: シークしてからカーネル内でコピーする。
//! - `-n +NUM`: 先頭から大きめのブロックで読み、区切りの数を SIMD で数えて進む。
//!   残りはカーネル内でコピーする (パイプなら `splice`)。
//! - パイプ等: 一定の大きさのブロックの列に読み込み、不要になった古いブロックを
//!   使い回しながら最後の NUM 行 (バイト) を保持する。

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Seek, SeekFrom};

use fsh_common::bytes::count_byte;
use fsh_common::pipegrow;
use fsh_common::safeio::safe_read;
use fsh_common::{io_error_message, IN_BUF_SIZE};

use crate::output::{Fatal, Limit, Out};
use crate::sys::{self, Kind, Stat};

/// 末尾から逆向きに読むときの最初のブロックの大きさ。
const BACKWARD_FIRST: u64 = 16 * 1024;
/// GNU が末尾から逆向きに読むブロックの大きさ (glibc の `BUFSIZ`)。
const GNU_BUFSIZ: u64 = 8 * 1024;
/// 末尾から逆向きに読むときのブロックの最大の大きさ (読むたびに 2 倍にする)。
const BACKWARD_MAX: u64 = 1024 * 1024;
/// パイプ等を読むときのブロックの大きさ。
const PIPE_CHUNK: usize = 64 * 1024;
/// 通常ファイルをパイプと同じ方法で読むときのブロックの大きさ。この方法で読むのはブロック
/// (`st_blksize`) 以下の小さいファイルなので、大きいブロックを確保してゼロで埋める手間を省く。
const FILE_CHUNK: usize = 8 * 1024;

/// 出力する範囲の指定。
#[derive(Clone, Copy, Debug)]
pub struct Params {
    pub count_lines: bool,
    pub from_start: bool,
    pub line_end: u8,
    pub presume_input_pipe: bool,
}

/// `+NUM` の読み飛ばしの結果。
enum Start {
    /// 読み飛ばした (続きを出力する)。
    Ok,
    /// 読み飛ばす前に入力が終わった。
    Eof,
    /// 読み込みエラー (表示済み)。
    Error,
}

/// `file` (表示名 `pretty`) の末尾 `n_units` 行またはバイトを出力する (GNU の `tail`)。
///
/// 戻り値は (成功したか, 入力の位置)。入力の位置は追従でファイルの大きさとして使う。
pub fn tail(
    out: &mut Out,
    file: &mut File,
    pretty: &OsStr,
    n_units: u64,
    p: &Params,
) -> Result<(bool, u64), Fatal> {
    let st = match sys::fstat(file) {
        Ok(st) => st,
        Err(e) => {
            let msg = format!(
                "cannot fstat {}: {}",
                out.quoteaf(pretty),
                io_error_message(&e)
            );
            out.error(msg)?;
            return Ok((false, 0));
        }
    };
    if !st.is_regular() {
        // 読み込みで待つ可能性がある
        out.flush_before_wait()?;
    }
    if p.count_lines {
        tail_lines(out, file, pretty, n_units, p, &st)
    } else {
        tail_bytes(out, file, pretty, n_units, p, &st)
    }
}

/// シークする。失敗したら GNU と同じメッセージを表示して終了する (GNU の `xlseek`)。
pub fn xlseek(out: &mut Out, file: &mut File, pos: SeekFrom, pretty: &OsStr) -> Result<u64, Fatal> {
    match file.seek(pos) {
        Ok(p) => Ok(p),
        Err(e) => {
            let (what, offset) = match pos {
                SeekFrom::Start(n) => ("offset", n.to_string()),
                SeekFrom::Current(n) => ("relative offset", n.to_string()),
                SeekFrom::End(n) => ("end-relative offset", n.to_string()),
            };
            let msg = format!(
                "{}: cannot seek to {what} {offset}: {}",
                out.quotef(pretty),
                io_error_message(&e)
            );
            out.error(msg)?;
            Err(Fatal::Exit(1))
        }
    }
}

/// シークを試みる。Windows では通常ファイル以外 (パイプ等) はシークできないものとする。
fn try_seek(file: &mut File, pos: SeekFrom, st: &Stat) -> Option<u64> {
    if cfg!(windows) && !st.is_regular() {
        return None;
    }
    file.seek(pos).ok()
}

/// 読み始めの位置から `read` バイト進んだ入力の、残りすべて。
fn rest_of(st: &Stat, read: u64) -> Limit {
    // 大きさが当てにならないファイル (procfs 等) でも、終わりまで読む
    Limit::to_eof(st.is_regular().then(|| st.size.saturating_sub(read)))
}

fn tail_bytes(
    out: &mut Out,
    file: &mut File,
    pretty: &OsStr,
    n: u64,
    p: &Params,
    st: &Stat,
) -> Result<(bool, u64), Fatal> {
    let mut read_pos = 0u64;
    let limit = if p.from_start {
        let skipped = !p.presume_input_pipe
            && n <= i64::MAX as u64
            && if st.is_regular() {
                xlseek(out, file, SeekFrom::Current(n as i64), pretty)?;
                true
            } else {
                try_seek(file, SeekFrom::Current(n as i64), st).is_some()
            };
        if skipped {
            read_pos += n;
        } else {
            match start_bytes(out, file, pretty, n, st, &mut read_pos)? {
                Start::Ok => {}
                Start::Eof => return Ok((true, read_pos)),
                Start::Error => return Ok((false, read_pos)),
            }
        }
        rest_of(st, read_pos)
    } else if !p.presume_input_pipe && st.is_regular() && st.size > st.blksize {
        // 通常ファイル: 末尾から n バイトの位置へシークする (GNU と同じく、読み始めの位置より
        // 前には戻らない)。n が off_t に収まらない場合も同じ結果になる
        let end_pos = st.size;
        let mut current_pos = xlseek(out, file, SeekFrom::Current(0), pretty)?;
        if current_pos < end_pos && n < end_pos - current_pos {
            current_pos = end_pos - n;
            xlseek(out, file, SeekFrom::Start(current_pos), pretty)?;
        }
        read_pos = current_pos;
        Limit::Bytes(n)
    } else {
        // GNU と同じ判定: 小さい通常ファイル (procfs 等で大きさが 0 のものを含む) や
        // シークできない入力は、すべて読んで最後の n バイトを残す
        let mut end_pos: i64 = -1;
        let mut current_pos: i64 = -1;
        if !p.presume_input_pipe && n <= i64::MAX as u64 {
            if st.is_regular() {
                end_pos = st.size as i64;
            } else if let Some(c) = try_seek(file, SeekFrom::End(-(n as i64)), st) {
                current_pos = c as i64;
                end_pos = current_pos.saturating_add(n as i64);
            }
        }
        if end_pos <= st.blksize as i64 {
            let ok = pipe_bytes(out, file, pretty, n, st, &mut read_pos)?;
            return Ok((ok, read_pos));
        }
        if current_pos == -1 {
            current_pos = xlseek(out, file, SeekFrom::Current(0), pretty)? as i64;
        }
        if current_pos < end_pos && (n as i64) < end_pos - current_pos {
            current_pos = end_pos - n as i64;
            xlseek(out, file, SeekFrom::Start(current_pos as u64), pretty)?;
        }
        read_pos = current_pos as u64;
        Limit::Bytes(n)
    };
    read_pos += out.dump(file, limit, pretty, None)?;
    Ok((true, read_pos))
}

fn tail_lines(
    out: &mut Out,
    file: &mut File,
    pretty: &OsStr,
    n: u64,
    p: &Params,
    st: &Stat,
) -> Result<(bool, u64), Fatal> {
    let mut read_pos = 0u64;
    if p.from_start {
        match start_lines(out, file, pretty, n, p.line_end, st, &mut read_pos)? {
            Start::Ok => {}
            Start::Eof => return Ok((true, read_pos)),
            Start::Error => return Ok((false, read_pos)),
        }
        read_pos += out.dump(file, rest_of(st, read_pos), pretty, None)?;
        return Ok((true, read_pos));
    }

    // 末尾までシークできる通常ファイルだけ逆向きに読む
    let mut start_pos = None;
    if !p.presume_input_pipe && st.is_regular() {
        if let Ok(sp) = file.stream_position() {
            start_pos = Some(sp);
            if let Ok(end_pos) = file.seek(SeekFrom::End(0)) {
                if sp < end_pos {
                    read_pos = end_pos;
                    let ok = end_pos == 0
                        || file_lines(
                            out,
                            file,
                            pretty,
                            n,
                            p.line_end,
                            sp,
                            end_pos,
                            &mut read_pos,
                        )?;
                    return Ok((ok, read_pos));
                }
            }
        }
    }
    // 末尾へシークした後でここに来た場合は、読み始めの位置へ戻してから読む
    if let Some(sp) = start_pos {
        xlseek(out, file, SeekFrom::Start(sp), pretty)?;
    }
    let ok = pipe_lines(out, file, pretty, n, p.line_end, st, &mut read_pos)?;
    Ok((ok, read_pos))
}

/// `block` 内の `delim` の位置を順に返す。
///
/// 区切りの数は `count_byte` (SIMD) で数え済みで、これは位置が決まる最後の 1 ブロックだけに使う。
/// memchr クレートの `memchr_iter` / `memrchr_iter` と比べて速度に差が無かった
/// (改行が密な入力ではこちらが速い) ため、依存を増やさずに標準のイテレータで探す。
fn positions(block: &[u8], delim: u8) -> impl DoubleEndedIterator<Item = usize> + '_ {
    block
        .iter()
        .enumerate()
        .filter(move |&(_, &b)| b == delim)
        .map(|(i, _)| i)
}

/// `block` の末尾から数えて `nth` 番目 (0 始まり) の `delim` の位置。
fn nth_from_end(block: &[u8], delim: u8, nth: u64) -> Option<usize> {
    positions(block, delim)
        .rev()
        .nth(usize::try_from(nth).ok()?)
}

/// `block` の先頭から数えて `nth` 番目 (0 始まり) の `delim` の位置。
fn nth_from_start(block: &[u8], delim: u8, nth: u64) -> Option<usize> {
    positions(block, delim).nth(usize::try_from(nth).ok()?)
}

/// 通常ファイルの `start_pos..end_pos` の最後の `n` 行を出力する (GNU の `file_lines`)。
///
/// データは `end_pos` より手前で終わる場合がある (大きさを 4096 などと報告する sysfs のファイルや、
/// 読んでいる間に短くなったファイル)。そのときは読めた分だけを対象にする。ただし GNU は
/// `start_pos` から [`GNU_BUFSIZ`] ごとに区切ったブロックを末尾から読むので、それに合わせる。
///
/// - 最後の 2 つのブロックにデータが無ければ、何も出力しない。
/// - 最後のブロックにデータが無ければ、改行で終わらない最後の行を 1 行と数えない。
#[expect(
    clippy::too_many_arguments,
    reason = "GNU の同名の関数に合わせた引数で、まとめると対応が追いにくくなる"
)]
fn file_lines(
    out: &mut Out,
    file: &mut File,
    pretty: &OsStr,
    n: u64,
    delim: u8,
    start_pos: u64,
    end_pos: u64,
    read_pos: &mut u64,
) -> Result<bool, Fatal> {
    if n == 0 {
        return Ok(true);
    }
    // 末尾から数えて need 番目 (0 始まり) の区切りの直後から出力する
    let mut need = n;
    let mut pos = end_pos;
    let mut block = BACKWARD_FIRST;
    let mut whole = out.take_buf(block.min(end_pos - start_pos) as usize);
    let mut first = true;
    let out_start = loop {
        if pos == start_pos {
            // 行数が足りない: 読み始めの位置からすべて出力する
            break start_pos;
        }
        let len = block.min(pos - start_pos);
        let bpos = pos - len;
        if (whole.len() as u64) < len {
            whole.resize(len as usize, 0);
        }
        let buf = &mut whole[..len as usize];
        let mut filled = 0;
        while filled < buf.len() {
            match sys::read_at(file, &mut buf[filled..], bpos + filled as u64) {
                Ok(0) => break,
                Ok(k) => filled += k,
                Err(e) => {
                    out.read_error(pretty, &e)?;
                    return Ok(false);
                }
            }
        }
        let buf = &buf[..filled];
        if first {
            let data_end = bpos + filled as u64;
            // GNU が最初に読むブロックの位置と、その 1 つ前のブロックの位置
            let gnu_first = start_pos + (end_pos - start_pos - 1) / GNU_BUFSIZ * GNU_BUFSIZ;
            let gnu_second = gnu_first.saturating_sub(GNU_BUFSIZ).max(start_pos);
            if data_end <= gnu_second && gnu_second < gnu_first {
                *read_pos = gnu_second;
                xlseek(out, file, SeekFrom::Start(gnu_second), pretty)?;
                out.return_buf(whole);
                return Ok(true);
            }
            // 改行で終わらないファイルの最後の不完全な行も 1 行と数える
            if data_end > gnu_first && buf.last().is_some_and(|&b| b != delim) {
                need -= 1;
            }
        } else if filled == 0 {
            // 読んでいる間にファイルが短くなった
            return Ok(true);
        }
        first = false;
        let count = count_byte(buf, delim);
        if count > need {
            let idx = nth_from_end(buf, delim, need).expect("区切りの数を数えた");
            if pos == end_pos {
                // 出力する部分がすべて最初 (末尾) のブロックにある: そのまま書く。
                // ファイル位置は GNU と同じく、読んだデータの終わり (通常は末尾で、既にそこにある)
                out.write(&buf[idx + 1..])?;
                *read_pos = bpos + filled as u64;
                if *read_pos != end_pos {
                    xlseek(out, file, SeekFrom::Start(*read_pos), pretty)?;
                }
                out.return_buf(whole);
                return Ok(true);
            }
            break bpos + idx as u64 + 1;
        }
        need -= count;
        pos = bpos;
        block = (block * 2).min(BACKWARD_MAX);
    };
    out.return_buf(whole);
    xlseek(out, file, SeekFrom::Start(out_start), pretty)?;
    *read_pos = out_start + out.dump(file, Limit::Bytes(end_pos - out_start), pretty, None)?;
    Ok(true)
}

/// パイプ等の入力を読むブロック。
struct Chunk {
    data: Box<[u8]>,
    len: usize,
    /// このブロックに含まれる区切りの数。
    lines: u64,
}

impl Chunk {
    fn new(size: usize) -> Self {
        Chunk {
            data: vec![0u8; size].into_boxed_slice(),
            len: 0,
            lines: 0,
        }
    }

    fn reset(mut self) -> Self {
        self.len = 0;
        self.lines = 0;
        self
    }

    fn bytes(&self) -> &[u8] {
        &self.data[..self.len]
    }
}

/// パイプ等で保持する量。
#[derive(Clone, Copy)]
enum Keep {
    /// 最後の n 行 (区切り delim)。
    Lines { n: u64, delim: u8 },
    /// 最後の n バイト。
    Bytes(u64),
}

impl Keep {
    fn n(self) -> u64 {
        match self {
            Keep::Lines { n, .. } | Keep::Bytes(n) => n,
        }
    }

    /// ブロックの重み (行数またはバイト数)。
    fn weight(self, c: &Chunk) -> u64 {
        match self {
            Keep::Lines { .. } => c.lines,
            Keep::Bytes(_) => c.len as u64,
        }
    }
}

/// 入力をすべて読み、不要になった先頭のブロックを捨てながら保持する。
///
/// 戻り値は (保持しているブロックの列, その重みの合計)。読み込みエラーなら `None` (表示済み)。
/// 空の入力なら空のブロック 1 つを返す。
fn read_chunks(
    out: &mut Out,
    file: &mut File,
    pretty: &OsStr,
    st: &Stat,
    keep: Keep,
    read_pos: &mut u64,
) -> Result<Option<(VecDeque<Chunk>, u64)>, Fatal> {
    if st.kind == Kind::Fifo {
        pipegrow::grow(file, pipegrow::GROWN_PIPE_SIZE);
    }
    let n = keep.n();
    // 大きさが当てにならないファイル (procfs 等) なら大きい場合もあるが、ブロックの数が増えるだけ
    let size = if st.is_regular() && st.size <= FILE_CHUNK as u64 {
        FILE_CHUNK
    } else {
        PIPE_CHUNK
    };
    let mut chunks = VecDeque::new();
    chunks.push_back(Chunk::new(size));
    let mut spare: Option<Chunk> = None;
    let mut total = 0u64;
    loop {
        let last = chunks.back_mut().expect("常に 1 つ以上ある");
        if last.len == last.data.len() {
            // 先頭のブロックを除いても n 単位より多く残るなら、先頭は出力に含まれない
            // (GNU と同じ条件。最後の不完全な行の分を考えて等号は含めない)
            while chunks.len() > 1 {
                let w = keep.weight(chunks.front().expect("2 つ以上ある"));
                if total - w <= n {
                    break;
                }
                total -= w;
                spare = chunks.pop_front();
            }
            chunks.push_back(spare.take().map_or_else(|| Chunk::new(size), Chunk::reset));
            continue;
        }
        let got = match safe_read(file, &mut last.data[last.len..]) {
            Ok(0) => break,
            Ok(got) => got,
            Err(e) => {
                out.read_error(pretty, &e)?;
                return Ok(None);
            }
        };
        let new = &last.data[last.len..last.len + got];
        match keep {
            Keep::Lines { delim, .. } => {
                let lines = count_byte(new, delim);
                last.lines += lines;
                total += lines;
            }
            Keep::Bytes(_) => total += got as u64,
        }
        last.len += got;
        *read_pos += got as u64;
    }
    if chunks.len() > 1 && chunks.back().is_some_and(|c| c.len == 0) {
        chunks.pop_back();
    }
    Ok(Some((chunks, total)))
}

/// `chunks[first]` の `skip` バイト目以降と、それに続くブロックを出力する。
fn write_chunks(
    out: &mut Out,
    chunks: &VecDeque<Chunk>,
    first: usize,
    skip: usize,
) -> Result<(), Fatal> {
    out.write(&chunks[first].bytes()[skip..])?;
    for c in chunks.iter().skip(first + 1) {
        out.write(c.bytes())?;
    }
    Ok(())
}

/// パイプ等の最後の `n` 行を出力する (GNU の `pipe_lines`)。
fn pipe_lines(
    out: &mut Out,
    file: &mut File,
    pretty: &OsStr,
    n: u64,
    delim: u8,
    st: &Stat,
    read_pos: &mut u64,
) -> Result<bool, Fatal> {
    let Some((mut chunks, mut total)) =
        read_chunks(out, file, pretty, st, Keep::Lines { n, delim }, read_pos)?
    else {
        return Ok(false);
    };
    let last = chunks.back_mut().expect("常に 1 つ以上ある");
    if last.len == 0 || n == 0 {
        return Ok(true);
    }
    // 改行で終わらない最後の不完全な行も 1 行と数える
    if last.bytes()[last.len - 1] != delim {
        last.lines += 1;
        total += 1;
    }
    let mut first = 0;
    while total - chunks[first].lines > n {
        total -= chunks[first].lines;
        first += 1;
    }
    let mut skip = 0;
    if total > n {
        // total - n <= chunks[first].lines が保証されている
        let idx = nth_from_start(chunks[first].bytes(), delim, total - n - 1)
            .expect("区切りの数を数えた");
        skip = idx + 1;
    }
    write_chunks(out, &chunks, first, skip)?;
    Ok(true)
}

/// パイプ等の最後の `n` バイトを出力する (GNU の `pipe_bytes`)。
fn pipe_bytes(
    out: &mut Out,
    file: &mut File,
    pretty: &OsStr,
    n: u64,
    st: &Stat,
    read_pos: &mut u64,
) -> Result<bool, Fatal> {
    let Some((chunks, mut total)) = read_chunks(out, file, pretty, st, Keep::Bytes(n), read_pos)?
    else {
        return Ok(false);
    };
    let mut first = 0;
    while total - chunks[first].len as u64 > n {
        total -= chunks[first].len as u64;
        first += 1;
    }
    // total - n <= chunks[first].len が保証されている
    let skip = total.saturating_sub(n) as usize;
    write_chunks(out, &chunks, first, skip)?;
    Ok(true)
}

/// 先頭の `n` バイトを読んで捨て、読み過ぎた分を出力する (GNU の `start_bytes`)。
fn start_bytes(
    out: &mut Out,
    file: &mut File,
    pretty: &OsStr,
    mut n: u64,
    st: &Stat,
    read_pos: &mut u64,
) -> Result<Start, Fatal> {
    if st.kind == Kind::Fifo {
        pipegrow::grow(file, pipegrow::GROWN_PIPE_SIZE);
    }
    let mut buf = out.take_buf(IN_BUF_SIZE);
    while n > 0 {
        let got = match safe_read(file, &mut buf) {
            Ok(0) => {
                out.return_buf(buf);
                return Ok(Start::Eof);
            }
            Ok(got) => got,
            Err(e) => {
                out.read_error(pretty, &e)?;
                return Ok(Start::Error);
            }
        };
        *read_pos += got as u64;
        if got as u64 <= n {
            n -= got as u64;
        } else {
            out.write(&buf[n as usize..got])?;
            break;
        }
    }
    out.return_buf(buf);
    Ok(Start::Ok)
}

/// 先頭の `n` 行を読んで捨て、読み過ぎた分を出力する (GNU の `start_lines`)。
fn start_lines(
    out: &mut Out,
    file: &mut File,
    pretty: &OsStr,
    mut n: u64,
    delim: u8,
    st: &Stat,
    read_pos: &mut u64,
) -> Result<Start, Fatal> {
    if n == 0 {
        return Ok(Start::Ok);
    }
    if st.kind == Kind::Fifo {
        pipegrow::grow(file, pipegrow::GROWN_PIPE_SIZE);
    }
    let mut buf = out.take_buf(IN_BUF_SIZE);
    loop {
        let got = match safe_read(file, &mut buf) {
            Ok(0) => {
                out.return_buf(buf);
                return Ok(Start::Eof);
            }
            Ok(got) => got,
            Err(e) => {
                out.read_error(pretty, &e)?;
                return Ok(Start::Error);
            }
        };
        *read_pos += got as u64;
        let block = &buf[..got];
        // ブロック内の区切りが足りなければ数えるだけで読み飛ばす
        let count = count_byte(block, delim);
        if count < n {
            n -= count;
            continue;
        }
        let idx = nth_from_start(block, delim, n - 1).expect("区切りの数を数えた");
        out.write(&block[idx + 1..])?;
        out.return_buf(buf);
        return Ok(Start::Ok);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 大きさを `end` と報告する、実際には `data` だけのファイルの最後の `n` 行と、処理後の入力の位置。
    fn shrunk(test: &str, data: &[u8], end: u64, n: u64) -> (Vec<u8>, u64) {
        let base = std::env::temp_dir().join(format!("fsh-tail-{test}-{}", std::process::id()));
        let (input, output) = (base.with_extension("in"), base.with_extension("out"));
        std::fs::write(&input, data).unwrap();
        let mut file = File::open(&input).unwrap();
        file.seek(SeekFrom::Start(end)).unwrap();
        let mut out = Out::new(File::create(&output).unwrap().into(), true);
        let mut read_pos = end;
        let ok = file_lines(
            &mut out,
            &mut file,
            OsStr::new("in"),
            n,
            b'\n',
            0,
            end,
            &mut read_pos,
        );
        assert!(ok.unwrap());
        out.finish().unwrap();
        assert_eq!(file.stream_position().unwrap(), read_pos);
        drop((file, out));
        let got = std::fs::read(&output).unwrap();
        let _ = std::fs::remove_file(&input);
        let _ = std::fs::remove_file(&output);
        (got, read_pos)
    }

    /// データが報告された大きさより手前で終わるファイル (GNU と比べて確かめた結果)。
    #[test]
    fn file_shorter_than_reported() {
        let run = |data: &[u8], end, n| shrunk("shorter", data, end, n);
        // 行数が足りない場合と、最初のブロックで足りる場合
        assert_eq!(run(b"65536\n", 4096, 10), (b"65536\n".to_vec(), 6));
        assert_eq!(run(b"a\nb\nc\n", 4096, 2), (b"b\nc\n".to_vec(), 6));
        assert_eq!(run(b"a\nb\nc", 4096, 1), (b"c".to_vec(), 5));
        assert_eq!(run(b"", 4096, 10), (Vec::new(), 0));
        // GNU が最初に読む 8192 バイト目以降が空でも、その前のブロックは読む
        assert_eq!(run(b"a\nb\n", 12288, 1), (b"b\n".to_vec(), 4));
        // その場合、改行で終わらない最後の行は数えない
        assert_eq!(run(b"a\nb\nc", 12288, 1), (b"b\nc".to_vec(), 5));
        // 続けて 2 つのブロックが空なら、何も出力しない
        assert_eq!(run(b"a\nb\n", 28672, 1), (Vec::new(), 16384));
        // 8192 バイト目以降に少しだけある
        let mut data = vec![b'x'; 8192];
        data.extend(b"\nend\n");
        assert_eq!(run(&data, 12288, 1), (b"end\n".to_vec(), 8197));
        assert_eq!(run(&data, 12288, 5), (data.clone(), 8197));
        // 最初に読む 16 KiB より前まで戻る
        let lines = b"0123456\n".repeat(5000);
        let end = lines.len() as u64 + 10;
        assert_eq!(
            run(&lines, end, 3000),
            (lines[2000 * 8..].to_vec(), lines.len() as u64)
        );
    }

    #[test]
    fn nth_helpers() {
        let b = b"a\nb\nc\n";
        assert_eq!(nth_from_end(b, b'\n', 0), Some(5));
        assert_eq!(nth_from_end(b, b'\n', 2), Some(1));
        assert_eq!(nth_from_end(b, b'\n', 3), None);
        assert_eq!(nth_from_start(b, b'\n', 1), Some(3));
        assert_eq!(nth_from_start(b, 0, 0), None);
    }
}
