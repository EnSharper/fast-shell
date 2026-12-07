//! 名前の変更 (gnulib の `renameatu`)。
//!
//! `RENAME_NOREPLACE` (変更先が既にあれば `EEXIST` で失敗する) を、使える仕組みで実現する。
//!
//! - Linux: `renameat2` のシステムコール (glibc の版に依らないよう `syscall` で呼ぶ。gnulib の
//!   `SYS_renameat2` の場合と同じ)。カーネルやファイルシステムが対応していない (`EINVAL`・`ENOSYS`・
//!   `ENOTSUP`) なら、gnulib と同じく `fstatat` で変更先が無いことを確かめてから `renameat` する
//!   (確かめてから変えるまでの間に競合がありうる)。
//! - macOS: `renameatx_np (RENAME_EXCL)`。gnulib と同じく、macOS 11.2 の `RENAME_EXCL` の不具合
//!   (同じ名前どうしで成功する) のため先に `fstatat` で確かめる。`ENOTSUP` なら `renameat`。
//! - その他の Unix: `fstatat` で確かめてから `renameat`。
//! - Windows: 置き換えない場合は `MoveFileExW` を `MOVEFILE_REPLACE_EXISTING` 無しで呼ぶ (変更先が
//!   あれば `ERROR_ALREADY_EXISTS` で失敗する。`io::ErrorKind::AlreadyExists`)。置き換える場合は
//!   `std::fs::rename`。gnulib (`rename_noreplace`) は `lstat` で確かめてから `rename` するが、
//!   結果は同じで競合が無い。`MoveFileExW` には絶対パスにした verbatim の名前 (`\\?\`・
//!   `\\?\UNC\`) を渡し、`MAX_PATH` (260) を超える名前も扱う。
//!
//! どのプラットフォームでも使える入口は [`rename`] (現在のディレクトリからの名前)。Unix では
//! 記述子からの相対名の [`renameatu`] も使える。
//!
//! 変更元・変更先の末尾の `/` は gnulib と同じく、ディレクトリとしての意味で扱う
//! (`renameat2` が使えない場合に `fstatat` で調べる)。

#[cfg(unix)]
pub use unix::{rename, renameatu};
#[cfg(windows)]
pub use windows::rename;

#[cfg(unix)]
mod unix {
    use std::ffi::{c_int, CStr};
    use std::io;
    use std::mem::MaybeUninit;
    use std::os::fd::{AsRawFd, BorrowedFd};

    // 32bit の glibc では LFS の版を使う (大きな i ノード番号で `EOVERFLOW` にならないよう)
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    use libc::{fstatat as c_fstatat, stat as stat_t};
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    use libc::{fstatat64 as c_fstatat, stat64 as stat_t};

    fn raw(fd: Option<BorrowedFd<'_>>) -> c_int {
        fd.map_or(libc::AT_FDCWD, |f| f.as_raw_fd())
    }

    fn err(e: c_int) -> io::Error {
        io::Error::from_raw_os_error(e)
    }

    /// `fstatat (fd, name, AT_SYMLINK_NOFOLLOW)` の `st_mode`。
    fn lstat_mode(fd: c_int, name: &CStr) -> io::Result<libc::mode_t> {
        let mut st = MaybeUninit::<stat_t>::uninit();
        // SAFETY: name は NUL で終わる有効な文字列、st は書き込み可能な領域。
        let r = unsafe {
            c_fstatat(
                fd,
                name.as_ptr(),
                st.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fstatat が成功したので st は初期化されている。
        Ok(unsafe { st.assume_init() }.st_mode)
    }

    fn is_dir(mode: libc::mode_t) -> bool {
        mode & libc::S_IFMT == libc::S_IFDIR
    }

    fn check(r: c_int) -> io::Result<()> {
        if r == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// gnulib の `renameatu (fd1, src, fd2, dst, noreplace ? RENAME_NOREPLACE : 0)`。
    ///
    /// `fd1`・`fd2` は名前の起点のディレクトリ (`None` は現在のディレクトリ `AT_FDCWD`)。
    /// `noreplace` なら、`dst` が既にあれば `EEXIST` で失敗する。
    pub fn renameatu(
        fd1: Option<BorrowedFd<'_>>,
        src: &CStr,
        fd2: Option<BorrowedFd<'_>>,
        dst: &CStr,
        noreplace: bool,
    ) -> io::Result<()> {
        let (fd1, fd2) = (raw(fd1), raw(fd2));
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let flags = if noreplace { libc::RENAME_NOREPLACE } else { 0 };
            // SAFETY: src・dst は NUL で終わる有効な文字列。renameat2 は引数を読むだけ。
            let r = unsafe {
                libc::syscall(
                    libc::SYS_renameat2,
                    fd1,
                    src.as_ptr(),
                    fd2,
                    dst.as_ptr(),
                    flags,
                )
            };
            if r == 0 {
                return Ok(());
            }
            let e = io::Error::last_os_error();
            if !matches!(
                e.raw_os_error(),
                Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)
            ) {
                return Err(e);
            }
        }
        fallback(fd1, src, fd2, dst, noreplace)
    }

    /// `src` の名前を `dst` に変える (現在のディレクトリからの名前。`noreplace` なら `dst` が既に
    /// あれば `EEXIST` (`io::ErrorKind::AlreadyExists`) で失敗する)。名前に NUL があれば `EINVAL`。
    pub fn rename(src: &std::path::Path, dst: &std::path::Path, noreplace: bool) -> io::Result<()> {
        use std::os::unix::ffi::OsStrExt;
        let c = |p: &std::path::Path| {
            std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|_| err(libc::EINVAL))
        };
        renameatu(None, &c(src)?, None, &c(dst)?, noreplace)
    }

