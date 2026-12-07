//! ファイルの走査 (Unix)。GNU の chmod が使う gnulib の fts
//! (`FTS_PHYSICAL | FTS_COMFOLLOW | FTS_DEFER_STAT | FTS_CWDFD`) と同じ順序・同じ扱いにする。
//!
//! - コマンドラインのファイルはシンボリックリンクを辿って `stat` し、`chmod` する。
//!   参照先が無ければ `cannot operate on dangling symlink`。
//! - `-R` では、ディレクトリを `chmod` してから開いて読む (fts の pre-order の訪問と同じ。
//!   読み込みの権限を落とすと `cannot read directory` になるのも同じ)。中のファイルは
//!   ディレクトリの記述子からの相対名で `fstatat (AT_SYMLINK_NOFOLLOW)` し、シンボリックリンクは
//!   辿らない (`chmod` もしない)。`chmod` も `AT_SYMLINK_NOFOLLOW` 付きで行い ([`chmod_nofollow`])、
//!   `stat` の後にシンボリックリンクへすり替えられても参照先を変えない (GNU 9.4 は辿ってしまう。
//!   上流の 9.5 で直された)。サブディレクトリは `O_NOFOLLOW` で開く。
//! - 項目の順序は `readdir` の順。fts と同じく 100000 項目ずつ読んで処理し、10000 項目を超える
//!   区切りは (tmpfs・NFS・CIFS 以外では) i-node 番号の順に並べ替える。
//! - 深い階層でも記述子を使い切らないよう、開いておくディレクトリの数を `RLIMIT_NOFILE` から
//!   決めた上限 (最大 64) に抑え、開けなければ (EMFILE・ENFILE) 浅いものを閉じて開き直す。
//!   閉じた祖先へ戻るときは子の記述子から `..` を開き、デバイスと i-node 番号が元と同じか確かめる
//!   (違えば fts と同じく `fts_read failed` で処理全体を止める)。

use std::collections::HashSet;
use std::ffi::{CStr, CString, OsStr, OsString};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::ptr::NonNull;

use fsh_common::filemode::s_isdir;

use crate::{Chmod, EntryOps, Info, Meta};

// 32bit の glibc では、libc クレートの `fstatat`・`readdir` は LFS でない版に結び付き、
// i-node 番号が 32bit に収まらない項目で `EOVERFLOW` になる。GNU と同じく 64bit 版を使う
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
use libc::{dirent, fstat, fstatat, readdir, stat as stat_t};
#[cfg(all(target_os = "linux", target_env = "gnu"))]
use libc::{
    dirent64 as dirent, fstat64 as fstat, fstatat64 as fstatat, readdir64 as readdir,
    stat64 as stat_t,
};

/// `--preserve-root` で `/` のデバイスと i-node 番号を比べられるか。
pub const HAS_ROOT_DEV_INO: bool = true;

/// 同時に開いておくディレクトリの数の上限 (`RLIMIT_NOFILE` が小さければさらに減らす)。
const MAX_OPEN_DIRS: usize = 64;

/// fts の `FTS_MAX_READDIR_ENTRIES` (一度に読む項目の数)。
const MAX_READDIR_ENTRIES: usize = 100_000;

/// fts の `FTS_INODE_SORT_DIR_ENTRIES_THRESHOLD` (これを超えたら i-node 番号の順に並べる)。
const INODE_SORT_THRESHOLD: usize = 10_000;

/// ディレクトリを開くときのフラグ (gnulib の `opendirat`)。
const DIR_FLAGS: libc::c_int =
    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOCTTY | libc::O_NONBLOCK | libc::O_CLOEXEC;

/// `name` を辿って `stat` する (`--reference`・`/`)。
pub fn stat_follow(name: &OsStr) -> io::Result<Meta> {
    use std::os::unix::fs::MetadataExt;
    // std の metadata は statx・stat64 を使うため、32bit でも EOVERFLOW にならない
    let m = std::fs::metadata(name)?;
    Ok(Meta {
        mode: m.mode(),
        dev: m.dev(),
        ino: m.ino(),
    })
}

