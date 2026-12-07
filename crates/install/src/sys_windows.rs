//! install が cp のライブラリの外で使うシステムの処理 (Windows)。
//!
//! Windows には UID・GID が無いため、ユーザー名・グループ名は数値だけを受け付け、所有者の
//! 変更は何もしない (cp のライブラリと同じ)。モードは読み取り専用の属性だけを扱う。

use std::io;

use cp::sys::Dir;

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

pub fn chown(_name: &[u8], _uid: u32, _gid: u32) -> io::Result<()> {
    Ok(())
}

pub fn chmod(name: &[u8], mode: u32) -> io::Result<()> {
    let p = std::path::PathBuf::from(fsh_common::osstr::from_bytes(name));
    let mut perm = std::fs::metadata(&p)?.permissions();
    perm.set_readonly(mode & 0o222 == 0);
    std::fs::set_permissions(&p, perm)
}

pub fn can_search(name: &[u8]) -> io::Result<()> {
    cp::sys::fstatat(&Dir::cwd(), name, true).map(|_| ())
}
