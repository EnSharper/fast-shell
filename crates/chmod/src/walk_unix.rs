//! ファイルごとのモードの変更 (Unix)。
//!
//! 走査 ([`fsh_common::fts`]) が渡すディレクトリの記述子からの相対名で `fchmodat` する。
//! コマンドラインのファイルはシンボリックリンクを辿り (GNU の `chmodat`)、木の中のファイルは
//! `AT_SYMLINK_NOFOLLOW` 付きで変える ([`fsh_common::perm::fchmodat_nofollow`])。走査は
//! `fstatat (AT_SYMLINK_NOFOLLOW)` でシンボリックリンクを飛ばしているので、違いが出るのは
//! `stat` の後にシンボリックリンクへすり替えられた場合だけ (GNU 9.4 は参照先を変えてしまう。
//! 上流の 9.5 で直された)。

use std::ffi::OsStr;
use std::io;

use fsh_common::fts::{self, Entry};

use crate::EntryOps;

/// `name` を辿って `stat` したモード (`--reference`)。
pub fn stat_mode_follow(name: &OsStr) -> io::Result<u32> {
    use std::os::unix::fs::MetadataExt;
    // std の metadata は statx・stat64 を使うため、32bit でも EOVERFLOW にならない
    std::fs::metadata(name).map(|m| m.mode())
}

impl EntryOps for Entry<'_> {
    fn chmod(&mut self, mode: u32) -> io::Result<()> {
        if self.level() > 0 {
            return fsh_common::perm::fchmodat_nofollow(self.dir_fd(), self.name(), mode);
        }
        // `mode_t` は Linux では u32、macOS では u16。CHMOD_MODE_BITS の範囲なのでどちらにも収まる
        let mode = mode as libc::mode_t;
        // SAFETY: name は NUL で終わる有効な文字列。
        if unsafe { libc::fchmodat(self.dir_fd(), self.name().as_ptr(), mode, 0) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn stat_mode(&mut self) -> io::Result<u32> {
        fts::stat_at(self.dir_fd(), self.name(), true).map(|st| st.mode())
    }
}
