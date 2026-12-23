//! ファイル名の上限の問い合わせ (`pathconf`)。

#[cfg(unix)]
use std::ffi::CStr;
use std::io;

/// 問い合わせる上限の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    /// `_PC_NAME_MAX` (ファイル名の要素の最大長)。
    NameMax,
    /// `_PC_PATH_MAX` (ファイル名全体の最大長。終端の NUL を含む)。
    PathMax,
}

/// `pathconf (dir, limit)`。`Ok(None)` は上限が無いこと (`-1` で `errno` が 0) を表す。
#[cfg(unix)]
pub fn pathconf(dir: &[u8], limit: Limit) -> io::Result<Option<u64>> {
    let name = match limit {
        Limit::NameMax => libc::_PC_NAME_MAX,
        Limit::PathMax => libc::_PC_PATH_MAX,
    };
    // 引数から来た名前は NUL を含まない
    let dir =
        std::ffi::CString::new(dir).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    clear_errno();
    // SAFETY: dir は NUL で終わる有効な文字列
    let r = unsafe { libc::pathconf(dir.as_ptr(), name) };
    if r >= 0 {
        return Ok(Some(u64::try_from(r).unwrap_or(u64::MAX)));
    }
    let err = io::Error::last_os_error();
    match err.raw_os_error() {
        Some(0) | None => Ok(None),
        Some(_) => Err(err),
    }
}

#[cfg(all(unix, target_vendor = "apple"))]
fn clear_errno() {
    // SAFETY: __error はこのスレッドの errno を指す有効なポインタを返す
    unsafe { *libc::__error() = 0 };
}

#[cfg(all(unix, not(target_vendor = "apple")))]
fn clear_errno() {
    // SAFETY: __errno_location はこのスレッドの errno を指す有効なポインタを返す
    unsafe { *libc::__errno_location() = 0 };
}

/// Windows には `pathconf` が無いため、Win32 の既定の上限で近似する
/// (要素は NTFS 等の 255、全体は `MAX_PATH` の 260。どちらも README を参照)。
#[cfg(not(unix))]
pub fn pathconf(_dir: &[u8], limit: Limit) -> io::Result<Option<u64>> {
    Ok(Some(match limit {
        Limit::NameMax => 255,
        Limit::PathMax => 260,
    }))
}

/// `lstat (name)` が成功するか (属性は使わない)。
///
/// Linux の std の `symlink_metadata` は `statx` を使い、属性の取得が多い分だけ遅いため、
/// GNU と同じ `lstat` を直接呼ぶ。
#[cfg(unix)]
pub fn lstat(name: &CStr) -> io::Result<()> {
    // 32bit の glibc では、libc クレートの `lstat` は LFS でない版に結び付き、2 GiB 以上の
    // ファイルや 32bit に収まらない i ノード番号で `EOVERFLOW` になる。GNU と同じく 64bit 版を使う
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    use libc::{lstat, stat as stat_t};
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    use libc::{lstat64 as lstat, stat64 as stat_t};

    let mut st = std::mem::MaybeUninit::<stat_t>::uninit();
    // SAFETY: name は NUL で終わる有効な文字列、st は書き込める stat の領域
    if unsafe { lstat(name.as_ptr(), st.as_mut_ptr()) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
