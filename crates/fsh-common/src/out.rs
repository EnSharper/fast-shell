//! 標準出力のバッファ ([`Out`] と、書き込みエラーを溜めておく [`StickyOut`])、
//! 行ごとに書き出す標準出力 ([`LineOut`])。
//!
//! [`OUT_BUF_SIZE`] のバッファに溜めて書き出す。`BufWriter` と同じ役割だが、
//! 1 バイトの追加 ([`Out::push`]) やバッファより大きいデータの直接の書き込みを分岐の少ない
//! 形で行う。短いデータ ([`Out::write_range`]・[`Out::spaces`]) は長さによらず 32 バイト単位で
//! コピーし (余分にコピーした部分は次の書き込みで上書きする)、`memcpy` の呼び出しを避ける。
//! エラーメッセージを表示する前には溜めた出力を書き出す ([`Out::report_error`]。GNU の
//! `error()` が `stdout` を `fflush` するのと同じ順序にする)。
//!
//! バッファは確保時にゼロ埋めしない (起動のたびに 64KiB を書き込むのを避ける)。未初期化の
//! 部分は読まない ([`Out`] の `buf` の不変条件を参照)。
//!
//! [`Out`] の書き込みは毎回 `io::Result` を返す。GNU の `putchar` のように結果を確かめずに
//! 書く処理 (fmt) には、最初の書き込みエラーを溜めておき、後で [`StickyOut::failed`] と
//! [`StickyOut::finish`] で返す [`StickyOut`] を使う。

use std::fs::File;
use std::io::{self, Write};
use std::mem::MaybeUninit;

use crate::{OutFile, OUT_BUF_SIZE};

/// GNU (glibc) の stdout のバッファの大きさ (`st_blksize`。glibc の `_IO_file_doallocate`)。
///
/// `file` の `st_blksize` が 0 か大きすぎる (gnulib の `ST_BLKSIZE` の上限 `SIZE_MAX / 8 + 1` を
/// 超える) なら 512。Windows では 4096 (UCRT の stdio の `_INTERNAL_BUFSIZ`)。GNU が書き込みの
/// エラーを報告する時点 (バッファがあふれたとき) を再現するのに使う (head・tac・cut)。
pub fn stdio_block_size(file: &File) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match file.metadata() {
            Ok(m) if m.blksize() > 0 && m.blksize() <= (usize::MAX / 8 + 1) as u64 => m.blksize(),
            _ => 512,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        4096
    }
}

/// 短いデータとみなす長さ (この単位でコピーする)。
const SMALL: usize = 32;

/// 初期化済みのバイト列を、未初期化かもしれないバイト列として見る (`Out` のバッファへの
/// コピー元にする)。
#[inline(always)]
fn as_uninit(data: &[u8]) -> &[MaybeUninit<u8>] {
    // SAFETY: `MaybeUninit<u8>` は `u8` とレイアウト (大きさ・整列) が同じで、初期化済みの
    // バイトは `MaybeUninit<u8>` としても有効。共有参照なので、この参照を通して未初期化の
    // 値を書き込むことはできない。ポインタと長さは `data` のものをそのまま使う。
    unsafe { std::slice::from_raw_parts(data.as_ptr().cast::<MaybeUninit<u8>>(), data.len()) }
}

/// 標準出力。
pub struct Out {
    /// エラーメッセージに付けるプログラム名。
    prog: &'static str,
    file: OutFile,
    /// 出力のバッファ。`OUT_BUF_SIZE` の後ろに、余分にコピーする分の余白を持つ。
    ///
    /// 確保時に初期化しない。不変条件: `buf[..len]` は初期化済み (`len` を進める前に、
    /// 進める範囲を必ず書き込む)。`buf[len..]` は未初期化かもしれないので読まない。
    buf: Box<[MaybeUninit<u8>]>,
    /// `buf` に溜めているバイト数 (`OUT_BUF_SIZE` 以下)。`buf` の不変条件に関わるので、
    /// 書き込んだ範囲を超えて進めない。
    len: usize,
    /// エラーメッセージの表示前の書き出しで起きたエラー (次の書き込みで返す)。
    deferred: Option<io::Error>,
}

impl std::fmt::Debug for Out {
    /// バッファの中身は表示しない。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Out")
            .field("prog", &self.prog)
            .field("file", &self.file)
            .field("len", &self.len)
            .field("deferred", &self.deferred)
            .finish_non_exhaustive()
    }
}