    /// `renameat2` が使えない場合 (gnulib の `renameatu` の `HAVE_RENAMEAT` の部分)。
    fn fallback(fd1: c_int, src: &CStr, fd2: c_int, dst: &CStr, noreplace: bool) -> io::Result<()> {
        let mut dst_found_nonexistent = false;
        if noreplace {
            match lstat_mode(fd2, dst) {
                Ok(_) => return Err(err(libc::EEXIST)),
                Err(e) if e.raw_os_error() == Some(libc::EOVERFLOW) => {
                    return Err(err(libc::EEXIST))
                }
                Err(e) if e.raw_os_error() != Some(libc::ENOENT) => return Err(e),
                Err(_) => dst_found_nonexistent = true,
            }
        }
        let (s, d) = (src.to_bytes(), dst.to_bytes());
        if s.is_empty() || d.is_empty() || (s.last() != Some(&b'/') && d.last() != Some(&b'/')) {
            return renameat2ish(fd1, src, fd2, dst, noreplace);
        }
        // 末尾の `/` はディレクトリとしての意味を求める
        let src_mode = lstat_mode(fd1, src)?;
        if dst_found_nonexistent {
            if !is_dir(src_mode) {
                return Err(err(libc::ENOENT));
            }
        } else {
            match lstat_mode(fd2, dst) {
                Err(e) => {
                    if e.raw_os_error() != Some(libc::ENOENT) || !is_dir(src_mode) {
                        return Err(e);
                    }
                }
                Ok(m) if !is_dir(m) => return Err(err(libc::ENOTDIR)),
                Ok(_) if !is_dir(src_mode) => return Err(err(libc::EISDIR)),
                Ok(_) => {}
            }
        }
        renameat2ish(fd1, src, fd2, dst, noreplace)
    }

