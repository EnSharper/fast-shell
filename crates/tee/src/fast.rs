//! Linux でのカーネル内コピーによる高速化。
//!
//! - 書き込み先が 1 つだけなら `fsh_common::fastcopy` (`splice` / `copy_file_range` /
//!   `sendfile`) でコピーする。
//! - 標準入力と標準出力がともにパイプなら、入力の内容を `splice` で自分だけのパイプに移し、
//!   `tee(2)` で標準出力へ複製してから、同じ分をファイルへ書き込む。ファイルが 1 つなら `splice` で、
//!   2 つ以上なら `read` で読んでから `write` する。
//!
//! 自分だけのパイプに移すのは、入力のパイプを他のプロセスも読んでいる場合に、標準出力へ複製した
//! データをファイルへ書く前に読まれてしまい、標準出力とファイルの内容が食い違うのを防ぐため。`tee(2)` は、
//! 標準出力のパイプの空きを待った後に他の書き手が先に埋めた場合も 0 を返し、入力の終わりと
//! 区別できない。自分だけのパイプなら残りの量が分かっているので、その場合は繰り返せばよい。
//!
//! どちらも使えない場合やエラーの場合は [`Fast::Fallback`] を返し、呼び出し側の
//! read/write のループで残りを処理する (エラーは read/write で改めて発生させて報告する)。

use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::FileTypeExt;

use fsh_common::fastcopy::{self, Outcome};
use fsh_common::pipespin::PipeSpin;
use fsh_common::{pipegrow, IN_BUF_SIZE};

use crate::{Exit, Tee};

/// [`copy`] の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fast {
    /// 入力の終わりまで処理した (または書き込み先が無くなった)。
    Finished,
    /// 残りを read/write で処理する。
    Fallback,
}

/// 1 回の `splice` で入力から移す最大のバイト数 (実際にはパイプの容量まで)。
const MOVE_LEN: usize = 1 << 20;

/// パイプの相手を眠らずに短く待つための状態。速さが違うので相手ごとに持つ。
#[derive(Default)]
struct Spins {
    /// 入力のパイプの書き手。
    input: PipeSpin,
    /// 標準出力のパイプの読み手。
    stdout: PipeSpin,
}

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
    let Ok((held, held_in)) = pipe() else {
        return Ok(Fast::Fallback);
    };
    for pipe in [input, first] {
        pipegrow::grow(pipe, pipegrow::GROWN_PIPE_SIZE);
    }
    // splice が使えなかったファイルには以後 read/write で書く
    let mut splice_ok = true;
    let mut spins = Spins::default();
    let mut grown = false;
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
        // SAFETY: 有効な 2 つの記述子に対する splice。オフセットは使わない (NULL)。
        let splice = |flags| unsafe {
            libc::splice(
                input.as_raw_fd(),
                std::ptr::null_mut(),
                held_in.as_raw_fd(),
                std::ptr::null_mut(),
                MOVE_LEN,
                flags,
            )
        };
        let Some(n) = spins.input.run(MOVE_LEN, || false, splice) else {
            continue;
        };
        if n == 0 {
            // パイプ同士の splice が 0 を返すのは入力の終わりだけ
            return Ok(Fast::Finished);
        }
        if n < 0 {
            if io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return Ok(Fast::Fallback);
        }
        // 正の値は要求した長さ (1 MiB) 以下
        let n = n as usize;
        if let Some(fast) = distribute(tee, &held, n, buf, &mut splice_ok, &mut spins.stdout)? {
            return Ok(fast);
        }
        // 小さい入力では広げない
        if !grown && n >= pipegrow::DEFAULT_PIPE_SIZE {
            pipegrow::grow(&held, pipegrow::GROWN_PIPE_SIZE);
            grown = true;
        }
    }
}