impl Out {
    /// `file` (通常は [`crate::stdout_file`]) に書き出す `Out` を作る。`prog` は
    /// [`Out::report_error`] でエラーメッセージに付けるプログラム名。
    pub fn new(prog: &'static str, file: impl Into<OutFile>) -> Self {
        Out {
            prog,
            file: file.into(),
            buf: Box::new_uninit_slice(OUT_BUF_SIZE + SMALL),
            len: 0,
            deferred: None,
        }
    }

    /// `data` を書く。
    #[inline]
    pub fn write(&mut self, data: &[u8]) -> io::Result<()> {
        if data.len() <= OUT_BUF_SIZE - self.len {
            self.buf[self.len..self.len + data.len()].copy_from_slice(as_uninit(data));
            self.len += data.len();
            Ok(())
        } else {
            self.write_slow(data)
        }
    }

    /// `src[start..end]` を書く。短ければ `src` の `end` より後ろも 32 バイト単位で
    /// コピーする (書いたことにはならない)。
    ///
    /// # Panics
    ///
    /// `start > end` か `end > src.len()` の場合。
    #[inline(always)]
    pub fn write_range(&mut self, src: &[u8], start: usize, end: usize) -> io::Result<()> {
        let n = end - start;
        if n <= SMALL && src.len() - start >= SMALL && n <= OUT_BUF_SIZE - self.len {
            self.buf[self.len..self.len + SMALL]
                .copy_from_slice(as_uninit(&src[start..start + SMALL]));
            self.len += n;
            return Ok(());
        }
        self.write(&src[start..end])
    }

    /// `src[start..end]` に続けて 1 バイト `b` を書く ([`Out::write_range`] と [`Out::push`] を
    /// 続けて呼ぶのと同じ)。短い行に区切りを付けて書く場合に、空きの確認を 1 回にする。
    ///
    /// # Panics
    ///
    /// [`Out::write_range`] と同じ。
    #[inline(always)]
    pub fn write_range_push(
        &mut self,
        src: &[u8],
        start: usize,
        end: usize,
        b: u8,
    ) -> io::Result<()> {
        let n = end - start;
        if n <= SMALL && src.len() - start >= SMALL && n < OUT_BUF_SIZE - self.len {
            self.buf[self.len..self.len + SMALL]
                .copy_from_slice(as_uninit(&src[start..start + SMALL]));
            self.buf[self.len + n] = MaybeUninit::new(b);
            self.len += n + 1;
            return Ok(());
        }
        self.write(&src[start..end])?;
        self.push(b)
    }

    #[cold]
    fn write_slow(&mut self, data: &[u8]) -> io::Result<()> {
        self.flush()?;
        if data.len() >= OUT_BUF_SIZE {
            self.file.write_all(data)
        } else {
            self.buf[..data.len()].copy_from_slice(as_uninit(data));
            self.len = data.len();
            Ok(())
        }
    }

    /// 1 バイトを書く。
    #[inline(always)]
    pub fn push(&mut self, b: u8) -> io::Result<()> {
        if self.len >= OUT_BUF_SIZE {
            self.flush()?;
        }
        self.buf[self.len] = MaybeUninit::new(b);
        self.len += 1;
        Ok(())
    }

    /// `data` の先頭の `n` バイトを書く。`n` は 2 以下であること。
    ///
    /// # Panics
    ///
    /// デバッグビルドで `n > 2` の場合。リリースビルドでは 2 に切り詰める (`buf` の不変条件を
    /// 守るため)。
    #[inline(always)]
    pub fn push2(&mut self, data: [u8; 2], n: usize) -> io::Result<()> {
        debug_assert!(n <= 2);
        if self.len + 2 > OUT_BUF_SIZE {
            self.flush()?;
        }
        self.buf[self.len..self.len + 2].copy_from_slice(as_uninit(&data));
        // 書き込んだ 2 バイトを超えて `len` を進めない (`buf` の不変条件)。
        self.len += n.min(2);
        Ok(())
    }

