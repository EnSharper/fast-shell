//! カーネル内でのデータ転送 (Linux の `copy_file_range` / `splice` / `sendfile`)。
//!
//! ユーザー空間のバッファを経由せずに入力から出力へコピーする。
//! 使えない組み合わせやエラーの場合は [`Outcome::Fallback`] を返すので、
//! 呼び出し側は通常の read/write で残りを処理する。エラーを read/write で
//! 改めて発生させることで、読み込みと書き込みのどちらのエラーかを正しく報告できる。
//!
//! Linux 以外では常に [`Outcome::Fallback`] を返す。
//!
//! [`copy_limited`] は転送するバイト数に上限を付けた版 (`head -c N` 等)。

use std::fs::File;

/// [`copy`] / [`copy_limited`] の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// 入力の終わりまで (または [`copy_limited`] の上限まで) コピーした。
    Done,
    /// カーネル内でのコピーができない (またはエラーになった)。
    /// それまでに転送した分のファイル位置は進んでいるので、続きを read/write で処理する。
    Fallback,
    /// 出力先のパイプの読み手が終了した (EPIPE)。
    BrokenPipe,
}

/// `input` の現在位置から終わりまでを `output` にコピーする。
///
/// 両方が通常ファイルなら `copy_file_range`、どちらかがパイプなら `splice`、
/// 入力が通常ファイルならそれ以外の出力 (`/dev/null`、ソケット等) に `sendfile` を使う。
/// `splice` を使うときは、両端のパイプの容量を 1 MiB まで広げる。
#[cfg(target_os = "linux")]
pub fn copy(input: &File, output: &File) -> Outcome {
    transfer(input, output, u64::MAX).0
}

/// `input` の現在位置から最大 `limit` バイトを `output` にコピーする。
///
/// 方式の選び方は [`copy`] と同じ。戻り値は結果と転送したバイト数。
/// 入力から読み進めるのは転送した分だけなので、パイプから読む場合も
/// `limit` を超えて消費することはない。
///
/// - [`Outcome::Done`] … `limit` バイトを転送したか、入力の終わりに達した。ただし最初の
///   呼び出しで 0 バイトだった場合は、空のファイルとは限らない (procfs 等) ため、確認のため
///   `Fallback` を返す。
/// - [`Outcome::Fallback`] … カーネル内でコピーできない。転送済みの分を除いた残り
///   (`limit - 転送したバイト数`) を read/write で処理すること。
/// - [`Outcome::BrokenPipe`] … 出力先のパイプの読み手が終了した。
///
/// `limit` が 0 なら何もせず `(Done, 0)` を返す。
#[cfg(target_os = "linux")]
pub fn copy_limited(input: &File, output: &File, limit: u64) -> (Outcome, u64) {
    transfer(input, output, limit)
}

/// [`copy`] / [`copy_limited`] の本体。
#[cfg(target_os = "linux")]
fn transfer(input: &File, output: &File, limit: u64) -> (Outcome, u64) {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::FileTypeExt;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Method {
        CopyFileRange,
        Splice,
        Sendfile,
    }

    if limit == 0 {
        return (Outcome::Done, 0);
    }
    let (Ok(in_meta), Ok(out_meta)) = (input.metadata(), output.metadata()) else {
        return (Outcome::Fallback, 0);
    };
    let (in_type, out_type) = (in_meta.file_type(), out_meta.file_type());
    let method = if in_type.is_file() && out_type.is_file() {
        Method::CopyFileRange
    } else if in_type.is_fifo() || out_type.is_fifo() {
        Method::Splice
    } else if in_type.is_file() {
        Method::Sendfile
    } else {
        return (Outcome::Fallback, 0);
    };

    // パイプの既定の容量 (64 KiB) で足りる量なら広げない (fcntl の呼び出しを省く)
    if method == Method::Splice && limit > DEFAULT_PIPE_SIZE {
        // パイプの容量 (既定 64 KiB) が 1 回の splice で転送できる量の上限になるため、
        // 拡張して呼び出し回数を減らす
        for (file, is_fifo) in [(input, in_type.is_fifo()), (output, out_type.is_fifo())] {
            if is_fifo {
                grow_pipe(file);
            }
        }
    }
    // 1 回の呼び出しで転送する最大のバイト数 (32bit でも ssize_t に収まる)
    const CHUNK: usize = 1 << 30;
    let (fd_in, fd_out) = (input.as_raw_fd(), output.as_raw_fd());
    let mut copied: u64 = 0;
    loop {
        let remaining = limit - copied;
        if remaining == 0 {
            return (Outcome::Done, copied);
        }
        let len = usize::try_from(remaining).map_or(CHUNK, |r| r.min(CHUNK));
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
            // 正の値は len 以下 (32bit でも isize に収まる) なので u64 にそのまま変換できる
            n if n > 0 => copied += n as u64,
            // 最初の呼び出しで 0 なら空のファイルとは限らない (procfs 等は 0 を返す) ため
            // read/write で確かめる (GNU cat と同じ)
            0 => {
                let outcome = if copied > 0 {
                    Outcome::Done
                } else {
                    Outcome::Fallback
                };
                return (outcome, copied);
            }
            _ => match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EINTR) => {}
                Some(libc::EPIPE) => return (Outcome::BrokenPipe, copied),
                _ => return (Outcome::Fallback, copied),
            },
        }
    }
}

