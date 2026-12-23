//! 作業ディレクトリの保存と復帰 (gnulib の `save-cwd.c`)。

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;

/// 保存した作業ディレクトリ (gnulib の `struct saved_cwd`)。
///
/// gnulib と同じく、まず `.` を開き、開けなければ `getcwd` の名前を覚えて `chdir` で戻る。
/// gnulib は `O_SEARCH` (glibc では `O_RDONLY`) で開くが、読めないディレクトリでも開けるよう
/// Linux では `O_PATH` を使う (`fchdir` で戻れる点は同じ)。
#[derive(Debug)]
pub enum SavedCwd {
    /// `.` を開いた記述子。
    Fd(OwnedFd),
    /// `getcwd` の名前。
    Name(PathBuf),
}

impl SavedCwd {
    /// 作業ディレクトリを保存する (`save_cwd`)。`.` を開けず `getcwd` も失敗したらその誤り。
    ///
    /// `.` は Linux では `O_PATH`、それ以外では `O_RDONLY` (glibc での gnulib の `O_SEARCH` と同じ) で開く。
    pub fn save() -> io::Result<SavedCwd> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let flags = libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC;
        // SAFETY: パスは NUL で終わる有効な文字列で、残りは定数
        let fd = unsafe { crate::time64::open(c".".as_ptr(), flags) };
        if fd >= 0 {
            // SAFETY: fd は今開いた、ほかに所有者のいない記述子
            return Ok(SavedCwd::Fd(unsafe { OwnedFd::from_raw_fd(fd) }));
        }
        std::env::current_dir().map(SavedCwd::Name)
    }

    /// 保存した作業ディレクトリへ戻る (`restore_cwd`。`fchdir` か `chdir`)。
    pub fn restore(&self) -> io::Result<()> {
        match self {
            SavedCwd::Fd(fd) => {
                // SAFETY: fd は開いているディレクトリの記述子
                if unsafe { libc::fchdir(fd.as_raw_fd()) } < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            }
            SavedCwd::Name(name) => std::env::set_current_dir(name),
        }
    }

    /// 記述子で保存していればその番号。
    pub fn raw_fd(&self) -> Option<RawFd> {
        match self {
            SavedCwd::Fd(fd) => Some(fd.as_raw_fd()),
            SavedCwd::Name(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_and_restore() {
        let before = std::env::current_dir().unwrap();
        let saved = SavedCwd::save().unwrap();
        assert!(saved.raw_fd().is_some());
        saved.restore().unwrap();
        assert_eq!(std::env::current_dir().unwrap(), before);
    }
}
