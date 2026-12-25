//! 1 つの入力の先頭部分を出力する処理 (GNU head.c の `head` 以下に相当)。
//!
//! 出力内容・エラー・処理後に残るファイル位置は GNU と同じにする。
//!
//! | モード | 通常ファイル (サイズ > `st_blksize`) | それ以外 (パイプ等・小さいファイル) |
//! |---|---|---|
//! | `-c N` | カーネル内コピー (上限 N) | カーネル内コピー (上限 N) |
//! | `-n N` | 読んで N 行目の終わりを探し、読み過ぎた分だけ位置を戻す | 同左 (戻せなければそのまま) |
//! | `-c -N` | サイズから出力量を求めてカーネル内コピー | 末尾 N バイトを保持しながら出力 |
//! | `-n -N` | 末尾から逆に読んで行末を探し、そこまでカーネル内コピー | 末尾 N 行を保持しながら出力 |

use std::collections::VecDeque;
use std::io::{self, SeekFrom};

use fsh_common::fastcopy::{self, Outcome};
use fsh_common::quote::{shell_quote, Style};
use fsh_common::{bytes, io_error_message, scan, IN_BUF_SIZE};

use crate::input::Input;
use crate::output::{Fatal, Output};

/// GNU の `BUFSIZ`。最初の読み込みの大きさと、`-n -N` で行が足りないときの
/// ファイル位置 (GNU の読み方で決まる) に使う。
const BUFSIZ: usize = 8192;

/// `-n -N` で通常ファイルを末尾から読む単位。
const BACKWARD_CHUNK: u64 = 64 * 1024;

/// 行末を数える単位 (この大きさごとに数えてから、目的の行末を含むブロックだけを走査する)。
const COUNT_BLOCK: usize = 4096;

/// 処理中の入力の情報とエラーの表示。
pub struct Ctx<'a> {
    /// 表示用の名前 (標準入力は `standard input`)。
    pub name: &'a [u8],
    pub utf8: bool,
    pub line_end: u8,
    pub presume_input_pipe: bool,
}

impl Ctx<'_> {
    /// gnulib の `quoteaf` (常にクォート)。
    fn quoteaf(&self) -> String {
        shell_quote(self.name, Style::Always, self.utf8)
    }

    /// gnulib の `quotef` (必要な場合だけクォート)。
    fn quotef(&self) -> String {
        shell_quote(self.name, Style::IfNeeded, self.utf8)
    }

    fn read_error(&self, out: &mut Output, e: &io::Error) -> Result<(), Fatal> {
        out.report_error(format!(
            "error reading {}: {}",
            self.quoteaf(),
            io_error_message(e)
        ))
    }

    fn shrunk(&self, out: &mut Output) -> Result<(), Fatal> {
        out.report_error(format!("{}: file has shrunk too much", self.quotef()))
    }

    fn seek_error(
        &self,
        out: &mut Output,
        offset: i128,
        relative: bool,
        e: &io::Error,
    ) -> Result<(), Fatal> {
        let what = if relative {
            "cannot seek to relative offset"
        } else {
            "cannot seek to offset"
        };
        out.report_error(format!(
            "{}: {what} {offset}: {}",
            self.quotef(),
            io_error_message(e)
        ))
    }

    /// GNU の `elseek (fd, offset, SEEK_SET, ...)`。失敗したら報告して偽。
    fn seek_to(&self, input: &mut Input, out: &mut Output, offset: u64) -> Result<bool, Fatal> {
        match input.seek(SeekFrom::Start(offset)) {
            Ok(_) => Ok(true),
            Err(e) => {
                self.seek_error(out, i128::from(offset), false, &e)?;
                Ok(false)
            }
        }
    }
}

/// 入力の先頭部分を出力する。入力のエラーを報告した場合は `Ok(false)`。
pub fn head(
    ctx: &Ctx,
    input: &mut Input,
    out: &mut Output,
    n_units: u64,
    count_lines: bool,
    elide_from_end: bool,
) -> Result<bool, Fatal> {
    match (elide_from_end, count_lines) {
        (false, false) => head_bytes(ctx, input, out, n_units),
        (false, true) => head_lines(ctx, input, out, n_units),
        (true, _) => elide_tail(ctx, input, out, n_units, count_lines),
    }
}

