//! install が cp のライブラリの外で使うシステムの処理 (Unix)。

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
