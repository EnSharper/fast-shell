//! Linux でのカーネル内コピーによる高速化。
//!
//! - 書き込み先が 1 つだけなら `fsh_common::fastcopy` (`splice` / `copy_file_range` /
//!   `sendfile`) でコピーする。
//! - 標準入力と標準出力がともにパイプなら、`tee(2)` で入力のパイプの内容を消費せずに
//!   標準出力へ複製し、続けて同じ分をファイルへ書き込む。ファイルが 1 つなら `splice` で、
//!   2 つ以上なら `read` で読んでから `write` する。
//!
//! どちらも使えない場合やエラーの場合は [`Fast::Fallback`] を返し、呼び出し側の
//! read/write のループで残りを処理する (エラーは read/write で改めて発生させて報告する)。

use std::fs::File;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileTypeExt;

use fsh_common::fastcopy::{self, Outcome};
use fsh_common::IN_BUF_SIZE;

use crate::{Exit, Tee};

/// [`copy`] の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fast {
    /// 入力の終わりまで処理した (または書き込み先が無くなった)。
    Finished,
    /// 残りを read/write で処理する。
    Fallback,
}

/// パイプの容量 (1 MiB。非特権ユーザーの既定の上限)。
const PIPE_SIZE: libc::c_int = 1 << 20;

/// 入力を可能な範囲でカーネル内でコピーする。
pub fn copy(
    tee: &mut Tee,
    input: &File,
    pipe_check: bool,
    buf: &mut Vec<u8>,
) -> Result<Fast, Exit> {
    // 標準出力の取得 (Windows だけで失敗しうる) とすべてのファイルの open に失敗した場合は出力先が無い
    let Some(first) = tee.outputs.first() else {
        return Ok(Fast::Fallback);
    };
    let Some(first) = first.file.as_ref().filter(|f| is_fifo(f)) else {
        return single(tee, input, pipe_check);
    };
    if !is_fifo(input) {
        return single(tee, input, pipe_check);
    }
    grow_pipe(input);
    grow_pipe(first);
    // splice が使えなかったファイルには以後 read/write で書く
    let mut splice_ok = true;
    loop {
        if tee.active <= 1 {
            return single(tee, input, pipe_check);
        }
        if tee.outputs[0].file.is_none() {
            return Ok(Fast::Fallback);
        }
        if pipe_check && !tee.poll_input(input)? {
            continue;
        }
        let Some(stdout) = tee.outputs[0].file.as_ref() else {
            continue;
        };
        // SAFETY: 有効な 2 つの記述子に対する tee。ポインタは渡さない。
        let n = unsafe { libc::tee(input.as_raw_fd(), stdout.as_raw_fd(), PIPE_SIZE as usize, 0) };
        if n == 0 {
            return Ok(Fast::Finished);
        }
        if n < 0 {
            let e = io::Error::last_os_error();
            match e.raw_os_error() {
                Some(libc::EINTR) => continue,
                // 入力はまだ消費していないので、残りの出力先には次の周回以降で書く
                Some(libc::EPIPE) => {
                    tee.fail_output(0, &e)?;
                    continue;
                }
                _ => return Ok(Fast::Fallback),
            }
        }
        // 正の値は要求した長さ (1 MiB) 以下
        let mut remaining = n as usize;
        if splice_ok {
            let mut files = (1..tee.outputs.len()).filter(|&i| tee.outputs[i].file.is_some());
            if let (Some(i), None) = (files.next(), files.next()) {
                let file = tee.outputs[i].file.as_ref().expect("active output");
                remaining -= splice_exact(input, file, remaining, &mut splice_ok);
            }
        }
        // 残りは読んでから書く
        if remaining > 0 && buf.len() < IN_BUF_SIZE {
            buf.resize(IN_BUF_SIZE, 0);
        }
        while remaining > 0 {
            let len = remaining.min(buf.len());
            let k = match (&*input).read(&mut buf[..len]) {
                Ok(0) => return Ok(Fast::Finished),
                Ok(k) => k,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    tee.read_error(&e);
                    return Ok(Fast::Finished);
                }
            };
            tee.write_outputs(1, &buf[..k])?;
            remaining -= k;
        }
    }
}

/// 書き込み先が 1 つなら `fastcopy` でコピーする。
fn single(tee: &mut Tee, input: &File, pipe_check: bool) -> Result<Fast, Exit> {
    if tee.active != 1 {
        return Ok(Fast::Fallback);
    }
    let i = tee.first_active().expect("one active output");
    // 入力を待つ間に出力先のパイプが壊れたことを検出する必要がある場合は使わない
    if pipe_check && tee.outputs[i].pollable {
        return Ok(Fast::Fallback);
    }
    let output = tee.outputs[i].file.as_ref().expect("active output");
    match fastcopy::copy(input, output) {
        Outcome::Done => Ok(Fast::Finished),
        Outcome::Fallback => Ok(Fast::Fallback),
        Outcome::BrokenPipe => {
            tee.fail_output(i, &io::Error::from_raw_os_error(libc::EPIPE))?;
            Ok(Fast::Finished)
        }
    }
}

/// 入力のパイプから `len` バイトを `output` へ splice で移す。移したバイト数を返す。
/// 失敗したら `splice_ok` を偽にする (残りは呼び出し側が read/write で処理する)。
fn splice_exact(input: &File, output: &File, len: usize, splice_ok: &mut bool) -> usize {
    let mut moved = 0;
    while moved < len {
        // SAFETY: 有効な 2 つの記述子に対する splice。オフセットは使わない (NULL)。
        let r = unsafe {
            libc::splice(
                input.as_raw_fd(),
                std::ptr::null_mut(),
                output.as_raw_fd(),
                std::ptr::null_mut(),
                len - moved,
                0,
            )
        };
        if r > 0 {
            // 正の値は要求した長さ以下
            moved += r as usize;
            continue;
        }
        if r < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        *splice_ok = false;
        break;
    }
    moved
}

fn is_fifo(file: &File) -> bool {
    file.metadata().is_ok_and(|m| m.file_type().is_fifo())
}

/// パイプの容量を [`PIPE_SIZE`] まで広げる (失敗しても速度が変わるだけなので無視する)。
fn grow_pipe(pipe: &File) {
    let fd = pipe.as_raw_fd();
    // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
    unsafe {
        let current = libc::fcntl(fd, libc::F_GETPIPE_SZ);
        if (0..PIPE_SIZE).contains(&current) {
            libc::fcntl(fd, libc::F_SETPIPE_SZ, PIPE_SIZE);
        }
    }
}