/// コピーする量がこれ以下なら、カーネル内コピーを使わず read/write でコピーする。
///
/// 短いコピーでは、カーネル内コピーの準備 (入出力の `statx` など) の方が、データがユーザー空間を
/// 通る分より重い。また、まとめて書き出す ([`Output::set_hold`]) にはユーザー空間を通す必要がある。
const SMALL_COPY: u64 = 16 * 1024;

/// 入力の現在位置から最大 `n` バイトをコピーする。
/// 長ければカーネル内コピーを優先し、短いか、使えなければ read/write で処理する。
///
/// 戻り値はコピーしたバイト数 (`n` 未満なら入力の終わりに達したかエラー) と読み込みエラー。
fn copy_n(input: &mut Input, out: &mut Output, n: u64) -> Result<(u64, Option<io::Error>), Fatal> {
    if n == 0 {
        return Ok((0, None));
    }
    let mut copied = 0;
    let small = n <= SMALL_COPY
        || input
            .info()
            .is_ok_and(|i| i.regular && i.size <= SMALL_COPY);
    if !small {
        if let (Some(src), Some(dst)) = (input.file(), out.direct()?) {
            let (outcome, k) = fastcopy::copy_limited(src, dst, n);
            out.add_copied(k);
            match outcome {
                Outcome::Done => return Ok((k, None)),
                Outcome::BrokenPipe => return Err(Fatal::BrokenPipe),
                Outcome::Fallback => copied = k,
                Outcome::ReadFailed(e) => return Ok((k, Some(io::Error::from_raw_os_error(e)))),
                Outcome::WriteFailed(e) => {
                    return Err(Fatal::Write(io::Error::from_raw_os_error(e)));
                }
            }
        }
    }
    // 小さい出力で大きなバッファを確保しない
    let max = if small {
        SMALL_COPY as usize
    } else {
        IN_BUF_SIZE
    };
    let cap = usize::try_from(n - copied).map_or(max, |r| r.min(max));
    let mut buf = out.take_buf(cap);
    let mut error = None;
    while copied < n {
        let want = usize::try_from(n - copied).map_or(cap, |r| r.min(cap));
        let k = match input.read(&mut buf[..want]) {
            Ok(0) => break,
            Ok(k) => k,
            Err(e) => {
                error = Some(e);
                break;
            }
        };
        out.write(&buf[..k])?;
        copied += k as u64;
    }
    out.return_buf(buf);
    Ok((copied, error))
}

/// `-c N`: 先頭 `n` バイト。
fn head_bytes(ctx: &Ctx, input: &mut Input, out: &mut Output, n: u64) -> Result<bool, Fatal> {
    match copy_n(input, out, n)? {
        (_, None) => Ok(true),
        (_, Some(e)) => {
            ctx.read_error(out, &e)?;
            Ok(false)
        }
    }
}

/// `-n N`: 先頭 `n` 行。
///
/// N 行目の終わりより後ろを読んでしまった分は、GNU と同じくファイル位置を戻す
/// (`(head -n 1; cat) < file` で続きを読めるようにする)。
///
/// 通常ファイルでは、読み込みを GNU と同じ `BUFSIZ` から始めて倍々に大きくする
/// (小さい入力では余計に読まず、大きい入力ではシステムコールを減らす)。
/// 位置を戻せないパイプ等では、読み過ぎて後続のコマンドに渡らなくなる量を GNU と
/// 同じにするため、常に `BUFSIZ` ずつ読む。
fn head_lines(ctx: &Ctx, input: &mut Input, out: &mut Output, n: u64) -> Result<bool, Fatal> {
    if n == 0 {
        return Ok(true);
    }
    let mut remaining = n;
    let mut size = BUFSIZ;
    let mut buf = out.take_buf(size);
    while remaining > 0 {
        let len = match input.read(&mut buf[..size]) {
            Ok(0) => break,
            Ok(len) => len,
            Err(e) => {
                ctx.read_error(out, &e)?;
                return Ok(false);
            }
        };
        let chunk = &buf[..len];
        match find_nth(chunk, ctx.line_end, remaining) {
            Ok(pos) => {
                out.write(&chunk[..=pos])?;
                let past = (len - pos - 1) as u64;
                if past > 0 {
                    seek_back(ctx, input, out, past)?;
                }
                break;
            }
            Err(count) => {
                out.write(chunk)?;
                remaining -= count;
            }
        }
        // 種類は、最初の読み込みで足りなかったときだけ調べる
        if size < IN_BUF_SIZE && input.info().is_ok_and(|i| i.regular) {
            size *= 2;
            if buf.len() < size {
                buf.resize(size, 0);
            }
        }
    }
    out.return_buf(buf);
    Ok(true)
}

