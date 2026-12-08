//! プラットフォーム依存の処理。

use std::io;

/// ファイルの識別子 (GNU の `SAME_INODE` の比較に使う) と、開いているファイルの識別子。
pub use fsh_common::fileid::{file_id, FileId};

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

#[cfg(all(test, unix))]
mod tests {
    use super::*;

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