    /// 空白を `n` 個書く。
    #[inline(always)]
    pub fn spaces(&mut self, n: u64) -> io::Result<()> {
        const SPACES: [u8; SMALL] = [b' '; SMALL];
        if n <= SMALL as u64 && n as usize <= OUT_BUF_SIZE - self.len {
            self.buf[self.len..self.len + SMALL].copy_from_slice(as_uninit(&SPACES));
            self.len += n as usize;
            return Ok(());
        }
        self.spaces_slow(n)
    }

    #[cold]
    fn spaces_slow(&mut self, mut n: u64) -> io::Result<()> {
        static SPACES: [u8; OUT_BUF_SIZE] = [b' '; OUT_BUF_SIZE];
        while n > 0 {
            let k = n.min(OUT_BUF_SIZE as u64) as usize;
            self.write(&SPACES[..k])?;
            n -= k as u64;
        }
        Ok(())
    }

    /// 溜めている出力を書き出す。
    pub fn flush(&mut self) -> io::Result<()> {
        if let Some(e) = self.deferred.take() {
            return Err(e);
        }
        if self.len == 0 {
            return Ok(());
        }
        let pending = &self.buf[..self.len];
        // SAFETY: `buf` の不変条件により `buf[..len]` は初期化済み。`MaybeUninit<u8>` は `u8` と
        // レイアウトが同じで、ポインタと長さは境界を確かめたスライス `pending` のもの。
        let pending =
            unsafe { std::slice::from_raw_parts(pending.as_ptr().cast::<u8>(), pending.len()) };
        let r = self.file.write_all(pending);
        self.len = 0;
        r
    }

    /// 溜めている出力を書き出して出力先を閉じ、`close` のエラーも返す ([`crate::close_file`])。
    pub fn close(mut self) -> io::Result<()> {
        self.flush()?;
        self.file.close()
    }

    /// 溜めている出力を書き出してから、エラーメッセージを `prog: msg` の形で表示する
    /// ([`crate::report_error`])。書き出しのエラーは次の書き込み (か終了時の [`Out::flush`])
    /// で返す。
    pub fn report_error(&mut self, msg: impl std::fmt::Display) {
        if let Err(e) = self.flush() {
            self.deferred = Some(e);
        }
        crate::report_error(self.prog, msg);
    }
}

/// 書き込みエラーを溜めておく標準出力。
///
/// 書き込みの結果を返さず、最初の書き込みエラーを記録して [`StickyOut::failed`] と
/// [`StickyOut::finish`] で返す。役割は次のように分ける。
///
/// - `StickyOut`: エラーの後も、溜めている出力の書き出しは試みる (GNU の stdio と同じ。
///   2 つ目以降のエラーは捨てる)。書き込みを止めることはしない。
/// - 使う側: 読み込み (処理) を止めるかは、[`StickyOut::failed`] を見て決める (fmt は
///   次の読み込みの前に確かめて止める)。
#[derive(Debug)]
pub struct StickyOut {
    out: Out,
    /// 最初の書き込みエラー。
    error: Option<io::Error>,
}

impl StickyOut {
    /// `file` (通常は [`crate::stdout_file`]) に書き出す `StickyOut` を作る。`prog` は
    /// [`StickyOut::report_error`] でエラーメッセージに付けるプログラム名。
    pub fn new(prog: &'static str, file: impl Into<OutFile>) -> Self {
        StickyOut {
            out: Out::new(prog, file),
            error: None,
        }
    }

    /// 書き込みの結果を記録する。
    #[inline(always)]
    fn check(&mut self, r: io::Result<()>) {
        if let Err(e) = r {
            self.fail(e);
        }
    }

    #[cold]
    #[inline(never)]
    fn fail(&mut self, e: io::Error) {
        if self.error.is_none() {
            self.error = Some(e);
        }
    }

    /// `data` を書く ([`Out::write`])。
    #[inline]
    pub fn write(&mut self, data: &[u8]) {
        let r = self.out.write(data);
        self.check(r);
    }

    /// `src[start..end]` を書く ([`Out::write_range`])。
    ///
    /// # Panics
    ///
    /// `start > end` か `end > src.len()` の場合。
    #[inline(always)]
    pub fn write_range(&mut self, src: &[u8], start: usize, end: usize) {
        let r = self.out.write_range(src, start, end);
        self.check(r);
    }

    /// 1 バイトを書く。
    #[inline(always)]
    pub fn push(&mut self, b: u8) {
        let r = self.out.push(b);
        self.check(r);
    }

