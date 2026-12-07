//! 名前の解決と所有者の変更 (Unix)。
//!
//! 走査 ([`fsh_common::fts`]) が渡すディレクトリの記述子からの相対名で `fchownat` する
//! (GNU の `chownat`・`lchownat`)。`--from` では GNU の `restricted_chown` と同じく、通常の
//! ファイルとディレクトリを開いて `fstat` で同じファイルか確かめてから `fchown` する。

use std::ffi::{CStr, CString, OsStr};
use std::io;
use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd, RawFd};

use fsh_common::filemode::{s_isdir, s_isreg};
use fsh_common::fts::{self, Entry};

use crate::{EntryOps, FileStat, Rch, NO_ID};

// 32bit の glibc では、libc クレートの `fstat`・`openat` は LFS でない版に結び付き、i-node 番号が
// 32bit に収まらないファイルで `EOVERFLOW` になる。fts と同じく 64bit 版を使う
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
use libc::{fstat, openat, stat as stat_t};
#[cfg(all(target_os = "linux", target_env = "gnu"))]
use libc::{fstat64 as fstat, openat64 as openat, stat64 as stat_t};

/// `name` のユーザーを引く (`getpwnam`)。見つかれば (UID, ログイングループの GID)。
pub fn getpwnam(name: &[u8]) -> Option<(u32, u32)> {
    let name = CString::new(name).ok()?;
    // SAFETY: name は NUL で終わる有効な文字列。結果はすぐに値を写し、次の呼び出しの前に使い終える
    // (このプロセスは単一のスレッドで名前を引く)。
    let pw = unsafe { libc::getpwnam(name.as_ptr()) };
    if pw.is_null() {
        return None;
    }
    // SAFETY: pw は getpwnam が返した NULL でないポインタで、次の呼び出しまで有効。
    let pw = unsafe { &*pw };
    Some((pw.pw_uid, pw.pw_gid))
}

/// `name` のグループを引く (`getgrnam`)。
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

/// UID のユーザー名 (GNU の `uid_to_name`)。無ければ 10 進数。
pub fn uid_to_name(uid: u32) -> Vec<u8> {
    // SAFETY: 引数は整数だけ。結果は getpwnam と同じく、すぐに写す。
    let pw = unsafe { libc::getpwuid(uid) };
    if pw.is_null() {
        return uid.to_string().into_bytes();
    }
    // SAFETY: pw は NULL でなく、pw_name は NUL で終わる文字列を指す。
    unsafe { CStr::from_ptr((*pw).pw_name) }.to_bytes().to_vec()
}

/// GID のグループ名 (GNU の `gid_to_name`)。無ければ 10 進数。
pub fn gid_to_name(gid: u32) -> Vec<u8> {
    // SAFETY: uid_to_name と同じ。
    let gr = unsafe { libc::getgrgid(gid) };
    if gr.is_null() {
        return gid.to_string().into_bytes();
    }
    // SAFETY: gr は NULL でなく、gr_name は NUL で終わる文字列を指す。
    unsafe { CStr::from_ptr((*gr).gr_name) }.to_bytes().to_vec()
}