/// パイプの容量を [`PIPE_SIZE`] まで広げる (既に大きければ何もしない)。
///
/// 上限 (`/proc/sys/fs/pipe-max-size`) やユーザーごとの制限を超える場合は
/// 失敗するが、速度が変わるだけなので無視する。
#[cfg(target_os = "linux")]
fn grow_pipe(pipe: &File) {
    use std::os::fd::AsRawFd;
    let fd = pipe.as_raw_fd();
    // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
    unsafe {
        let current = libc::fcntl(fd, libc::F_GETPIPE_SZ);
        if (0..PIPE_SIZE).contains(&current) {
            libc::fcntl(fd, libc::F_SETPIPE_SZ, PIPE_SIZE);
        }
    }
}

/// splice で使うパイプの容量 (1 MiB。非特権ユーザーの既定の上限)。
#[cfg(target_os = "linux")]
const PIPE_SIZE: libc::c_int = 1 << 20;

/// Linux のパイプの既定の容量 (64 KiB)。
#[cfg(target_os = "linux")]
const DEFAULT_PIPE_SIZE: u64 = 64 * 1024;

/// Linux 以外ではカーネル内コピーを使わない。
#[cfg(not(target_os = "linux"))]
pub fn copy(_input: &File, _output: &File) -> Outcome {
    Outcome::Fallback
}