#[expect(
    clippy::unnecessary_cast,
    reason = "st_mode・st_dev・st_ino の型はプラットフォームで異なる"
)]
fn meta_of(st: &stat_t) -> Meta {
    Meta {
        mode: st.st_mode as u32,
        dev: st.st_dev as u64,
        ino: st.st_ino as u64,
    }
}

/// `dirfd` からの相対名 `name` を `stat` する。
fn stat_at(dirfd: libc::c_int, name: &CStr, follow: bool) -> io::Result<Meta> {
    let flags = if follow { 0 } else { libc::AT_SYMLINK_NOFOLLOW };
    let mut st = std::mem::MaybeUninit::<stat_t>::uninit();
    // SAFETY: name は NUL で終わる有効な文字列で、st は stat_t の大きさの書き込み可能な領域。
    if unsafe { fstatat(dirfd, name.as_ptr(), st.as_mut_ptr(), flags) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstatat が成功したので st は初期化されている。
    Ok(meta_of(unsafe { st.assume_init_ref() }))
}

/// 記述子 `fd` を `stat` する。
fn stat_fd(fd: libc::c_int) -> io::Result<Meta> {
    let mut st = std::mem::MaybeUninit::<stat_t>::uninit();
    // SAFETY: fd は呼び出し側が所有する有効な記述子で、st は stat_t の大きさの書き込み可能な領域。
    if unsafe { fstat(fd, st.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstat が成功したので st は初期化されている。
    Ok(meta_of(unsafe { st.assume_init_ref() }))
}

/// システムコールの戻り値 `rc` (0 なら成功) を `io::Result` にする。
fn check(rc: libc::c_int) -> io::Result<()> {
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// シンボリックリンクを辿らずに `dirfd` からの相対名 `name` のモードを変える。
///
/// 走査中のファイルは `fstatat (AT_SYMLINK_NOFOLLOW)` でシンボリックリンクでないことを確かめて
/// あるので、通常は `fchmodat (..., 0)` と同じ結果になる。間にシンボリックリンクへすり替えられた
/// 場合は、Linux では `EOPNOTSUPP` で失敗し (参照先を変えない)、macOS ではリンク自体の権限を変える。
///
/// Linux では次の順に試す。
/// 1. `fchmodat2 (dirfd, name, mode, AT_SYMLINK_NOFOLLOW)` (Linux 6.6 以降。1 回のシステムコール)。
///    `ENOSYS` (古いカーネル) なら以降は使わない。`EPERM` は seccomp のフィルタ (古い Docker・
///    podman・systemd の `SystemCallFilter` 等) が未知のシステムコールを拒んだ可能性があるため、
///    2 で確かめ、2 が成功すれば以降は使わない (所有者でないための本当の `EPERM` なら 2 も同じ
///    `EPERM` を返すので、表示は変わらない)。
/// 2. `O_PATH | O_NOFOLLOW` で開いた記述子の `fstat` でシンボリックリンクでないことを確かめてから
///    `/proc/self/fd/N` を `chmod` する (glibc の `fchmodat (AT_SYMLINK_NOFOLLOW)` の代替と同じ方法。
///    glibc 2.39 の `fchmodat` は内部で fchmodat2 を呼び、`ENOSYS` のときだけこの方法に進むため、
///    glibc は経由しない)。`chmod` 1 回につきシステムコールが 4 回になる。
/// 3. `/proc` が使えなければ GNU 9.4 と同じ `fchmodat (..., 0)`。
fn chmod_nofollow(dirfd: libc::c_int, name: &CStr, mode: libc::mode_t) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::sync::atomic::{AtomicBool, Ordering};
        /// fchmodat2 を使わない (使えないことがわかった)。
        static NO_FCHMODAT2: AtomicBool = AtomicBool::new(false);

        if !NO_FCHMODAT2.load(Ordering::Relaxed) {
            match fchmodat2_nofollow(dirfd, name, mode) {
                Ok(()) => return Ok(()),
                Err(e) if e.raw_os_error() == Some(libc::ENOSYS) => {
                    NO_FCHMODAT2.store(true, Ordering::Relaxed);
                }
                Err(e) if e.raw_os_error() == Some(libc::EPERM) => {
                    let r = chmod_via_proc(dirfd, name, mode);
                    if r.is_ok() {
                        // fchmodat2 だけが拒まれた (seccomp)。以降は使わない
                        NO_FCHMODAT2.store(true, Ordering::Relaxed);
                    }
                    return r;
                }
                Err(e) => return Err(e),
            }
        }
        chmod_via_proc(dirfd, name, mode)
    }
    #[cfg(not(target_os = "linux"))]
    {
        // SAFETY: name は NUL で終わる有効な文字列。
        check(unsafe { libc::fchmodat(dirfd, name.as_ptr(), mode, libc::AT_SYMLINK_NOFOLLOW) })
    }
}

/// `fchmodat2 (dirfd, name, mode, AT_SYMLINK_NOFOLLOW)` のシステムコール。番号がわかっている
/// アーキテクチャ (x86・x86-64・ARM・AArch64 など、452 を使うもの) 以外では `ENOSYS`。
#[cfg(target_os = "linux")]
fn fchmodat2_nofollow(dirfd: libc::c_int, name: &CStr, mode: libc::mode_t) -> io::Result<()> {
    // libc クレートは AArch64 の glibc 版に SYS_fchmodat2 を持たないため、番号を書く。
    // x86 (i386)・x86-64 (x32 を除く)・ARM・AArch64・RISC-V (汎用のテーブル) では 452
    // (mips・alpha 等は異なる)
    #[cfg(any(
        target_arch = "x86",
        all(target_arch = "x86_64", target_pointer_width = "64"),
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "riscv64"
    ))]
    {
        const SYS_FCHMODAT2: libc::c_long = 452;
        // SAFETY: name は NUL で終わる有効な文字列。引数は fchmodat2 の (int, const char *,
        // mode_t, unsigned int)。
        let rc = unsafe {
            libc::syscall(
                SYS_FCHMODAT2,
                dirfd,
                name.as_ptr(),
                libc::c_uint::from(mode),
                libc::AT_SYMLINK_NOFOLLOW as libc::c_uint,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(not(any(
        target_arch = "x86",
        all(target_arch = "x86_64", target_pointer_width = "64"),
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "riscv64"
    )))]
    {
        let _ = (dirfd, name, mode);
        Err(io::Error::from_raw_os_error(libc::ENOSYS))
    }
}

/// `O_PATH | O_NOFOLLOW` の記述子でシンボリックリンクでないことを確かめてから
/// `/proc/self/fd/N` を `chmod` する。`/proc` が使えなければ `fchmodat (..., 0)`。
#[cfg(target_os = "linux")]
fn chmod_via_proc(dirfd: libc::c_int, name: &CStr, mode: libc::mode_t) -> io::Result<()> {
    // SAFETY: name は NUL で終わる有効な文字列。
    let fd = unsafe {
        libc::openat(
            dirfd,
            name.as_ptr(),
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd は直前に開いた有効な記述子で、ほかに所有者はいない。
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    if fsh_common::filemode::s_islnk(stat_fd(fd.as_raw_fd())?.mode) {
        return Err(io::Error::from_raw_os_error(libc::EOPNOTSUPP));
    }
    let proc_path = CString::new(format!("/proc/self/fd/{}", fd.as_raw_fd()))
        .expect("数字だけの文字列に NUL は含まれない");
    // SAFETY: proc_path は NUL で終わる有効な文字列。
    match check(unsafe { libc::chmod(proc_path.as_ptr(), mode) }) {
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => {}
        r => return r,
    }
    // SAFETY: name は NUL で終わる有効な文字列。
    check(unsafe { libc::fchmodat(dirfd, name.as_ptr(), mode, 0) })
}

/// ディレクトリの記述子 `dirfd` からの相対名 `name` への操作。
struct AtOps<'a> {
    dirfd: libc::c_int,
    name: &'a CStr,
    /// `chmod` でシンボリックリンクを辿らない (走査中のファイル)。コマンドラインのファイルは辿る。
    nofollow: bool,
}

impl EntryOps for AtOps<'_> {
    fn chmod(&mut self, mode: u32) -> io::Result<()> {
        // `mode_t` は Linux では u32、macOS では u16。CHMOD_MODE_BITS の範囲なのでどちらにも収まる
        let mode = mode as libc::mode_t;
        if self.nofollow {
            chmod_nofollow(self.dirfd, self.name, mode)
        } else {
            // SAFETY: name は NUL で終わる有効な文字列。
            check(unsafe { libc::fchmodat(self.dirfd, self.name.as_ptr(), mode, 0) })
        }
    }

    fn stat_mode(&mut self) -> io::Result<u32> {
        stat_at(self.dirfd, self.name, true).map(|m| m.mode)
    }
}

/// 何もしない操作 (`stat` できなかったファイルの表示用。`chmod` は呼ばれない)。
struct NoOps;

impl EntryOps for NoOps {
    fn chmod(&mut self, _mode: u32) -> io::Result<()> {
        Err(io::Error::from_raw_os_error(libc::ENOENT))
    }

    fn stat_mode(&mut self) -> io::Result<u32> {
        Err(io::Error::from_raw_os_error(libc::ENOENT))
    }
}

/// 開いているディレクトリ。
enum Handle {
    /// 読み込みに使う `DIR` (記述子は `dirfd` で得る)。
    Stream(NonNull<libc::DIR>),
    /// `..` から開き直した記述子。
    Fd(OwnedFd),
    /// 記述子の数を抑えるために閉じた。
    Closed,
}

impl Handle {
    fn fd(&self) -> Option<libc::c_int> {
        match self {
            // SAFETY: Stream の DIR は closedir するまで有効。
            Handle::Stream(dir) => Some(unsafe { libc::dirfd(dir.as_ptr()) }),
            Handle::Fd(fd) => Some(fd.as_raw_fd()),
            Handle::Closed => None,
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        if let Handle::Stream(dir) = self {
            // SAFETY: dir は fdopendir が返した DIR で、ここ以外では閉じない。
            unsafe { libc::closedir(dir.as_ptr()) };
        }
    }
}

/// ディレクトリから読んだ 1 区切りの項目 (fts の `fts_build` の 1 回分)。
#[derive(Default)]
struct Batch {
    /// 項目の名前 (NUL で区切って連結)。
    names: Vec<u8>,
    /// 各項目の `names` での (開始位置, NUL を除く長さ)。処理する順に並べる。
    entries: Vec<(usize, usize)>,
    /// 続きがある (`MAX_READDIR_ENTRIES` 件で読むのを止めた)。
    more: bool,
}

/// 走査中のディレクトリ。
struct Frame {
    handle: Handle,
    batch: Batch,
    /// 次に処理する項目。
    next: usize,
    /// このディレクトリの表示用の名前の長さ (走査中の `path` の先頭がこの名前)。
    path_len: usize,
    dev: u64,
    ino: u64,
    /// 読み込みの途中で失敗した (fts の `FTS_ERR`。読めた項目を処理した後で表示する)。
    read_error: Option<io::Error>,
}

impl Frame {
    /// 記述子の数を抑えるために閉じてよいか (開いていて、続きを読む必要が無い)。
    fn evictable(&self) -> bool {
        !matches!(self.handle, Handle::Closed) && !self.batch.more
    }
}

/// 走査の中断 (fts_read の失敗)。
struct Abort;

/// 走査の状態。
struct Walker<'c> {
    chmod: &'c mut Chmod,
    /// 表示用の名前 (fts の `fts_path`)。
    path: Vec<u8>,
    frames: Vec<Frame>,
    /// 開いているフレームの数。
    open_count: usize,
    /// 同時に開いておくフレームの数の上限。
    max_open: usize,
    /// これより浅いフレームはすべて閉じている (閉じるフレームを探し始める位置)。
    closed_below: usize,
    /// 走査中のディレクトリの祖先の (デバイス, i-node)。輪の検出に使う。
    ancestors: HashSet<(u64, u64)>,
    /// 項目の名前 (NUL 終端) を写しておく作業領域。
    name_buf: Vec<u8>,
    ok: bool,
}

/// errno を 0 にする (`readdir` の終わりとエラーを区別するため)。
fn clear_errno() {
    #[cfg(target_os = "linux")]
    // SAFETY: __errno_location はこのスレッドの errno への有効なポインタを返す。
    unsafe {
        *libc::__errno_location() = 0;
    }
    #[cfg(target_vendor = "apple")]
    // SAFETY: __error はこのスレッドの errno への有効なポインタを返す。
    unsafe {
        *libc::__error() = 0;
    }
}

/// ディレクトリの項目を i-node 番号の順に並べると速くなりうるか (gnulib の
/// `dirent_inode_sort_may_be_useful`。tmpfs・NFS・CIFS では並べない)。
fn inode_sort_may_be_useful(fd: libc::c_int) -> bool {
    #[cfg(target_os = "linux")]
    {
        const S_MAGIC_CIFS: u32 = 0xFF53_4D42;
        const S_MAGIC_NFS: u32 = 0x6969;
        const S_MAGIC_TMPFS: u32 = 0x0102_1994;
        #[cfg(not(target_env = "gnu"))]
        use libc::{fstatfs, statfs as statfs_t};
        #[cfg(target_env = "gnu")]
        use libc::{fstatfs64 as fstatfs, statfs64 as statfs_t};
        let mut buf = std::mem::MaybeUninit::<statfs_t>::uninit();
        // SAFETY: fd は有効な記述子で、buf は statfs_t の大きさの書き込み可能な領域。
        if unsafe { fstatfs(fd, buf.as_mut_ptr()) } != 0 {
            return true;
        }
        // SAFETY: fstatfs が成功したので buf は初期化されている。
        let f_type = unsafe { buf.assume_init() }.f_type as u32;
        !matches!(f_type, S_MAGIC_CIFS | S_MAGIC_NFS | S_MAGIC_TMPFS)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = fd;
        true
    }
}

/// `dir` から最大 [`MAX_READDIR_ENTRIES`] 件を読んで、処理する順に並べた区切りを返す
/// (fts の `fts_build` の 1 回分)。読めた項目の後で失敗したら、そのエラーも返す。
fn read_batch(dir: NonNull<libc::DIR>) -> (Batch, Option<io::Error>) {
    let mut batch = Batch::default();
    // (開始位置, 長さ, i-node 番号)
    let mut items: Vec<(usize, usize, u64)> = Vec::new();
    let mut error = None;
    loop {
        clear_errno();
        // SAFETY: dir は closedir するまで有効な DIR。
        let ent: *mut dirent = unsafe { readdir(dir.as_ptr()) };
        if ent.is_null() {
            let e = io::Error::last_os_error();
            if e.raw_os_error().is_some_and(|c| c != 0) {
                error = Some(e);
            }
            break;
        }
        // SAFETY: readdir が返した項目は次の readdir・closedir まで有効で、d_name は NUL で終わる。
        let (name, ino) = unsafe {
            (
                CStr::from_ptr((*ent).d_name.as_ptr()).to_bytes(),
                (*ent).d_ino,
            )
        };
        if name == b"." || name == b".." {
            continue;
        }
        let start = batch.names.len();
        batch.names.extend_from_slice(name);
        batch.names.push(0);
        #[expect(
            clippy::unnecessary_cast,
            reason = "d_ino の型はプラットフォームで異なる"
        )]
        items.push((start, name.len(), ino as u64));
        if items.len() >= MAX_READDIR_ENTRIES {
            // 続きは、この区切りを処理し終えてから読む (fts と同じ)
            batch.more = true;
            break;
        }
    }
    // SAFETY: dir は closedir するまで有効な DIR。
    let fd = unsafe { libc::dirfd(dir.as_ptr()) };
    if items.len() > INODE_SORT_THRESHOLD && inode_sort_may_be_useful(fd) {
        items.sort_by_key(|&(_, _, ino)| ino);
    }
    batch.entries = items.into_iter().map(|(s, l, _)| (s, l)).collect();
    (batch, error)
}

