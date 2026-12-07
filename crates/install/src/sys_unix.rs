//! install が cp のライブラリの外で使うシステムの処理 (Unix)。

use std::ffi::CString;
use std::io;

fn c_path(name: &[u8]) -> io::Result<CString> {
    CString::new(name).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

fn check(r: libc::c_int) -> io::Result<()> {
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// `name` のユーザーの UID (`getpwnam`)。
pub fn getpwnam(name: &[u8]) -> Option<u32> {
    let name = CString::new(name).ok()?;
    // SAFETY: name は NUL で終わる有効な文字列。結果はすぐに値を写し、次の呼び出しの前に
    // 使い終える (このプロセスは単一のスレッドで名前を引く)。
    let pw = unsafe { libc::getpwnam(name.as_ptr()) };
    if pw.is_null() {
        return None;
    }
    // SAFETY: pw は getpwnam が返した NULL でないポインタで、次の呼び出しまで有効。
    Some(unsafe { (*pw).pw_uid })
}

/// `name` のグループの GID (`getgrnam`)。
pub fn getgrnam(name: &[u8]) -> Option<u32> {
    let name = CString::new(name).ok()?;
    // SAFETY: getpwnam と同じ。
    let gr = unsafe { libc::getgrnam(name.as_ptr()) };
    if gr.is_null() {
        return None;
    }
    // SAFETY: gr は getgrnam が返した NULL でないポインタで、次の呼び出しまで有効。
    Some(unsafe { (*gr).gr_gid })
}

/// 実ユーザー ID (`getuid`)。
pub fn getuid() -> u32 {
    // SAFETY: getuid は常に成功する。
    unsafe { libc::getuid() }
}

/// 実グループ ID (`getgid`)。
pub fn getgid() -> u32 {
    // SAFETY: getgid は常に成功する。
    unsafe { libc::getgid() }
}

/// シンボリックリンクを辿る `chown`。
pub fn chown(name: &[u8], uid: u32, gid: u32) -> io::Result<()> {
    let p = c_path(name)?;
    // SAFETY: p は NUL で終わる有効な文字列。
    check(unsafe { libc::chown(p.as_ptr(), uid as libc::uid_t, gid as libc::gid_t) })
}

/// シンボリックリンクを辿る `chmod`。
pub fn chmod(name: &[u8], mode: u32) -> io::Result<()> {
    let p = c_path(name)?;
    // SAFETY: p は NUL で終わる有効な文字列。モードは 0o7777 以下で mode_t に収まる。
    check(unsafe { libc::chmod(p.as_ptr(), (mode & 0o7777) as libc::mode_t) })
}

/// ディレクトリ `name` を検索できるか (`chdir` の権限の判定。実効 ID で調べる)。
pub fn can_search(name: &[u8]) -> io::Result<()> {
    let p = c_path(name)?;
    // SAFETY: p は NUL で終わる有効な文字列。
    check(unsafe { libc::faccessat(libc::AT_FDCWD, p.as_ptr(), libc::X_OK, libc::AT_EACCESS) })
}