/// Linux 以外ではカーネル内コピーを使わない (`limit` が 0 なら `(Done, 0)`)。
#[cfg(not(target_os = "linux"))]
pub fn copy_limited(_input: &File, _output: &File, limit: u64) -> (Outcome, u64) {
    if limit == 0 {
        (Outcome::Done, 0)
    } else {
        (Outcome::Fallback, 0)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::io::{Read, Seek, SeekFrom, Write};

    fn temp_file(name: &str, data: &[u8]) -> File {
        let path = std::env::temp_dir().join(format!("fsh-fastcopy-{}-{name}", std::process::id()));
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
    fn file_to_file_from_current_offset() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let mut input = temp_file("in", &data);
        input.seek(SeekFrom::Start(10)).unwrap();
        let mut output = temp_file("out", b"");
        assert_eq!(copy(&input, &output), Outcome::Done);
        output.seek(SeekFrom::Start(0)).unwrap();
        let mut got = Vec::new();
        output.read_to_end(&mut got).unwrap();
        assert_eq!(got, &data[10..]);
    }

    /// パイプを作り (読み取り側, 書き込み側) を返す。
    fn pipe() -> (File, File) {
        use std::os::fd::FromRawFd;
        let mut fds = [0; 2];
        // SAFETY: 長さ 2 の配列を渡す。成功すれば 2 つの記述子の所有権を得る。
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        // SAFETY: pipe が返した有効な記述子で、他に所有者はいない。
        unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) }
    }

    #[test]
    fn file_to_pipe_and_pipe_to_file_with_splice() {
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 253) as u8).collect();
        let input = temp_file("splice-in", &data);
        let (mut rd, wr) = pipe();
        let reader = std::thread::spawn(move || {
            let mut got = Vec::new();
            rd.read_to_end(&mut got).unwrap();
            got
        });
        assert_eq!(copy(&input, &wr), Outcome::Done);
        drop(wr);
        assert_eq!(reader.join().unwrap(), data);

        let (rd, mut wr) = pipe();
        let writer = std::thread::spawn({
            let data = data.clone();
            move || wr.write_all(&data).unwrap()
        });
        let mut output = temp_file("splice-out", b"");
        assert_eq!(copy(&rd, &output), Outcome::Done);
        writer.join().unwrap();
        output.seek(SeekFrom::Start(0)).unwrap();
        let mut got = Vec::new();
        output.read_to_end(&mut got).unwrap();
        assert_eq!(got, data);
    }

    #[test]
    fn closed_pipe_is_broken_pipe() {
        let input = temp_file("epipe-in", &[b'x'; 100_000]);
        let (rd, wr) = pipe();
        drop(rd);
        assert_eq!(copy(&input, &wr), Outcome::BrokenPipe);
    }

    #[test]
    fn file_to_dev_null_with_sendfile() {
        let mut input = temp_file("sendfile-in", &[b'y'; 100_000]);
        let null = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/null")
            .unwrap();
        assert_eq!(copy(&input, &null), Outcome::Done);
        assert_eq!(input.stream_position().unwrap(), 100_000);
    }

    #[test]
    fn append_mode_output_falls_back_without_consuming_input() {
        let mut input = temp_file("append-in", b"hello");
        let path =
            std::env::temp_dir().join(format!("fsh-fastcopy-{}-append-out", std::process::id()));
        std::fs::write(&path, b"").unwrap();
        let output = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        let _ = std::fs::remove_file(&path);
        // copy_file_range は O_APPEND の出力先を受け付けない (EBADF)
        assert_eq!(copy(&input, &output), Outcome::Fallback);
        assert_eq!(input.stream_position().unwrap(), 0);
    }

    #[test]
    fn empty_input_falls_back() {
        let input = temp_file("empty-in", b"");
        let output = temp_file("empty-out", b"");
        assert_eq!(copy(&input, &output), Outcome::Fallback);
    }

    fn read_all(f: &mut File) -> Vec<u8> {
        f.seek(SeekFrom::Start(0)).unwrap();
        let mut got = Vec::new();
        f.read_to_end(&mut got).unwrap();
        got
    }

    #[test]
    fn limited_file_to_file_stops_at_limit() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let mut input = temp_file("lim-in", &data);
        input.seek(SeekFrom::Start(5)).unwrap();
        let mut output = temp_file("lim-out", b"");
        assert_eq!(
            copy_limited(&input, &output, 12_345),
            (Outcome::Done, 12_345)
        );
        assert_eq!(input.stream_position().unwrap(), 5 + 12_345);
        assert_eq!(read_all(&mut output), &data[5..5 + 12_345]);
    }

    #[test]
    fn limited_beyond_eof_and_zero() {
        let data = [b'z'; 1000];
        let mut input = temp_file("lim-eof-in", &data);
        let mut output = temp_file("lim-eof-out", b"");
        assert_eq!(
            copy_limited(&input, &output, u64::MAX),
            (Outcome::Done, 1000)
        );
        assert_eq!(read_all(&mut output), data);
        assert_eq!(input.stream_position().unwrap(), 1000);
        // 上限 0 は何もしない
        input.seek(SeekFrom::Start(0)).unwrap();
        assert_eq!(copy_limited(&input, &output, 0), (Outcome::Done, 0));
        assert_eq!(input.stream_position().unwrap(), 0);
        // 空の入力は確かめるため Fallback
        let empty = temp_file("lim-empty", b"");
        assert_eq!(copy_limited(&empty, &output, 10), (Outcome::Fallback, 0));
    }

    #[test]
    fn limited_pipe_input_does_not_overconsume() {
        let (mut rd, mut wr) = pipe();
        wr.write_all(b"0123456789abcdef").unwrap();
        drop(wr);
        let mut output = temp_file("lim-pipe-out", b"");
        assert_eq!(copy_limited(&rd, &output, 10), (Outcome::Done, 10));
        assert_eq!(read_all(&mut output), b"0123456789");
        let mut rest = Vec::new();
        rd.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, b"abcdef");
    }

    #[test]
    fn limited_file_to_pipe_large() {
        let data: Vec<u8> = (0..500_000u32).map(|i| (i % 241) as u8).collect();
        let input = temp_file("lim-splice-in", &data);
        let (mut rd, wr) = pipe();
        let reader = std::thread::spawn(move || {
            let mut got = Vec::new();
            rd.read_to_end(&mut got).unwrap();
            got
        });
        assert_eq!(copy_limited(&input, &wr, 300_001), (Outcome::Done, 300_001));
        drop(wr);
        assert_eq!(reader.join().unwrap(), &data[..300_001]);
    }
}
