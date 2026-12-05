//! 上限付きのカーネル内コピー (Linux の `copy_file_range` / `splice` / `sendfile`)。
//!
//! `fsh_common::fastcopy::copy` と同じ方式だが、tail では「末尾から N バイト」のように
//! コピーする量に上限があり、追従のためにコピーしたバイト数も必要なため、
//! 上限とコピー量を扱えるようにしている。
//!
//! 使えない組み合わせやエラーの場合は [`Outcome::Fallback`] を返すので、
//! 呼び出し側は残りを read/write で処理する (エラーは read/write で改めて発生させ、
//! 読み込みと書き込みのどちらのエラーかを正しく報告する)。Linux 以外では常に
//! [`Outcome::Fallback`] を返す。

use std::fs::File;

/// [`copy`] の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(target_os = "linux"),
    expect(
        dead_code,
        reason = "Linux 以外ではカーネル内コピーを使わず、Fallback しか返さない"
    )
)]
pub enum Outcome {
    /// 上限まで、または入力の終わりまでコピーした。
    Done,
    /// カーネル内でのコピーができない (またはエラーになった)。続きを read/write で処理する。
    Fallback,
    /// 出力先のパイプの読み手が終了した (EPIPE)。
    BrokenPipe,
}

/// `input` の現在位置から最大 `limit` バイト (`u64::MAX` なら終わりまで) を `output` にコピーする。
///
/// 戻り値は (コピーしたバイト数, 結果)。コピーした分だけ入力のファイル位置は進む。
#[cfg(target_os = "linux")]
pub fn copy(input: &File, output: &File, limit: u64) -> (u64, Outcome) {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::FileTypeExt;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Method {
        CopyFileRange,
        Splice,
        Sendfile,
    }

    if limit == 0 {
        return (0, Outcome::Done);
    }
    let (Ok(in_meta), Ok(out_meta)) = (input.metadata(), output.metadata()) else {
        return (0, Outcome::Fallback);
    };
    let (in_type, out_type) = (in_meta.file_type(), out_meta.file_type());
    let method = if in_type.is_file() && out_type.is_file() {
        Method::CopyFileRange
    } else if in_type.is_fifo() || out_type.is_fifo() {
        Method::Splice
    } else if in_type.is_file() {
        Method::Sendfile
    } else {
        return (0, Outcome::Fallback);
    };
    if method == Method::Splice {
        for (file, is_fifo) in [(input, in_type.is_fifo()), (output, out_type.is_fifo())] {
            if is_fifo {
                crate::sys::grow_pipe(file);
            }
        }
    }

    // 1 回の呼び出しで転送する最大のバイト数 (32bit でも ssize_t に収まる)
    const CHUNK: u64 = 1 << 30;
    let (fd_in, fd_out) = (input.as_raw_fd(), output.as_raw_fd());
    let mut copied: u64 = 0;
    while copied < limit {
        let len = (limit - copied).min(CHUNK) as usize;
        // SAFETY: 2 つの記述子は呼び出し中に有効で、オフセットに NULL を渡すので
        // ユーザー空間のメモリには触れない。
        let n = unsafe {
            match method {
                Method::CopyFileRange => libc::copy_file_range(
                    fd_in,
                    std::ptr::null_mut(),
                    fd_out,
                    std::ptr::null_mut(),
                    len,
                    0,
                ),
                Method::Splice => libc::splice(
                    fd_in,
                    std::ptr::null_mut(),
                    fd_out,
                    std::ptr::null_mut(),
                    len,
                    0,
                ),
                Method::Sendfile => libc::sendfile(fd_out, fd_in, std::ptr::null_mut(), len),
            }
        };
        match n {
            n if n > 0 => copied += n as u64,
            // 最初の呼び出しで 0 なら空のファイルとは限らない (procfs 等は 0 を返す) ため
            // read/write で確かめる
            0 => {
                let outcome = if copied > 0 {
                    Outcome::Done
                } else {
                    Outcome::Fallback
                };
                return (copied, outcome);
            }
            _ => match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EINTR) => {}
                Some(libc::EPIPE) => return (copied, Outcome::BrokenPipe),
                _ => return (copied, Outcome::Fallback),
            },
        }
    }
    (copied, Outcome::Done)
}

/// Linux 以外ではカーネル内コピーを使わない。
#[cfg(not(target_os = "linux"))]
pub fn copy(_input: &File, _output: &File, _limit: u64) -> (u64, Outcome) {
    (0, Outcome::Fallback)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::io::{Read, Seek, SeekFrom, Write};

    fn temp_file(name: &str, data: &[u8]) -> File {
        let path =
            std::env::temp_dir().join(format!("fsh-tail-kcopy-{}-{name}", std::process::id()));
        let mut f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        let _ = std::fs::remove_file(&path);
        f.write_all(data).unwrap();
        f.seek(SeekFrom::Start(0)).unwrap();
        f
    }

    #[test]
    fn bounded_copy_between_files() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let mut input = temp_file("in", &data);
        input.seek(SeekFrom::Start(10)).unwrap();
        let mut output = temp_file("out", b"");
        assert_eq!(copy(&input, &output, 1000), (1000, Outcome::Done));
        assert_eq!(input.stream_position().unwrap(), 1010);
        assert_eq!(copy(&input, &output, u64::MAX), (98_990, Outcome::Done));
        output.seek(SeekFrom::Start(0)).unwrap();
        let mut got = Vec::new();
        output.read_to_end(&mut got).unwrap();
        assert_eq!(got, &data[10..]);
    }

    #[test]
    fn zero_limit_and_empty_input() {
        let input = temp_file("empty-in", b"");
        let output = temp_file("empty-out", b"");
        assert_eq!(copy(&input, &output, 0), (0, Outcome::Done));
        assert_eq!(copy(&input, &output, 10), (0, Outcome::Fallback));
    }
}