/// 読み過ぎた `past` バイトだけファイル位置を戻す。
///
/// GNU と同じく、戻せない入力 (パイプ等) では何もしない。通常ファイルで失敗した場合は
/// 報告するが、処理は成功として扱う (GNU と同じ)。
fn seek_back(ctx: &Ctx, input: &mut Input, out: &mut Output, past: u64) -> Result<(), Fatal> {
    let offset = -(past as i64);
    // Windows ではパイプ等の位置の変更が成功してしまう場合があるので、通常ファイルに限る
    if cfg!(windows) && !input.info().is_ok_and(|i| i.regular) {
        return Ok(());
    }
    if let Err(e) = input.seek(SeekFrom::Current(offset)) {
        if input.info().map_or(true, |i| i.regular) {
            ctx.seek_error(out, i128::from(offset), true, &e)?;
        }
    }
    Ok(())
}

/// `-c -N` / `-n -N`: 末尾の `n` 単位を除いて出力する (GNU の `head` の `elide_from_end` 部分)。
fn elide_tail(
    ctx: &Ctx,
    input: &mut Input,
    out: &mut Output,
    n: u64,
    count_lines: bool,
) -> Result<bool, Fatal> {
    let info = match input.info() {
        Ok(info) => info,
        Err(e) => {
            out.report_error(format!(
                "cannot fstat {}: {}",
                ctx.quoteaf(),
                io_error_message(&e)
            ))?;
            return Ok(false);
        }
    };
    let mut current_pos = None;
    if !ctx.presume_input_pipe && info.regular {
        match input.seek(SeekFrom::Current(0)) {
            Ok(pos) => current_pos = Some(pos),
            Err(e) => {
                ctx.seek_error(out, 0, true, &e)?;
                return Ok(false);
            }
        }
    }
    // サイズが当てにならない小さいファイル (procfs 等) は、パイプと同じく実際に読んで処理する
    let seekable = current_pos.filter(|_| info.size > info.blksize);
    if let Some(pos) = seekable {
        return if count_lines {
            if info.size <= pos {
                Ok(true)
            } else {
                elide_lines_seekable(ctx, input, out, n, pos, info.size)
            }
        } else {
            elide_bytes_seekable(ctx, input, out, n, pos, info.size)
        };
    }

    let (written, error) = if count_lines {
        elide_lines_stream(input, out, n, ctx.line_end)?
    } else {
        // 32bit では保持できない量 (GNU と同じ判定)
        if n > (usize::MAX - BUFSIZ) as u64 {
            return Err(Fatal::Exit(format!("{n}: number of bytes is too large")));
        }
        elide_bytes_stream(input, out, n)?
    };
    let mut ok = true;
    if let Some(e) = error {
        ctx.read_error(out, &e)?;
        ok = false;
    }
    // 通常ファイルなら、出力した分の直後に位置を合わせる (GNU と同じ)
    if let Some(pos) = current_pos {
        if !ctx.seek_to(input, out, pos.saturating_add(written))? {
            ok = false;
        }
    }
    Ok(ok)
}

/// `-c -N` (サイズのわかる通常ファイル): 現在位置から `size - n` までをコピーする。
fn elide_bytes_seekable(
    ctx: &Ctx,
    input: &mut Input,
    out: &mut Output,
    n: u64,
    pos: u64,
    size: u64,
) -> Result<bool, Fatal> {
    let remaining = size.saturating_sub(pos);
    if remaining <= n {
        return Ok(true);
    }
    copy_exact(ctx, input, out, remaining - n)
}

