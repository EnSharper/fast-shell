//! install が cp のライブラリの外で使うシステムの処理 (Windows)。
//!
//! Windows には UID・GID が無いため、ユーザー名・グループ名は数値だけを受け付け (名前の解決は
//! [`fsh_common::ids`] で、常に見つからない)、所有者の変更は何もしない (cp のライブラリと同じ)。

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
