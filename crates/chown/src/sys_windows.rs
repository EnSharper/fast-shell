//! 名前の解決と所有者の変更 (Windows)。
//!
//! Windows には POSIX の所有者 (UID・GID) とユーザー・グループのデータベースが無いため、
//! GNU を MinGW でビルドした場合 (gnulib の `chown` の代わりの関数は常に `ENOSYS` で失敗する) と
//! 同じく、所有者の変更は失敗させる (README の「GNU との差異」)。
//!
//! - 名前は引けない (数字の ID だけ受け付ける)。所有者・グループの表示は数字 (常に 0)。
//! - 所有者かグループを変える指定では、ファイルごとに `changing ownership of 'F': ...` の
//!   エラー (`ERROR_CALL_NOT_IMPLEMENTED`) になる。どちらも変えない指定 (`chown : F` 等) は
//!   何もせずに成功する。

use std::ffi::OsStr;
use std::io;

use fsh_common::fts::{self, Entry};

use crate::{EntryOps, FileStat, Rch, NO_ID};

/// `ERROR_CALL_NOT_IMPLEMENTED` (`This function is not supported on this system.`)。
const ERROR_CALL_NOT_IMPLEMENTED: i32 = 120;

pub fn getpwnam(_name: &[u8]) -> Option<(u32, u32)> {
    None
}

pub fn getgrnam(_name: &[u8]) -> Option<u32> {
    None
}

pub fn uid_to_name(uid: u32) -> Vec<u8> {
    uid.to_string().into_bytes()
}

pub fn gid_to_name(gid: u32) -> Vec<u8> {
    gid.to_string().into_bytes()
}

/// `--reference` のファイルの (所有者, グループ) (存在を確かめるだけで、常に 0)。
pub fn reference_ids(name: &OsStr) -> io::Result<(u32, u32)> {
    std::fs::metadata(name).map(|_| (0, 0))
}

impl From<&fts::Stat> for FileStat {
    fn from(st: &fts::Stat) -> FileStat {
        FileStat {
            mode: st.mode(),
            dev: st.dev(),
            ino: st.ino(),
            uid: st.uid(),
            gid: st.gid(),
        }
    }
}

impl EntryOps for Entry<'_> {
    fn chown(&mut self, uid: u32, gid: u32, _follow: bool) -> io::Result<()> {
        if uid == NO_ID && gid == NO_ID {
            return Ok(());
        }
        Err(io::Error::from_raw_os_error(ERROR_CALL_NOT_IMPLEMENTED))
    }

    fn stat_follow(&mut self) -> io::Result<FileStat> {
        std::fs::metadata(self.access_path()).map(|m| FileStat::from(&fts::Stat::from(m)))
    }

    fn restricted_chown(
        &mut self,
        _orig: &FileStat,
        _uid: u32,
        _gid: u32,
        _required_uid: u32,
        _required_gid: u32,
    ) -> Rch {
        Rch::DoOrdinaryChown
    }
}