/// 自分だけのパイプ `held` にある `len` バイトをすべての出力先に書く。
///
/// 続けられるなら `None` を返す。標準出力に `tee(2)` で複製できなければ、`held` の残りを read/write で
/// 書いてから [`Fast::Fallback`] を返し、`held` を読めなければ、報告して [`Fast::Finished`] を返す。
fn distribute(
    tee: &mut Tee,
    held: &File,
    len: usize,
    buf: &mut Vec<u8>,
    splice_ok: &mut bool,
    spin: &mut PipeSpin,
) -> Result<Option<Fast>, Exit> {
    let mut remaining = len;
    while remaining > 0 {
        let n = match tee.outputs[0].file.as_ref() {
            Some(stdout) => {
                let (held, stdout) = (held.as_raw_fd(), stdout.as_raw_fd());
                // SAFETY: 有効な 2 つの記述子に対する tee。ポインタは渡さない。
                let call = |flags| unsafe { libc::tee(held, stdout, remaining, flags) };
                match spin.run(remaining, || false, call) {
                    Some(n) => n,
                    None => continue,
                }
            }
            // 残りはファイルだけに書く
            None => remaining as isize,
        };
        if n == 0 {
            // 空きを待った後に、他の書き手が先に埋めた。`held` にはデータが残っているので、もう一度待つ
            continue;
        }
        if n < 0 {
            let e = io::Error::last_os_error();
            match e.raw_os_error() {
                Some(libc::EINTR) => {}
                Some(libc::EPIPE) => tee.fail_output(0, &e)?,
                _ => {
                    let written = write_held(tee, held, remaining, 0, buf)?;
                    return Ok(Some(if written {
                        Fast::Fallback
                    } else {
                        Fast::Finished
                    }));
                }
            }
            continue;
        }
        // 正の値は要求した長さ以下
        let copied = n as usize;
        remaining -= copied;
        let mut rest = copied;
        if *splice_ok {
            let mut files = (1..tee.outputs.len()).filter(|&i| tee.outputs[i].file.is_some());
            if let (Some(i), None) = (files.next(), files.next()) {
                let file = tee.outputs[i].file.as_ref().expect("active output");
                rest -= splice_exact(held, file, rest, splice_ok);
            }
        }
        if !write_held(tee, held, rest, 1, buf)? {
            return Ok(Some(Fast::Finished));
        }
    }
    Ok(None)
}

/// `held` から `len` バイトを読み、`from` 番目以降の出力先に書く。読めなければ、報告して偽を返す
/// (`held` に中身が残っているので、コピーを続けてはいけない)。
fn write_held(
    tee: &mut Tee,
    held: &File,
    len: usize,
    from: usize,
    buf: &mut Vec<u8>,
) -> Result<bool, Exit> {
    if len > 0 && buf.len() < IN_BUF_SIZE {
        buf.resize(IN_BUF_SIZE, 0);
    }
    let mut remaining = len;
    while remaining > 0 {
        let len = remaining.min(buf.len());
        let mut held = held;
        match held.read(&mut buf[..len]) {
            Ok(n) if n > 0 => {
                tee.write_outputs(from, &buf[..n])?;
                remaining -= n;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            // `len` バイトは入っているので、ページの確認に失敗した場合など、まれにしか起きない
            r => {
                tee.read_error(&r.err().unwrap_or(io::ErrorKind::UnexpectedEof.into()));
                return Ok(false);
            }
        }
    }
    Ok(true)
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
        Outcome::ReadFailed(e) => {
            tee.read_error(&io::Error::from_raw_os_error(e));
            Ok(Fast::Finished)
        }
        Outcome::WriteFailed(e) => {
            tee.fail_output(i, &io::Error::from_raw_os_error(e))?;
            Ok(Fast::Finished)
        }
    }
}

/// パイプ `input` から `len` バイトを `output` へ splice で移す。移したバイト数を返す。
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

/// パイプを作り、(読み取り側, 書き込み側) を返す。
fn pipe() -> io::Result<(File, File)> {
    let mut fds = [0; 2];
    // SAFETY: 長さ 2 の配列を渡す。
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: pipe2 が返した有効な記述子で、他に所有者はいない。
    Ok(unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) })
}

fn is_fifo(file: &File) -> bool {
    file.metadata().is_ok_and(|m| m.file_type().is_fifo())
}