    /// 空白を `n` 個書く。
    #[inline(always)]
    pub fn spaces(&mut self, n: u64) {
        let r = self.out.spaces(n);
        self.check(r);
    }

    /// 溜めている出力を書き出す。
    pub fn flush(&mut self) {
        let r = self.out.flush();
        self.check(r);
    }

    /// 書き込みエラーが起きたか。
    pub fn failed(&self) -> bool {
        self.error.is_some()
    }

    /// 溜めている出力を書き出し、それまでの最初の書き込みエラーを返す。
    pub fn finish(&mut self) -> io::Result<()> {
        self.flush();
        match self.error.take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// 溜めている出力を書き出してから、エラーメッセージを `prog: msg` の形で表示する
    /// ([`crate::report_error`])。
    pub fn report_error(&mut self, msg: impl std::fmt::Display) {
        self.flush();
        crate::report_error(self.out.prog, msg);
    }
}

/// 行ごとに書き出す標準出力 (GNU の行バッファの `stdout` に当たる。sum・cksum が使う)。
///
/// [`LineOut::write`] ごとに 1 回の書き込みで出力する (並行して動くプロセスの出力と
/// 行の途中で混ざらないようにする)。EPIPE ならその場で終了コード 0 で終了する。それ以外の
/// 書き込みエラーは覚えておき、以降は書き込まない。呼び出し側は残りの処理を続け、終了時に
/// [`LineOut::failed`] を見て [`crate::report_close_stdout_write_error`] で `write error` を
/// 表示する (GNU の `close_stdout` と同じく、原因は起動時に標準出力が閉じていた場合だけ付ける)。
#[derive(Debug)]
pub struct LineOut {
    file: OutFile,
    /// 書き込みに失敗したか (EPIPE 以外)。
    failed: bool,
}

impl LineOut {
    /// `file` (通常は [`crate::stdout_file`]) に書き出す `LineOut` を作る。
    pub fn new(file: impl Into<OutFile>) -> Self {
        LineOut {
            file: file.into(),
            failed: false,
        }
    }

    /// `data` を書く。EPIPE なら静かに終了する (`closeout::exit(0)`)。その他のエラーは
    /// 覚えておく ([`LineOut::failed`])。
    pub fn write(&mut self, data: &[u8]) {
        if self.failed || data.is_empty() {
            return;
        }
        if let Err(e) = self.file.write_all(data) {
            if crate::is_broken_pipe(&e) {
                crate::closeout::exit(0);
            }
            self.failed = true;
        }
    }