/// `--reference` のファイルの (所有者, グループ) (シンボリックリンクは辿る)。
pub fn reference_ids(name: &OsStr) -> io::Result<(u32, u32)> {
    use std::os::unix::fs::MetadataExt;
    // std の metadata は statx・stat64 を使うため、32bit でも EOVERFLOW にならない
    std::fs::metadata(name).map(|m| (m.uid(), m.gid()))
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

/// `fchownat (dirfd, name, uid, gid, flags)`。
fn fchownat(dirfd: RawFd, name: &CStr, uid: u32, gid: u32, flags: libc::c_int) -> io::Result<()> {
    // SAFETY: name は NUL で終わる有効な文字列。
    if unsafe { libc::fchownat(dirfd, name.as_ptr(), uid, gid, flags) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// `openat (dirfd, name, flags)`。
fn open_at(dirfd: RawFd, name: &CStr, flags: libc::c_int) -> io::Result<OwnedFd> {
    // SAFETY: name は NUL で終わる有効な文字列。
    let fd = unsafe { openat(dirfd, name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat が返した新しい記述子で、ほかに所有者はいない。
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// 記述子の `fstat`。
fn fstat_fd(fd: RawFd) -> io::Result<stat_t> {
    let mut st = std::mem::MaybeUninit::<stat_t>::uninit();
    // SAFETY: fd は有効な記述子で、st は stat_t の大きさの書き込み可能な領域。
    if unsafe { fstat(fd, st.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstat が成功したので st は初期化されている。
    Ok(unsafe { st.assume_init() })
}

impl EntryOps for Entry<'_> {
    fn chown(&mut self, uid: u32, gid: u32, follow: bool) -> io::Result<()> {
        let flags = if follow { 0 } else { libc::AT_SYMLINK_NOFOLLOW };
        fchownat(self.dir_fd(), self.name(), uid, gid, flags)
    }

    fn stat_follow(&mut self) -> io::Result<FileStat> {
        fts::stat_at(self.dir_fd(), self.name()).map(|st| FileStat::from(&st))
    }

    // ターゲットによっては不要なキャストになる (expect は lint が出ないターゲットで警告になる)
    #[allow(
        clippy::unnecessary_cast,
        reason = "stat の各メンバーの型はプラットフォームで異なる (macOS の st_dev は i32 等)"
    )]
    fn restricted_chown(
        &mut self,
        orig: &FileStat,
        uid: u32,
        gid: u32,
        required_uid: u32,
        required_gid: u32,
    ) -> Rch {
        if required_uid == NO_ID && required_gid == NO_ID {
            return Rch::DoOrdinaryChown;
        }
        let mut flags = libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC;
        let is_reg = s_isreg(orig.mode);
        if !is_reg {
            if s_isdir(orig.mode) {
                flags |= libc::O_DIRECTORY;
            } else {
                return Rch::DoOrdinaryChown;
            }
        }
        let fd = match open_at(self.dir_fd(), self.name(), libc::O_RDONLY | flags) {
            Ok(fd) => fd,
            Err(e) if e.raw_os_error() == Some(libc::EACCES) && is_reg => {
                match open_at(self.dir_fd(), self.name(), libc::O_WRONLY | flags) {
                    Ok(fd) => fd,
                    Err(e) if e.raw_os_error() == Some(libc::EACCES) => {
                        return Rch::DoOrdinaryChown
                    }
                    Err(e) => return Rch::Error(e),
                }
            }
            Err(e) if e.raw_os_error() == Some(libc::EACCES) => return Rch::DoOrdinaryChown,
            Err(e) => return Rch::Error(e),
        };
        let st = match fstat_fd(fd_raw(&fd)) {
            Ok(st) => st,
            Err(e) => return Rch::Error(e),
        };
        if st.st_dev as u64 != orig.dev || st.st_ino as u64 != orig.ino {
            return Rch::InodeChanged;
        }
        if (required_uid == NO_ID || required_uid == st.st_uid)
            && (required_gid == NO_ID || required_gid == st.st_gid)
        {
            // SAFETY: fd は開いている記述子。
            if unsafe { libc::fchown(fd_raw(&fd), uid, gid) } != 0 {
                return Rch::Error(io::Error::last_os_error());
            }
            // GNU と同じく close の失敗もエラーにする
            // SAFETY: 所有権を手放した記述子を 1 度だけ閉じる。
            if unsafe { libc::close(fd.into_raw_fd()) } != 0 {
                return Rch::Error(io::Error::last_os_error());
            }
        }
        Rch::Ok
    }
}

fn fd_raw(fd: &OwnedFd) -> RawFd {
    use std::os::fd::AsRawFd;
    fd.as_raw_fd()
}
