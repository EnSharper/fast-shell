//! Windows のファイル操作 (Unix の動作を近似する。差異は README を参照)。

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileType, MoveFileExW, FILE_TYPE_CHAR, FILE_TYPE_DISK, FILE_TYPE_PIPE,
};

use crate::{FileInfo, FileKind};

/// IO ブロックの大きさ (`st_blksize` が無いので gnulib と同じく `DEV_BSIZE` の既定値)。
const DEV_BSIZE: i64 = 4096;

/// 上書きするファイルを書き込み用に開く。
pub fn open_write(name: &OsStr) -> io::Result<File> {
    OpenOptions::new().write(true).open(name)
}

/// `-f`: 読み込み専用の属性を外す。
pub fn make_writable(name: &OsStr) -> io::Result<()> {
    let mut perm = std::fs::metadata(name)?.permissions();
    #[expect(
        clippy::permissions_set_readonly_false,
        reason = "-f は書き込めるようにするためのオプション"
    )]
    perm.set_readonly(false);
    std::fs::set_permissions(name, perm)
}

/// 開けなかった理由が、`-f` で権限を変えてやり直す対象か。
pub fn is_access_denied(err: &io::Error) -> bool {
    err.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32)
}

/// ファイルの種類と大きさ。
pub fn file_info(file: &File) -> io::Result<FileInfo> {
    // SAFETY: `file` が有効なハンドルを所有しており、呼び出し中は閉じられない。
    let kind = match unsafe { GetFileType(file.as_raw_handle()) } {
        FILE_TYPE_DISK => FileKind::Regular,
        // コンソールと NUL (端末と同じく上書きできない)
        FILE_TYPE_CHAR => FileKind::Tty,
        FILE_TYPE_PIPE => FileKind::Fifo,
        _ => FileKind::Other,
    };
    let size = if kind == FileKind::Regular {
        file.metadata()?.len() as i64
    } else {
        0
    };
    Ok(FileInfo {
        kind,
        size,
        blksize: DEV_BSIZE,
    })
}

/// Windows には `O_APPEND` の記述子が無い。
pub fn is_append(_file: &File) -> io::Result<bool> {
    Ok(false)
}

/// 直接 I/O には対応しない。
pub fn direct_mode(_file: &File, _enable: bool) {}

/// 先頭へ戻す。
pub fn rewind(file: &File, _kind: FileKind) -> io::Result<()> {
    let mut f = file;
    f.seek(SeekFrom::Start(0)).map(drop)
}

/// 末尾の位置。
pub fn seek_end(file: &File) -> io::Result<i64> {
    let mut f = file;
    f.seek(SeekFrom::End(0)).map(|n| n as i64)
}

/// 位置を移す。
pub fn seek_to(file: &File, offset: u64) -> io::Result<()> {
    let mut f = file;
    f.seek(SeekFrom::Start(offset)).map(drop)
}

/// 1 回書く。
pub fn write(file: &File, buf: &[u8]) -> io::Result<usize> {
    let mut f = file;
    f.write(buf)
}

/// 書き込みの失敗が装置の末尾 (空きが無い) か。
pub fn is_no_space(err: &io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        Some(e) if e == ERROR_DISK_FULL as i32 || e == ERROR_HANDLE_DISK_FULL as i32
    )
}

/// 直接 I/O を使わないので、扱えない大きさによる失敗は起きない。
pub fn is_invalid(_err: &io::Error) -> bool {
    false
}

/// 不良セクタによる失敗は区別しない。
pub fn is_io_error(_err: &io::Error) -> bool {
    false
}

/// データを記憶装置へ送る (`FlushFileBuffers`)。ディスク上のファイル以外は何もしない。
pub fn sync(file: &File) -> Result<(), (&'static str, io::Error)> {
    // SAFETY: `file` が有効なハンドルを所有しており、呼び出し中は閉じられない。
    if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK {
        return Ok(());
    }
    file.sync_all().map_err(|e| ("fsync", e))
}

/// ハンドルを閉じる (閉じるときのエラーは報告しない)。
pub fn close(file: File) -> io::Result<()> {
    drop(file);
    Ok(())
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// 名前を変える。`new` が既にあれば失敗する (`MoveFileExW` を置き換えの指定なしで呼ぶ)。
pub fn rename_noreplace(old: &OsStr, new: &OsStr) -> io::Result<()> {
    let (old, new) = (wide(old), wide(new));
    // SAFETY: 2 つの NUL 終端のワイド文字列を渡すだけ。
    if unsafe { MoveFileExW(old.as_ptr(), new.as_ptr(), 0) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// ディレクトリの同期には対応しない。
pub fn open_dir(_dir: &OsStr) -> Option<File> {
    None
}

/// OS の乱数で `buf` を埋める (`ProcessPrng`)。
pub fn os_random(buf: &mut [u8]) -> io::Result<()> {
    use windows_sys::Win32::Security::Cryptography::ProcessPrng;
    // SAFETY: `buf` は書き込み可能な `buf.len()` バイトの領域。
    if unsafe { ProcessPrng(buf.as_mut_ptr(), buf.len()) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
