//! `errno` の読み書き (Unix)。
//!
//! `readdir`・`pathconf` のように、失敗と「結果が無い」を `errno` でしか区別できない関数の前に
//! `errno` を 0 にするために使う。

use std::ffi::c_int;

/// このスレッドの `errno` の位置。
#[cfg(any(target_os = "linux", target_os = "android"))]
fn location() -> *mut c_int {
    // SAFETY: __errno_location は常にこのスレッドの errno への有効なポインタを返す。
    unsafe { libc::__errno_location() }
}

/// このスレッドの `errno` の位置。
#[cfg(any(
    target_vendor = "apple",
    target_os = "freebsd",
    target_os = "dragonfly"
))]
fn location() -> *mut c_int {
    // SAFETY: __error は常にこのスレッドの errno への有効なポインタを返す。
    unsafe { libc::__error() }
}

/// このスレッドの `errno` の位置。
#[cfg(any(target_os = "netbsd", target_os = "openbsd"))]
fn location() -> *mut c_int {
    // SAFETY: __errno は常にこのスレッドの errno への有効なポインタを返す。
    unsafe { libc::__errno() }
}

#[cfg(not(any(
    target_os = "linux",
    target_vendor = "apple",
    target_os = "freebsd",
    target_os = "dragonfly",
    target_os = "android",
    target_os = "netbsd",
    target_os = "openbsd"
)))]
compile_error!("errno: このターゲットで errno の位置を得る方法を追加すること");

/// このスレッドの `errno` を `e` にする。
pub fn set_errno(e: c_int) {
    // SAFETY: location はこのスレッドの errno への有効なポインタ。
    unsafe { *location() = e };
}

/// このスレッドの `errno`。
pub fn errno() -> c_int {
    // SAFETY: location はこのスレッドの errno への有効なポインタ。
    unsafe { *location() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        set_errno(libc::ENOENT);
        assert_eq!(errno(), libc::ENOENT);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ENOENT)
        );
        set_errno(0);
        assert_eq!(errno(), 0);
    }
}
