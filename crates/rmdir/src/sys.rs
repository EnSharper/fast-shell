//! ディレクトリの削除と、その失敗の理由の分類 (プラットフォームごと)。
//!
//! Unix では `rmdir(2)` の `errno` を GNU と同じく分類する。Windows では `RemoveDirectoryW`
//! (`std::fs::remove_dir`) のエラーコードを近い `errno` に対応させる (README の「GNU との差異」)。

use std::ffi::OsStr;
use std::io;

/// ディレクトリ `dir` を削除する (`rmdir(2)`)。
pub fn remove_dir(dir: &OsStr) -> io::Result<()> {
    std::fs::remove_dir(dir)
}

/// `err` のエラー番号が `code` のどれかか。
fn code_in(err: &io::Error, codes: &[i32]) -> bool {
    err.raw_os_error().is_some_and(|c| codes.contains(&c))
}

/// GNU の `errno_rmdir_non_empty`: 空でないために削除できなかったことを表すエラーか。
pub fn is_non_empty_error(err: &io::Error) -> bool {
    #[cfg(unix)]
    let codes = [libc::ENOTEMPTY, libc::EEXIST];
    // ERROR_DIR_NOT_EMPTY
    #[cfg(windows)]
    let codes = [145];
    code_in(err, &codes)
}

/// GNU の `errno_may_be_non_empty`: 空でない場合にも起きうるエラー (権限・読み込み専用・使用中) か。
pub fn may_be_non_empty(err: &io::Error) -> bool {
    #[cfg(unix)]
    let codes = [libc::EACCES, libc::EPERM, libc::EROFS, libc::EBUSY];
    // ERROR_ACCESS_DENIED・ERROR_WRITE_PROTECT・ERROR_SHARING_VIOLATION・ERROR_BUSY
    #[cfg(windows)]
    let codes = [5, 19, 32, 170];
    code_in(err, &codes)
}

/// ENOTDIR (ディレクトリでない) か。
pub fn is_not_dir(err: &io::Error) -> bool {
    #[cfg(unix)]
    let codes = [libc::ENOTDIR];
    // ERROR_DIRECTORY (The directory name is invalid.)
    #[cfg(windows)]
    let codes = [267];
    code_in(err, &codes)
}

/// GNU の `directory_status (AT_FDCWD, dir) == DS_NONEMPTY`: `dir` が `.`・`..` 以外の項目を持つ
/// ディレクトリか。開けない・読めない場合は偽。
///
/// GNU と同じく最後の要素のシンボリックリンクは辿らない (`O_NOFOLLOW`)。
#[cfg(unix)]
pub fn is_non_empty_dir(dir: &OsStr) -> bool {
    use std::os::unix::ffi::OsStrExt;

    // 32bit の glibc では、libc クレートの `readdir`・`open` は LFS でない版 (`readdir@GLIBC_2.0`) に
    // 結び付き、inode 番号が 32bit に収まらない項目 (overlayfs の xino など) で `EOVERFLOW` になる。
    // GNU と同じく 64bit 版 (`readdir64`・`open64`) を使う。回帰テストは inode 番号の大きい
    // ファイルシステムが要るため置かず、i686 版の `nm -D` で `readdir64` を確かめている
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    use libc::{open, readdir};
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    use libc::{open64 as open, readdir64 as readdir};

    let Ok(path) = std::ffi::CString::new(dir.as_bytes()) else {
        return false;
    };
    let flags =
        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOCTTY | libc::O_NOFOLLOW | libc::O_NONBLOCK;
    // SAFETY: `path` は NUL で終わる有効な文字列。
    let fd = unsafe { open(path.as_ptr(), flags) };
    if fd < 0 {
        return false;
    }
    // SAFETY: `fd` は上で開いた有効なディレクトリの記述子。成功すれば `dirp` が所有する。
    let dirp = unsafe { libc::fdopendir(fd) };
    if dirp.is_null() {
        // SAFETY: `fdopendir` が失敗したので `fd` はまだこちらが所有している。
        unsafe { libc::close(fd) };
        return false;
    }
    let mut non_empty = false;
    loop {
        // SAFETY: `dirp` は `closedir` するまで有効な `DIR`。
        let ent = unsafe { readdir(dirp) };
        if ent.is_null() {
            break;
        }
        // SAFETY: `readdir` が返した項目は次の `readdir`・`closedir` まで有効で、
        // `d_name` は NUL で終わる。
        let name =
            unsafe { std::ffi::CStr::from_ptr((&raw const (*ent).d_name).cast()) }.to_bytes();
        if name != b"." && name != b".." {
            non_empty = true;
            break;
        }
    }
    // SAFETY: `dirp` は有効で、この後は使わない (`fd` も一緒に閉じる)。
    unsafe { libc::closedir(dirp) };
    non_empty
}

/// GNU の `directory_status (AT_FDCWD, dir) == DS_NONEMPTY` の近似 (`.`・`..` 以外の項目を持つか)。
#[cfg(windows)]
pub fn is_non_empty_dir(dir: &OsStr) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut it| matches!(it.next(), Some(Ok(_))))
}
