//! 割り込み (`EINTR`) を再試行する読み込み (gnulib の `safe_read`・`full_read`)。
//!
//! 1 回の読み込みの長さの上限 (gnulib の `SYS_BUFSIZE_MAX`) は、std の `read` が先に
//! 切り詰めるので扱わない。

use std::io::{self, Read};

/// `read` を 1 回行う。割り込み (`EINTR`) なら読み直す (gnulib の `safe_read`)。
/// `Ok(0)` は入力の終わり。
#[inline]
pub fn safe_read<R: Read + ?Sized>(r: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        match r.read(buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            res => return res,
        }
    }
}

/// `buf` がいっぱいになるか入力の終わりまで読む (gnulib の `full_read`)。割り込みは読み直す。
///
/// 戻り値は読んだバイト数と、途中で起きた誤り (あれば。それまでに読んだ分は `buf` にある)。
#[inline]
pub fn full_read<R: Read + ?Sized>(r: &mut R, buf: &mut [u8]) -> (usize, Option<io::Error>) {
    let mut filled = 0;
    while filled < buf.len() {
        match safe_read(r, &mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) => return (filled, Some(e)),
        }
    }
    (filled, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 決められた順に結果を返す読み手。
    struct Script(Vec<io::Result<Vec<u8>>>);

    impl Read for Script {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.0.is_empty() {
                return Ok(0);
            }
            match self.0.remove(0) {
                Ok(data) => {
                    let n = data.len().min(buf.len());
                    buf[..n].copy_from_slice(&data[..n]);
                    Ok(n)
                }
                Err(e) => Err(e),
            }
        }
    }

    fn intr() -> io::Result<Vec<u8>> {
        Err(io::ErrorKind::Interrupted.into())
    }

    #[test]
    fn safe_read_retries_interrupt() {
        let mut r = Script(vec![intr(), intr(), Ok(b"ab".to_vec())]);
        let mut buf = [0; 8];
        assert_eq!(safe_read(&mut r, &mut buf).unwrap(), 2);
        assert_eq!(&buf[..2], b"ab");
        assert_eq!(safe_read(&mut r, &mut buf).unwrap(), 0);
        let mut r = Script(vec![intr(), Err(io::ErrorKind::BrokenPipe.into())]);
        assert_eq!(
            safe_read(&mut r, &mut buf).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
    }

    #[test]
    fn full_read_fills() {
        let mut r = Script(vec![Ok(b"ab".to_vec()), intr(), Ok(b"cde".to_vec())]);
        let mut buf = [0; 4];
        let (n, e) = full_read(&mut r, &mut buf);
        assert_eq!((n, e.is_none()), (4, true));
        assert_eq!(&buf, b"abcd");
        // 入力の終わり
        let mut r = Script(vec![Ok(b"x".to_vec())]);
        let (n, e) = full_read(&mut r, &mut buf);
        assert_eq!((n, e.is_none()), (1, true));
        // 途中の誤りは読んだ分と一緒に返す
        let mut r = Script(vec![Ok(b"xy".to_vec()), Err(io::ErrorKind::Other.into())]);
        let (n, e) = full_read(&mut r, &mut buf);
        assert_eq!((n, e.map(|e| e.kind())), (2, Some(io::ErrorKind::Other)));
        // 空のバッファは読まない
        let mut r = Script(vec![Err(io::ErrorKind::Other.into())]);
        assert_eq!(full_read(&mut r, &mut []).0, 0);
    }
}
