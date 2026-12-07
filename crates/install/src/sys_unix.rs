//! install が cp のライブラリの外で使うシステムの処理 (Unix)。

use std::ffi::CString;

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
    // SAFETY: name は NUL で終わる有効な文字列。getgrnam が返す構造体は静的な領域にあり、次の
    // getgrnam・getgrgid 等の呼び出しで上書きされるが、このプロセスは単一のスレッドで、すぐに
    // gr_gid を写して使い終える。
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

/// `SIGCHLD` を既定の動作に戻す (GNU の install.c の `-s`。`SIGCHLD` が無視されていると、子の
/// 終了を待てない)。
pub fn reset_sigchld() {
    // SAFETY: シグナルの動作を既定に戻すだけで、ハンドラは登録しない。このプロセスは単一の
    // スレッドで、ここではまだ子プロセスを作っていない。
    unsafe { libc::signal(libc::SIGCHLD, libc::SIG_DFL) };
}

/// `prog` を `PATH` から探す (`execvp` と同じく、`/` を含めばそのまま)。見つからなければ `None`。
pub fn find_program(prog: &std::ffi::OsStr) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    if prog.as_bytes().contains(&b'/') {
        return Some(prog.into());
    }
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/bin:/usr/bin".into());
    for dir in path.as_bytes().split(|&b| b == b':') {
        let dir = if dir.is_empty() { &b"."[..] } else { dir };
        let cand = std::path::Path::new(std::ffi::OsStr::from_bytes(dir)).join(prog);
        let Ok(c) = CString::new(cand.as_os_str().as_bytes()) else {
            continue;
        };
        // SAFETY: c は NUL で終わる有効な文字列。
        if unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0 && cand.is_file() {
            return Some(cand);
        }
    }
    None
}