/// ちょうど `n` バイトをコピーする (GNU の `copy_fd`)。途中で終わったら `file has shrunk too much`。
fn copy_exact(ctx: &Ctx, input: &mut Input, out: &mut Output, n: u64) -> Result<bool, Fatal> {
    match copy_n(input, out, n)? {
        (k, None) if k == n => Ok(true),
        (_, None) => {
            ctx.shrunk(out)?;
            Ok(false)
        }
        (_, Some(e)) => {
            ctx.read_error(out, &e)?;
            Ok(false)
        }
    }
}

/// `-n -N` (サイズのわかる通常ファイル): 末尾から逆に読んで、末尾から `n + 1` 個目の行末
/// (最後の行が行末で終わっていなければ、それも 1 行と数える) を探し、そこまでを出力する。
fn elide_lines_seekable(
    ctx: &Ctx,
    input: &mut Input,
    out: &mut Output,
    n: u64,
    start: u64,
    size: u64,
) -> Result<bool, Fatal> {
    let len = size - start;
    if n == 0 {
        return copy_exact(ctx, input, out, len);
    }
    let mut buf = vec![0u8; len.min(BACKWARD_CHUNK) as usize];
    // 読み飛ばす行末の数
    let mut skip = n;
    let mut end = size;
    let mut first = true;
    loop {
        let chunk_start = end.saturating_sub(BACKWARD_CHUNK).max(start);
        let want = (end - chunk_start) as usize;
        let got = match input.read_full_at(&mut buf[..want], chunk_start) {
            Ok(got) => got,
            Err(e) => {
                ctx.read_error(out, &e)?;
                return Ok(false);
            }
        };
        let chunk = &buf[..got];
        if first {
            first = false;
            // 行末で終わらない最後の行も 1 行と数える
            if chunk.last().is_some_and(|&b| b != ctx.line_end) {
                skip -= 1;
            }
        }
        match rfind_nth(chunk, ctx.line_end, skip) {
            Ok(p) => {
                let stop = chunk_start + p as u64 + 1;
                if !ctx.seek_to(input, out, start)? {
                    return Ok(false);
                }
                return copy_exact(ctx, input, out, stop - start);
            }
            Err(count) => skip -= count,
        }
        if chunk_start == start {
            // 行が足りない。何も出力しない。ファイル位置は GNU (BUFSIZ 単位で末尾から読み、
            // 最後に先頭の 1 ブロックを読んだ直後) と同じにする
            let _ = input.seek(SeekFrom::Start(start + len.min(BUFSIZ as u64)));
            return Ok(true);
        }
        end = chunk_start;
    }
}

/// 読み込んだブロック。`buf` は常に確保した大きさのまま (読み直すときにゼロで埋めない) にし、
/// 有効な長さを `len` で持つ。
struct Chunk {
    buf: Vec<u8>,
    len: usize,
    /// ブロック内の行末の数 (`-n -N` のみ)。
    lines: u64,
}