/// `dirfd` からの相対名 `name` のディレクトリを開く。
fn open_dir(dirfd: libc::c_int, name: &CStr, nofollow: bool) -> io::Result<OwnedFd> {
    let flags = DIR_FLAGS | if nofollow { libc::O_NOFOLLOW } else { 0 };
    // SAFETY: name は NUL で終わる有効な文字列。
    let fd = unsafe { libc::openat(dirfd, name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd は直前に開いた有効な記述子で、ほかに所有者はいない。
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// 記述子 `fd` のディレクトリを `DIR` にする (成功すれば `DIR` が記述子を所有する)。
fn fdopendir(fd: OwnedFd) -> io::Result<NonNull<libc::DIR>> {
    let raw = fd.into_raw_fd();
    // SAFETY: raw は有効なディレクトリの記述子。成功すれば DIR が所有する。
    let dir = unsafe { libc::fdopendir(raw) };
    NonNull::new(dir).ok_or_else(|| {
        let e = io::Error::last_os_error();
        // SAFETY: fdopendir が失敗したので raw はまだこちらが所有している (ここで閉じる)。
        drop(unsafe { OwnedFd::from_raw_fd(raw) });
        e
    })
}

/// 記述子が足りないエラー (EMFILE・ENFILE) か。
fn is_fd_exhausted(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::EMFILE | libc::ENFILE))
}

/// 開いておくディレクトリの数の上限。`RLIMIT_NOFILE` の 4 分の 1 まで (2〜[`MAX_OPEN_DIRS`])。
fn max_open_dirs() -> usize {
    let mut lim = std::mem::MaybeUninit::<libc::rlimit>::uninit();
    // SAFETY: lim は rlimit の大きさの書き込み可能な領域。
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, lim.as_mut_ptr()) } != 0 {
        return MAX_OPEN_DIRS;
    }
    // SAFETY: getrlimit が成功したので lim は初期化されている。
    let soft = unsafe { lim.assume_init() }.rlim_cur;
    if soft == libc::RLIM_INFINITY {
        return MAX_OPEN_DIRS;
    }
    usize::try_from(soft / 4).map_or(MAX_OPEN_DIRS, |n| n.clamp(2, MAX_OPEN_DIRS))
}

