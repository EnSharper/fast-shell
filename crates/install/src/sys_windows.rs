//! install が cp のライブラリの外で使うシステムの処理 (Windows)。
//!
//! Windows には UID・GID が無いため、ユーザー名・グループ名は数値だけを受け付け、所有者の
//! 変更は何もしない (cp のライブラリと同じ)。

pub fn getpwnam(_name: &[u8]) -> Option<u32> {
    None
}

pub fn getgrnam(_name: &[u8]) -> Option<u32> {
    None
}

pub fn getuid() -> u32 {
    0
}

pub fn getgid() -> u32 {
    0
}

pub fn reset_sigchld() {}

pub fn find_program(_prog: &std::ffi::OsStr) -> Option<std::path::PathBuf> {
    None
}
