//! プラットフォーム依存の処理。

use std::fs::File;
use std::io;

/// ファイルの識別子 (GNU の `SAME_INODE` の比較に使う)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileId(u64, u64);

/// 開いているファイルの識別子。取得できなければ `None`。
#[cfg(unix)]
pub fn file_id(file: &File) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata().ok()?;
    Some(FileId(meta.dev(), meta.ino()))
}

/// 開いているファイルの識別子 (ボリュームのシリアル番号とファイルインデックス)。
#[cfg(windows)]
pub fn file_id(file: &File) -> Option<FileId> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `file` が有効なハンドルを所有しており、`info` は書き込み可能な構造体。
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    if ok == 0 {
        return None;
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Some(FileId(u64::from(info.dwVolumeSerialNumber), index))
}

#[cfg(not(any(unix, windows)))]
pub fn file_id(_file: &File) -> Option<FileId> {
    None
}

/// ファイル名が置き場所のディレクトリの `NAME_MAX` を超えるか (GNU の `pathconf` の確認)。
/// 超える場合は `ENAMETOOLONG` のエラーを返す。
#[cfg(unix)]
pub fn check_name_max(name: &[u8]) -> io::Result<()> {
    use std::ffi::CString;
    // 末尾の `/` を除いた最後の要素と、そのディレクトリ
    let trimmed_len = name.len() - name.iter().rev().take_while(|&&c| c == b'/').count();
    let trimmed = &name[..trimmed_len];
    let (dir, base): (&[u8], &[u8]) = match trimmed.iter().rposition(|&c| c == b'/') {
        Some(i) => {
            let dir = &trimmed[..i];
            (if dir.is_empty() { b"/" } else { dir }, &trimmed[i + 1..])
        }
        None => (b".", trimmed),
    };
    let Ok(dir) = CString::new(dir) else {
        return Ok(());
    };
    // SAFETY: `dir` は NUL 終端された有効な C 文字列。
    let name_max = unsafe { libc::pathconf(dir.as_ptr(), libc::_PC_NAME_MAX) };
    if name_max >= 0 && (name_max as u64) < base.len() as u64 {
        return Err(io::Error::from_raw_os_error(libc::ENAMETOOLONG));
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn check_name_max(_name: &[u8]) -> io::Result<()> {
    Ok(())
}

/// ファイル記述子 (ハンドル) が足りないエラーか (`EMFILE` / `ENFILE`)。
pub fn is_fd_exhausted(err: &io::Error) -> bool {
    #[cfg(unix)]
    {
        matches!(err.raw_os_error(), Some(libc::EMFILE | libc::ENFILE))
    }
    #[cfg(windows)]
    {
        // ERROR_TOO_MANY_OPEN_FILES
        err.raw_os_error() == Some(4)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = err;
        false
    }
}

/// `EPIPE` のエラー (書き込み先のフィルタが終了した)。
pub fn epipe() -> io::Error {
    io::Error::from(io::ErrorKind::BrokenPipe)
}

/// gnulib の `sig2str` (シグナル番号から `SIG` を除いた名前)。不明なら番号の文字列。
#[cfg(unix)]
pub fn signal_name(sig: i32) -> String {
    let table: &[(i32, &str)] = &[
        (libc::SIGHUP, "HUP"),
        (libc::SIGINT, "INT"),
        (libc::SIGQUIT, "QUIT"),
        (libc::SIGILL, "ILL"),
        (libc::SIGTRAP, "TRAP"),
        (libc::SIGABRT, "ABRT"),
        (libc::SIGFPE, "FPE"),
        (libc::SIGKILL, "KILL"),
        (libc::SIGSEGV, "SEGV"),
        (libc::SIGBUS, "BUS"),
        (libc::SIGPIPE, "PIPE"),
        (libc::SIGALRM, "ALRM"),
        (libc::SIGTERM, "TERM"),
        (libc::SIGUSR1, "USR1"),
        (libc::SIGUSR2, "USR2"),
        (libc::SIGCHLD, "CHLD"),
        (libc::SIGURG, "URG"),
        (libc::SIGSTOP, "STOP"),
        (libc::SIGTSTP, "TSTP"),
        (libc::SIGCONT, "CONT"),
        (libc::SIGTTIN, "TTIN"),
        (libc::SIGTTOU, "TTOU"),
        (libc::SIGSYS, "SYS"),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        (libc::SIGPOLL, "POLL"),
        (libc::SIGVTALRM, "VTALRM"),
        (libc::SIGPROF, "PROF"),
        (libc::SIGXCPU, "XCPU"),
        (libc::SIGXFSZ, "XFSZ"),
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
        (libc::SIGEMT, "EMT"),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        (libc::SIGPWR, "PWR"),
        (libc::SIGWINCH, "WINCH"),
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
        (libc::SIGINFO, "INFO"),
        (libc::SIGIO, "IO"),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        (libc::SIGSTKFLT, "STKFLT"),
    ];
    if let Some((_, name)) = table.iter().find(|(n, _)| *n == sig) {
        return (*name).to_owned();
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let rtmin = libc::SIGRTMIN();
        let rtmax = libc::SIGRTMAX();
        if rtmin <= sig && sig <= rtmax {
            let (name, base) = if sig <= rtmin + (rtmax - rtmin) / 2 {
                ("RTMIN", rtmin)
            } else {
                ("RTMAX", rtmax)
            };
            let delta = sig - base;
            return if delta == 0 {
                name.to_owned()
            } else {
                format!("{name}{delta:+}")
            };
        }
    }
    sig.to_string()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn signal_names() {
        assert_eq!(signal_name(libc::SIGTERM), "TERM");
        assert_eq!(signal_name(libc::SIGKILL), "KILL");
        assert_eq!(signal_name(libc::SIGABRT), "ABRT");
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        {
            assert_eq!(signal_name(libc::SIGRTMIN()), "RTMIN");
            assert_eq!(signal_name(libc::SIGRTMIN() + 1), "RTMIN+1");
            assert_eq!(signal_name(libc::SIGRTMAX() - 1), "RTMAX-1");
        }
        assert_eq!(signal_name(200), "200");
    }

    #[test]
    fn name_max() {
        assert!(check_name_max(b"short").is_ok());
        let long = vec![b'a'; 10000];
        let e = check_name_max(&long).unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::ENAMETOOLONG));
        // ディレクトリが存在しなければ pathconf が失敗し、確認しない
        let mut path = b"/nonexistent-dir-for-split-test/".to_vec();
        path.extend_from_slice(&long);
        assert!(check_name_max(&path).is_ok());
    }
}