    /// 書き込みに失敗したか (EPIPE 以外)。
    pub fn failed(&self) -> bool {
        self.failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `f` で書いた出力をファイルから読み戻す。
    fn written(name: &str, f: impl FnOnce(&mut Out)) -> Vec<u8> {
        let path = std::env::temp_dir().join(format!("{name}-out-{}", std::process::id()));
        let mut out = Out::new("fsh-common", File::create(&path).unwrap());
        f(&mut out);
        out.flush().unwrap();
        drop(out);
        let data = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        data
    }

    #[test]
    fn small_and_large_writes() {
        let src: Vec<u8> = (0..100u8).collect();
        let mut expected = Vec::new();
        let data = written("fsh-common", |out| {
            for i in 0..5000usize {
                let (s, e) = (i % 70, i % 70 + i % 31);
                out.write_range(&src, s, e).unwrap();
                expected.extend_from_slice(&src[s..e]);
                out.write_range_push(&src, s, e, b'|').unwrap();
                expected.extend_from_slice(&src[s..e]);
                expected.push(b'|');
                out.spaces((i % 40) as u64).unwrap();
                expected.resize(expected.len() + i % 40, b' ');
                out.push2(*b"\t\t", i % 3).unwrap();
                expected.extend_from_slice(&b"\t\t"[..i % 3]);
                out.push(b'x').unwrap();
                expected.push(b'x');
            }
            out.spaces(200_000).unwrap();
            expected.resize(expected.len() + 200_000, b' ');
            out.write(&src).unwrap();
            expected.extend_from_slice(&src);
        });
        assert!(data == expected);
    }

    /// 作った直後 (バッファが未初期化) の各書き込みで、書いた分だけが出力される。
    #[test]
    fn first_write_on_fresh_buffer() {
        let src = [b'a'; 2 * SMALL];
        assert_eq!(written("fresh-empty", |_| {}), b"");
        assert_eq!(written("fresh-push", |o| o.push(b'x').unwrap()), b"x");
        assert_eq!(written("fresh-write", |o| o.write(b"abc").unwrap()), b"abc");
        assert_eq!(
            written("fresh-range", |o| o.write_range(&src, 1, 4).unwrap()),
            b"aaa"
        );
        assert_eq!(written("fresh-spaces", |o| o.spaces(3).unwrap()), b"   ");
        assert_eq!(
            written("fresh-push2", |o| o.push2(*b"\t\t", 1).unwrap()),
            b"\t"
        );
        let big = vec![b'y'; OUT_BUF_SIZE - 1];
        let data = written("fresh-slow", |o| {
            o.push(b'x').unwrap();
            o.push(b'x').unwrap();
            o.write(&big).unwrap();
        });
        assert!(data[..2] == *b"xx" && data[2..] == big[..]);
    }

    /// `push2` に `n > 2` を渡すと、デバッグビルドでは panic し、リリースビルドでは 2 バイト
    /// だけを書く (書き込んでいない部分を出力しない)。
    #[test]
    #[cfg_attr(debug_assertions, should_panic(expected = "n <= 2"))]
    fn push2_rejects_or_clamps_long_length() {
        /// panic しても一時ファイルを消す。
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let path = std::env::temp_dir().join(format!("fsh-common-push2-{}", std::process::id()));
        let cleanup = Cleanup(path);
        let mut out = Out::new("fsh-common", File::create(&cleanup.0).unwrap());
        out.push2(*b"ab", 5).unwrap();
        out.flush().unwrap();
        drop(out);
        assert_eq!(std::fs::read(&cleanup.0).unwrap(), b"ab");
    }

    #[test]
    fn sticky_writes_across_buffer_boundary() {
        let path = std::env::temp_dir().join(format!("fsh-common-sticky-{}", std::process::id()));
        let mut out = StickyOut::new("fsh-common", File::create(&path).unwrap());
        let mut expected = Vec::new();
        let padded = *b"abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJ";
        for i in 0..50_000 {
            let n = i % 40;
            out.write_range(&padded, 3, 3 + n);
            expected.extend_from_slice(&padded[3..3 + n]);
            out.spaces((i % 37) as u64);
            expected.resize(expected.len() + i % 37, b' ');
            out.push(b'\n');
            expected.push(b'\n');
            if i % 1000 == 0 {
                let big = vec![b'x'; OUT_BUF_SIZE + 3];
                out.write(&big);
                expected.extend_from_slice(&big);
                out.spaces(OUT_BUF_SIZE as u64 * 2 + 1);
                expected.resize(expected.len() + OUT_BUF_SIZE * 2 + 1, b' ');
            }
        }
        assert!(!out.failed());
        out.finish().unwrap();
        drop(out);
        let data = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(data == expected);
    }

    #[test]
    fn line_out_writes_each_call() {
        let path = std::env::temp_dir().join(format!("fsh-common-line-{}", std::process::id()));
        let mut out = LineOut::new(File::create(&path).unwrap());
        out.write(b"a 1\n");
        out.write(b"");
        out.write(b"b 2\n");
        assert!(!out.failed());
        drop(out);
        assert_eq!(std::fs::read(&path).unwrap(), b"a 1\nb 2\n");
        std::fs::remove_file(&path).unwrap();
    }

    /// EPIPE 以外の書き込みエラーは覚えておき、以降は書かない。
    #[cfg(target_os = "linux")]
    #[test]
    fn line_out_remembers_error() {
        let full = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap();
        let mut out = LineOut::new(full);
        out.write(b"x\n");
        assert!(out.failed());
        out.write(b"y\n");
        assert!(out.failed());
    }

    /// 書き込みエラーは最初のものを返す。
    #[cfg(target_os = "linux")]
    #[test]
    fn sticky_keeps_first_error() {
        let full = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap();
        let mut out = StickyOut::new("fsh-common", full);
        out.write(b"abc");
        assert!(!out.failed());
        out.flush();
        assert!(out.failed());
        out.write(&vec![b'x'; OUT_BUF_SIZE * 2]);
        out.push(b'y');
        let e = out.finish().unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::ENOSPC));
        assert!(out.finish().is_ok());
    }
}