/// コマンドラインの名前の末尾の `/` を 1 つにする (fts_open と同じく、`//` はそのまま、
/// `///` は `/` にする)。
fn trim_trailing_slashes(name: &[u8]) -> &[u8] {
    let mut len = name.len();
    if len > 2 && name[len - 1] == b'/' {
        while len > 1 && name[len - 2] == b'/' {
            len -= 1;
        }
    }
    &name[..len]
}

/// コマンドラインの各ファイルを処理する (GNU の `process_files`)。すべて成功したら真。
pub fn process_files(chmod: &mut Chmod, files: &[OsString]) -> bool {
    let max_open = if chmod.recurse() {
        max_open_dirs()
    } else {
        MAX_OPEN_DIRS
    };
    let mut walker = Walker {
        chmod,
        path: Vec::new(),
        frames: Vec::new(),
        open_count: 0,
        max_open,
        closed_below: 0,
        ancestors: HashSet::new(),
        name_buf: Vec::new(),
        ok: true,
    };
    for file in files {
        let name = trim_trailing_slashes(file.as_bytes());
        if walker.root(name).is_err() {
            return false;
        }
    }
    walker.ok
}

impl Walker<'_> {
    /// コマンドラインのファイル `name` を処理する。
    fn root(&mut self, name: &[u8]) -> Result<(), Abort> {
        self.path.clear();
        self.path.extend_from_slice(name);
        // コマンドラインの引数に NUL は含まれない
        let cname = CString::new(name).map_err(|_| Abort)?;
        let info = match stat_at(libc::AT_FDCWD, &cname, true) {
            Ok(m) => Info::Stat(m),
            Err(e) => {
                if e.raw_os_error() == Some(libc::ENOENT)
                    && stat_at(libc::AT_FDCWD, &cname, false).is_ok()
                {
                    Info::DanglingSymlink
                } else {
                    Info::NoStat(e)
                }
            }
        };
        let meta = match info {
            Info::Stat(m) => Some(m),
            _ => None,
        };
        let mut ops = AtOps {
            dirfd: libc::AT_FDCWD,
            name: &cname,
            nofollow: false,
        };
        let visit = self.chmod.visit(&self.path, info, &mut ops);
        self.ok &= visit.ok;
        if let (true, Some(m)) = (visit.descend, meta) {
            self.enter(libc::AT_FDCWD, &cname, m, false);
            self.walk()?;
        }
        Ok(())
    }

    /// 最も深いフレーム (処理中のディレクトリ) より浅いフレームのうち、閉じてよいものを
    /// 浅い順に 1 つ閉じる。閉じたら真。
    fn evict_one(&mut self) -> bool {
        let top = self.frames.len().saturating_sub(1);
        for i in self.closed_below..top {
            let frame = &mut self.frames[i];
            let closed = matches!(frame.handle, Handle::Closed);
            if !closed && !frame.evictable() {
                // 続きを読むフレームは閉じられない
                continue;
            }
            if i == self.closed_below {
                self.closed_below += 1;
            }
            if !closed {
                frame.handle = Handle::Closed;
                self.open_count -= 1;
                return true;
            }
        }
        false
    }

    /// `path` のディレクトリ (`dirfd` からの相対名 `name`) を開いて、フレームを積む。
    /// 開けなければ `cannot read directory` を表示する。
    fn enter(&mut self, dirfd: libc::c_int, name: &CStr, meta: Meta, nofollow: bool) {
        if self.open_count >= self.max_open {
            self.evict_one();
        }
        let mut opened = open_dir(dirfd, name, nofollow);
        // 記述子が足りなければ、閉じてよい祖先をすべて閉じて開き直す
        if opened.as_ref().is_err_and(is_fd_exhausted) {
            let mut evicted = false;
            while self.evict_one() {
                evicted = true;
            }
            if evicted {
                opened = open_dir(dirfd, name, nofollow);
            }
        }
        let dir = match opened.and_then(fdopendir) {
            Ok(dir) => dir,
            Err(e) => {
                let visit = self
                    .chmod
                    .visit(&self.path, Info::DirNotRead(e), &mut NoOps);
                self.ok &= visit.ok;
                return;
            }
        };
        let handle = Handle::Stream(dir);
        let (batch, mut read_error) = read_batch(dir);
        if batch.entries.is_empty() {
            if let Some(e) = read_error.take() {
                // 1 項目も読めずに失敗した (fts の `FTS_DNR`)
                drop(handle);
                let visit = self
                    .chmod
                    .visit(&self.path, Info::DirNotRead(e), &mut NoOps);
                self.ok &= visit.ok;
                return;
            }
        }
        self.ancestors.insert((meta.dev, meta.ino));
        self.open_count += 1;
        self.frames.push(Frame {
            handle,
            batch,
            next: 0,
            path_len: self.path.len(),
            dev: meta.dev,
            ino: meta.ino,
            read_error,
        });
    }

    /// 積んだフレームが無くなるまで走査する。
    fn walk(&mut self) -> Result<(), Abort> {
        while let Some(top) = self.frames.last_mut() {
            if top.next == top.batch.entries.len() {
                if let (true, None, Handle::Stream(dir)) =
                    (top.batch.more, &top.read_error, &top.handle)
                {
                    // 続きを読む (fts の continue_readdir。失敗は `FTS_ERR` として後で表示する)
                    let (batch, read_error) = read_batch(*dir);
                    top.batch = batch;
                    top.next = 0;
                    top.read_error = read_error;
                    continue;
                }
                self.leave()?;
                continue;
            }
            let (start, len) = top.batch.entries[top.next];
            top.next += 1;
            let dirfd = top.handle.fd().expect("最も深いフレームは開いている");
            // 表示用の名前は `ディレクトリ/名前` (ディレクトリの名前の末尾の `/` は 1 つだけ除く)
            let base = top.path_len - usize::from(self.path[top.path_len - 1] == b'/');
            self.path.truncate(base);
            self.path.push(b'/');
            self.path
                .extend_from_slice(&top.batch.names[start..start + len]);
            // フレームの名前を借りたまま self を使えないため、名前を (NUL ごと) 作業領域へ写す
            let mut buf = std::mem::take(&mut self.name_buf);
            buf.clear();
            buf.extend_from_slice(&top.batch.names[start..=start + len]);
            let name = CStr::from_bytes_with_nul(&buf).map_err(|_| Abort)?;
            let info = match stat_at(dirfd, name, false) {
                Ok(m) if s_isdir(m.mode) && self.ancestors.contains(&(m.dev, m.ino)) => Info::Cycle,
                Ok(m) => Info::Stat(m),
                Err(e) => Info::NoStat(e),
            };
            let meta = match info {
                Info::Stat(m) => Some(m),
                _ => None,
            };
            let mut ops = AtOps {
                dirfd,
                name,
                nofollow: true,
            };
            let visit = self.chmod.visit(&self.path, info, &mut ops);
            self.ok &= visit.ok;
            if let (true, Some(m)) = (visit.descend, meta) {
                self.enter(dirfd, name, m, true);
            }
            self.name_buf = buf;
        }
        Ok(())
    }

    /// 最も深いフレームを処理し終えて、親へ戻る。
    fn leave(&mut self) -> Result<(), Abort> {
        let mut frame = self.frames.pop().expect("フレームがある");
        // 最も深いフレームは閉じない (evict_one の対象外) ので、開いている
        self.open_count -= 1;
        self.closed_below = self.closed_below.min(self.frames.len());
        self.ancestors.remove(&(frame.dev, frame.ino));
        if let Some(e) = frame.read_error.take() {
            self.path.truncate(frame.path_len);
            let visit = self.chmod.visit(&self.path, Info::Error(e), &mut NoOps);
            self.ok &= visit.ok;
        }
        let Some(parent) = self.frames.last() else {
            return Ok(());
        };
        if !matches!(parent.handle, Handle::Closed) {
            return Ok(());
        }
        // 親の記述子を閉じていたので、子から `..` を開き直す
        let (parent_dev, parent_ino) = (parent.dev, parent.ino);
        let child_fd = frame.handle.fd().expect("最も深いフレームは開いている");
        let reopened = open_dir(child_fd, c"..", false).and_then(|fd| {
            let m = stat_fd(fd.as_raw_fd())?;
            if (m.dev, m.ino) == (parent_dev, parent_ino) {
                Ok(fd)
            } else {
                Err(io::Error::from_raw_os_error(libc::ENOENT))
            }
        });
        drop(frame);
        match reopened {
            Ok(fd) => {
                let depth = self.frames.len();
                self.frames[depth - 1].handle = Handle::Fd(fd);
                self.open_count += 1;
                self.closed_below = self.closed_below.min(depth - 1);
                Ok(())
            }
            Err(e) => {
                self.chmod.report_unless_silent(format!(
                    "fts_read failed: {}",
                    fsh_common::io_error_message(&e)
                ));
                self.ok = false;
                Err(Abort)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chmod_nofollow_does_not_follow_symlinks() {
        let dir = std::env::temp_dir().join(format!("fsh-chmod-nofollow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("f");
        std::fs::write(&file, "").unwrap();
        std::os::unix::fs::symlink("f", dir.join("l")).unwrap();
        let fd = open_dir(
            libc::AT_FDCWD,
            &CString::new(dir.as_os_str().as_bytes()).unwrap(),
            false,
        )
        .unwrap();
        let mode_of = |p: &std::path::Path| {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata(p).unwrap().mode() & 0o7777
        };
        chmod_nofollow(fd.as_raw_fd(), c"f", 0o600).unwrap();
        assert_eq!(mode_of(&file), 0o600);
        // リンクの参照先は変えない (Linux では失敗、macOS ではリンク自体を変える)
        let r = chmod_nofollow(fd.as_raw_fd(), c"l", 0o644);
        #[cfg(target_os = "linux")]
        assert_eq!(r.unwrap_err().raw_os_error(), Some(libc::EOPNOTSUPP));
        #[cfg(not(target_os = "linux"))]
        let _ = r;
        assert_eq!(mode_of(&file), 0o600);
        drop(fd);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn trims_trailing_slashes() {
        assert_eq!(trim_trailing_slashes(b"d///"), b"d/");
        assert_eq!(trim_trailing_slashes(b"d/"), b"d/");
        assert_eq!(trim_trailing_slashes(b"//"), b"//");
        assert_eq!(trim_trailing_slashes(b"///"), b"/");
        assert_eq!(trim_trailing_slashes(b""), b"");
    }
}