    /// gnulib の `renameat2ish`: 置き換えない場合、macOS では `renameatx_np (RENAME_EXCL)` を試す。
    fn renameat2ish(
        fd1: c_int,
        src: &CStr,
        fd2: c_int,
        dst: &CStr,
        noreplace: bool,
    ) -> io::Result<()> {
        #[cfg(target_vendor = "apple")]
        if noreplace {
            // SAFETY: src・dst は NUL で終わる有効な文字列。
            let r = unsafe {
                libc::renameatx_np(fd1, src.as_ptr(), fd2, dst.as_ptr(), libc::RENAME_EXCL)
            };
            if r == 0 {
                return Ok(());
            }
            let e = io::Error::last_os_error();
            if e.raw_os_error() != Some(libc::ENOTSUP) {
                return Err(e);
            }
        }
        #[cfg(not(target_vendor = "apple"))]
        let _ = noreplace;
        // SAFETY: src・dst は NUL で終わる有効な文字列。
        check(unsafe { libc::renameat(fd1, src.as_ptr(), fd2, dst.as_ptr()) })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::ffi::CString;

        fn c(p: &std::path::Path) -> CString {
            use std::os::unix::ffi::OsStrExt;
            CString::new(p.as_os_str().as_bytes()).unwrap()
        }

        #[test]
        fn noreplace_and_fallback() {
            let dir = std::env::temp_dir().join(format!("fsh-renameatu-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir(&dir).unwrap();
            let (a, b, x) = (dir.join("a"), dir.join("b"), dir.join("x"));
            std::fs::write(&a, "a").unwrap();
            std::fs::write(&b, "b").unwrap();
            let e = renameatu(None, &c(&a), None, &c(&b), true).unwrap_err();
            assert_eq!(e.raw_os_error(), Some(libc::EEXIST));
            let e = fallback(libc::AT_FDCWD, &c(&a), libc::AT_FDCWD, &c(&b), true).unwrap_err();
            assert_eq!(e.raw_os_error(), Some(libc::EEXIST));
            // 末尾の `/` は、変更元がディレクトリでなければ失敗する
            let mut slash = c(&x).into_bytes();
            slash.push(b'/');
            let slash = CString::new(slash).unwrap();
            let e = fallback(libc::AT_FDCWD, &c(&a), libc::AT_FDCWD, &slash, true).unwrap_err();
            assert_eq!(e.raw_os_error(), Some(libc::ENOENT));
            fallback(libc::AT_FDCWD, &c(&a), libc::AT_FDCWD, &c(&x), true).unwrap();
            renameatu(None, &c(&x), None, &c(&b), false).unwrap();
            assert_eq!(std::fs::read(&b).unwrap(), b"a");
            assert!(!x.exists());
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    const BS: u16 = b'\\' as u16;
    const Q: u16 = b'?' as u16;
    const DOT: u16 = b'.' as u16;

    /// 絶対パス `abs` (UTF-16) を verbatim の名前にする。`\\?\`・`\\.\` で始まればそのまま、
    /// `\\server\share` は `\\?\UNC\server\share`、それ以外 (`C:\...`) は `\\?\C:\...`。
    pub(super) fn verbatim(abs: &[u16]) -> Vec<u16> {
        let mut out: Vec<u16> = Vec::with_capacity(abs.len() + 9);
        match abs {
            [BS, BS, Q | DOT, BS, ..] => out.extend_from_slice(abs),
            [BS, BS, rest @ ..] => {
                out.extend("\\\\?\\UNC\\".encode_utf16());
                out.extend_from_slice(rest);
            }
            _ => {
                out.extend("\\\\?\\".encode_utf16());
                out.extend_from_slice(abs);
            }
        }
        out
    }

    /// `MoveFileExW` に渡す名前 (絶対パスにした verbatim の名前。NUL で終わる)。
    fn wide(p: &Path) -> io::Result<Vec<u16>> {
        let abs = std::path::absolute(p)?;
        let w: Vec<u16> = abs.as_os_str().encode_wide().collect();
        if w.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "file name contains a NUL character",
            ));
        }
        let mut v = verbatim(&w);
        v.push(0);
        Ok(v)
    }

    /// `src` の名前を `dst` に変える。`noreplace` なら、`dst` が既にあれば
    /// `ERROR_ALREADY_EXISTS` (`io::ErrorKind::AlreadyExists`) で失敗する (gnulib の `renameatu` の
    /// 近似)。
    pub fn rename(src: &Path, dst: &Path, noreplace: bool) -> io::Result<()> {
        if !noreplace {
            return std::fs::rename(src, dst);
        }
        let (s, d) = (wide(src)?, wide(dst)?);
        // SAFETY: s・d は NUL で終わる有効な UTF-16 の文字列。
        if unsafe { MoveFileExW(s.as_ptr(), d.as_ptr(), 0) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn v(s: &str) -> String {
            let w: Vec<u16> = s.encode_utf16().collect();
            String::from_utf16(&verbatim(&w)).unwrap()
        }

        #[test]
        fn verbatim_names() {
            assert_eq!(v(r"C:\a\b"), r"\\?\C:\a\b");
            assert_eq!(v(r"\\srv\share\a"), r"\\?\UNC\srv\share\a");
            assert_eq!(v(r"\\?\C:\a"), r"\\?\C:\a");
            assert_eq!(v(r"\\.\pipe\x"), r"\\.\pipe\x");
        }

        #[test]
        fn long_noreplace() {
            let dir = std::env::temp_dir().join(format!("fsh-rename-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir(&dir).unwrap();
            let a = dir.join("a".repeat(200));
            let b = dir.join("b".repeat(200));
            std::fs::write(&a, "a").unwrap();
            std::fs::write(&b, "b").unwrap();
            let e = rename(&a, &b, true).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
            let c = dir.join("c".repeat(250));
            rename(&a, &c, true).unwrap();
            assert_eq!(std::fs::read(&c).unwrap(), b"a");
            let e = rename(&dir.join("x\0y"), &c, true).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
}