impl Chunk {
    fn data(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

/// 末尾の一定量を保持しながら入力を読むためのブロックの列。
struct Chunks {
    queue: VecDeque<Chunk>,
    /// 出力して空いたブロック (再利用する)。
    spare: Option<Vec<u8>>,
    /// 次に読む大きさ。`BUFSIZ` から倍々に `IN_BUF_SIZE` まで大きくする
    /// (小さい入力で大きなバッファを確保しない)。
    size: usize,
}

impl Chunks {
    fn new() -> Self {
        Chunks {
            queue: VecDeque::new(),
            spare: None,
            size: BUFSIZ,
        }
    }

    /// 次のブロックをいっぱいになるか入力の終わりまで読む。
    /// 戻り値は読んだブロック (空なら `None`)、入力の終わりに達したか、読み込みエラー。
    fn read(&mut self, input: &mut Input) -> (Option<Chunk>, bool, Option<io::Error>) {
        let mut buf = match self.spare.take() {
            Some(b) if b.len() >= self.size => b,
            _ => vec![0u8; self.size],
        };
        let want = self.size;
        let (len, error) = input.read_full(&mut buf[..want]);
        self.size = (self.size * 2).min(IN_BUF_SIZE);
        let eof = len < want;
        let chunk = if len > 0 {
            Some(Chunk { buf, len, lines: 0 })
        } else {
            self.spare = Some(buf);
            None
        };
        (chunk, eof, error)
    }

    /// 先頭のブロックを取り出して書き出す。
    fn write_front(&mut self, out: &mut Output) -> Result<u64, Fatal> {
        let chunk = self.queue.pop_front().expect("ブロックがある");
        out.write(chunk.data())?;
        let len = chunk.len as u64;
        self.spare = Some(chunk.buf);
        Ok(len)
    }
}

/// `-c -N` (パイプ等): 末尾 `n` バイトを保持しながら、それより前を出力する。
/// 戻り値は出力したバイト数と、読み込みエラー。
fn elide_bytes_stream(
    input: &mut Input,
    out: &mut Output,
    n: u64,
) -> Result<(u64, Option<io::Error>), Fatal> {
    if n == 0 {
        return copy_n(input, out, u64::MAX);
    }
    let mut chunks = Chunks::new();
    let mut buffered: u64 = 0;
    let mut written: u64 = 0;
    loop {
        let (chunk, eof, error) = chunks.read(input);
        if error.is_some() {
            return Ok((written, error));
        }
        if let Some(chunk) = chunk {
            buffered += chunk.len as u64;
            chunks.queue.push_back(chunk);
        }
        // 先頭のブロックを出しても n バイト以上残るなら出力する
        while let Some(front) = chunks.queue.front() {
            if buffered - (front.len as u64) < n {
                break;
            }
            let k = chunks.write_front(out)?;
            buffered -= k;
            written += k;
        }
        if eof {
            break;
        }
    }
    let mut rest = buffered.saturating_sub(n);
    for chunk in &chunks.queue {
        if rest == 0 {
            break;
        }
        let k = rest.min(chunk.len as u64) as usize;
        out.write(&chunk.data()[..k])?;
        rest -= k as u64;
        written += k as u64;
    }
    Ok((written, None))
}

/// `-n -N` (パイプ等): 末尾 `n` 行を保持しながら、それより前を出力する。
/// 戻り値は出力したバイト数と、読み込みエラー。
fn elide_lines_stream(
    input: &mut Input,
    out: &mut Output,
    n: u64,
    line_end: u8,
) -> Result<(u64, Option<io::Error>), Fatal> {
    if n == 0 {
        return copy_n(input, out, u64::MAX);
    }
    let mut chunks = Chunks::new();
    let mut total_lines: u64 = 0;
    let mut written: u64 = 0;
    loop {
        let (chunk, eof, error) = chunks.read(input);
        if error.is_some() {
            return Ok((written, error));
        }
        if let Some(mut chunk) = chunk {
            chunk.lines = bytes::count_byte(chunk.data(), line_end);
            total_lines += chunk.lines;
            chunks.queue.push_back(chunk);
        }
        // 先頭のブロックを出しても n 行より多く残るなら出力する
        while let Some(front) = chunks.queue.front() {
            if total_lines - front.lines <= n {
                break;
            }
            total_lines -= front.lines;
            written += chunks.write_front(out)?;
        }
        if eof {
            break;
        }
    }

    // 行末で終わらない最後の行も 1 行と数える
    if let Some(last) = chunks.queue.back_mut() {
        if last.data().last().is_some_and(|&b| b != line_end) {
            last.lines += 1;
            total_lines += 1;
        }
    }
    while let Some(front) = chunks.queue.front() {
        if total_lines - front.lines <= n {
            break;
        }
        total_lines -= front.lines;
        written += chunks.write_front(out)?;
    }
    if n < total_lines {
        if let Some(front) = chunks.queue.front() {
            // 先頭のブロックの最初の total_lines - n 行を出力する
            let data = front.data();
            let end = find_nth(data, line_end, total_lines - n).map_or(data.len(), |p| p + 1);
            out.write(&data[..end])?;
            written += end as u64;
        }
    }
    Ok((written, None))
}

/// `n` がこれ以下なら、[`find_nth`] は個数を数えずに 1 つずつ探す。
const FEW: u64 = 32;

/// `hay` で `n` 個目 (1 始まり) の `byte` の位置を返す。
/// 足りなければ `Err(含まれていた個数)`。`n` は 1 以上。
fn find_nth(hay: &[u8], byte: u8, n: u64) -> Result<usize, u64> {
    debug_assert!(n > 0);
    if n <= FEW {
        // 先頭の近くで見つかることが多いので、ブロック全体を数えるより速い
        let mut from = 0;
        for found in 0..n {
            match scan::find(byte, &hay[from..]) {
                Some(p) => from += p + 1,
                None => return Err(found),
            }
        }
        return Ok(from - 1);
    }
    let mut left = n;
    for (i, block) in hay.chunks(COUNT_BLOCK).enumerate() {
        let count = bytes::count_byte(block, byte);
        if count >= left {
            // ブロック (4 KiB) 内だけの走査なので単純なループで十分
            let pos = block
                .iter()
                .enumerate()
                .filter(|&(_, &b)| b == byte)
                .nth((left - 1) as usize)
                .expect("数えた個数の範囲内")
                .0;
            return Ok(i * COUNT_BLOCK + pos);
        }
        left -= count;
    }
    Err(n - left)
}

/// `hay` で末尾から `skip` 個を読み飛ばした次の `byte` の位置を返す。
/// 足りなければ `Err(含まれていた個数)`。
fn rfind_nth(hay: &[u8], byte: u8, skip: u64) -> Result<usize, u64> {
    let mut left = skip;
    let mut end = hay.len();
    while end > 0 {
        let start = end.saturating_sub(COUNT_BLOCK);
        let block = &hay[start..end];
        let count = bytes::count_byte(block, byte);
        if count > left {
            let pos = block
                .iter()
                .enumerate()
                .rev()
                .filter(|&(_, &b)| b == byte)
                .nth(left as usize)
                .expect("数えた個数の範囲内")
                .0;
            return Ok(start + pos);
        }
        left -= count;
        end = start;
    }
    Err(skip - left)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive_nth(hay: &[u8], b: u8, n: u64) -> Result<usize, u64> {
        let positions: Vec<usize> = (0..hay.len()).filter(|&i| hay[i] == b).collect();
        match positions.get((n - 1) as usize) {
            Some(&p) => Ok(p),
            None => Err(positions.len() as u64),
        }
    }

    fn naive_rnth(hay: &[u8], b: u8, skip: u64) -> Result<usize, u64> {
        let positions: Vec<usize> = (0..hay.len()).rev().filter(|&i| hay[i] == b).collect();
        match positions.get(skip as usize) {
            Some(&p) => Ok(p),
            None => Err(positions.len() as u64),
        }
    }

    #[test]
    fn find_nth_matches_naive() {
        let data: Vec<u8> = (0..COUNT_BLOCK * 3 + 100)
            .map(|i| if (i * 7919) % 13 == 0 { b'\n' } else { b'x' })
            .collect();
        let total = data.iter().filter(|&&b| b == b'\n').count() as u64;
        for len in [
            0,
            1,
            13,
            COUNT_BLOCK - 1,
            COUNT_BLOCK,
            COUNT_BLOCK + 1,
            data.len(),
        ] {
            let hay = &data[..len];
            for n in [1, 2, 10, 100, 315, 316, 317, total, total + 1, u64::MAX] {
                assert_eq!(
                    find_nth(hay, b'\n', n),
                    naive_nth(hay, b'\n', n),
                    "{len} {n}"
                );
            }
            for skip in [0, 1, 2, 99, 315, total - 1, total, u64::MAX] {
                assert_eq!(
                    rfind_nth(hay, b'\n', skip),
                    naive_rnth(hay, b'\n', skip),
                    "{len} {skip}"
                );
            }
        }
    }

    #[test]
    fn find_nth_nul() {
        assert_eq!(find_nth(b"a\0b\0", 0, 2), Ok(3));
        assert_eq!(find_nth(b"a\nb\n", 0, 1), Err(0));
        assert_eq!(rfind_nth(b"a\0b\0", 0, 1), Ok(1));
    }
}
