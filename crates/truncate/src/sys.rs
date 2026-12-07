//! プラットフォームごとのファイル操作。
//!
//! Unix では GNU と同じシステムコール (`open (O_WRONLY | O_CREAT | O_NONBLOCK, 0666)`、
//! `fstat`、`lseek`、`ftruncate`、`close`) を同じ順で使う。Windows では std の
//! `OpenOptions`・`File::set_len` で近似する (差異は README を参照)。

use std::ffi::OsStr;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Seek, SeekFrom};

/// gnulib の `DEV_BSIZE` (`st_blksize` が使えないときの IO ブロックの大きさ)。
const DEV_BSIZE: i64 = 512;

/// gnulib の `usable_st_size`: `st_size` がファイルの大きさを表すか (通常ファイルとシンボリックリンク)。
pub fn usable_size(meta: &Metadata) -> bool {
    meta.is_file() || meta.file_type().is_symlink()
}

/// `st_size` (C の `off_t` と同じく符号付きで返す)。
pub fn st_size(meta: &Metadata) -> i64 {
    // off_t の値を符号無しで受け取っているので、ビットをそのまま戻す
    meta.len() as i64
}

/// `lseek (fd, 0, SEEK_END)` の結果。
pub fn seek_end(file: &File) -> io::Result<i64> {
    let mut f = file;
    // lseek は負の off_t を返さない (失敗は -1 で、std がエラーにしている)
    f.seek(SeekFrom::End(0)).map(|n| n as i64)
}

/// 大きさを変えるファイルを書き込み用に開く。`no_create` が偽なら無ければ作る。
pub fn open(name: &OsStr, no_create: bool) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create(!no_create);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // FIFO を開くときに読み手を待たない
        opts.mode(0o666).custom_flags(libc::O_NONBLOCK);
    }
    opts.open(name)
}

/// gnulib の `ST_BLKSIZE`: IO ブロックの大きさ。
#[cfg(unix)]
pub fn blksize(meta: &Metadata) -> i64 {
    use std::os::unix::fs::MetadataExt;
    let b = meta.blksize();
    if 0 < b && b <= (usize::MAX / 8 + 1) as u64 {
        // 上で usize の範囲 (i64 に収まる) か確かめた
        b as i64
    } else {
        DEV_BSIZE
    }
}

/// Windows には `st_blksize` が無いので、gnulib と同じく `DEV_BSIZE` とする。
#[cfg(not(unix))]
pub fn blksize(_meta: &Metadata) -> i64 {
    DEV_BSIZE
}

/// ファイルを閉じ、`close` のエラーを返す。
#[cfg(unix)]
pub fn close(file: File) -> io::Result<()> {
    use std::os::fd::IntoRawFd;
    let fd = file.into_raw_fd();
    // SAFETY: `into_raw_fd` で所有権を受け取った記述子を一度だけ閉じる。
    if unsafe { libc::close(fd) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Windows ではハンドルを閉じるときのエラーを報告しない。
#[cfg(not(unix))]
pub fn close(file: File) -> io::Result<()> {
    drop(file);
    Ok(())
}
