//! 走査の Unix の実装 (ディレクトリの記述子からの相対名で `fstatat`・`openat` する)。

use std::collections::HashSet;
use std::ffi::{CStr, CString, OsStr};
use std::fmt;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::ptr::NonNull;

use super::{trim_trailing_slashes, Action, DevIno, Follow, Info, Options, WalkError};
use crate::filemode::{s_isdir, S_IFMT};

// 32bit の glibc では、libc クレートの `fstatat`・`readdir`・`openat` は LFS でない版に結び付き、
// i-node 番号が 32bit に収まらない項目で `EOVERFLOW` になる。GNU と同じく 64bit 版を使う
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
use libc::{dirent, fstat, fstatat, openat, readdir, stat as stat_t};
#[cfg(all(target_os = "linux", target_env = "gnu"))]
use libc::{
    dirent64 as dirent, fstat64 as fstat, fstatat64 as fstatat, openat64 as openat,
    readdir64 as readdir, stat64 as stat_t,
};

/// `stat` の結果の C の構造体 (32bit の glibc では `struct stat64`、それ以外では `struct stat`)。
pub type RawStat = stat_t;

/// 同時に開いておくディレクトリの数の上限 (`RLIMIT_NOFILE` が小さければさらに減らす)。
const MAX_OPEN_DIRS: usize = 64;

/// fts の `FTS_MAX_READDIR_ENTRIES` (一度に読む項目の数)。
const MAX_READDIR_ENTRIES: usize = 100_000;

/// fts の `FTS_INODE_SORT_DIR_ENTRIES_THRESHOLD` (これを超えたら i-node 番号の順に並べる)。
const INODE_SORT_THRESHOLD: usize = 10_000;

/// ディレクトリを開くときのフラグ (gnulib の `opendirat`)。
const DIR_FLAGS: libc::c_int =
    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOCTTY | libc::O_NONBLOCK | libc::O_CLOEXEC;

/// `stat` の結果 (fts の `fts_statp`)。
#[derive(Clone, Copy)]
pub struct Stat(RawStat);

#[expect(
    clippy::unnecessary_cast,
    reason = "stat の各メンバーの型はプラットフォームで異なる"
)]
impl Stat {
    /// すべて 0 の値 (`stat` の結果を書き込む領域の初期値)。
    fn zeroed() -> Stat {
        // SAFETY: stat は整数 (と整数の配列の予約領域) だけの C の構造体で、すべて 0 の
        // ビット列は有効な値。
        Stat(unsafe { std::mem::zeroed() })
    }

    /// `st_mode` (種類のビットを含む)。
    #[must_use]
    pub fn mode(&self) -> u32 {
        self.0.st_mode as u32
    }

    /// `st_dev`。
    #[must_use]
    pub fn dev(&self) -> u64 {
        self.0.st_dev as u64
    }

    /// `st_ino`。
    #[must_use]
    pub fn ino(&self) -> u64 {
        self.0.st_ino as u64
    }

    /// デバイスと i-node 番号の組。
    #[must_use]
    pub fn dev_ino(&self) -> DevIno {
        DevIno {
            dev: self.dev(),
            ino: self.ino(),
        }
    }

    /// `st_nlink`。
    #[must_use]
    pub fn nlink(&self) -> u64 {
        self.0.st_nlink as u64
    }

    /// `st_uid`。
    #[must_use]
    pub fn uid(&self) -> u32 {
        self.0.st_uid as u32
    }

    /// `st_gid`。
    #[must_use]
    pub fn gid(&self) -> u32 {
        self.0.st_gid as u32
    }

    /// `st_size`。
    #[must_use]
    pub fn size(&self) -> i64 {
        self.0.st_size as i64
    }

    /// `st_blocks` (512 バイト単位)。
    #[must_use]
    pub fn blocks(&self) -> u64 {
        self.0.st_blocks as u64
    }

    /// C の構造体 (時刻など、ここに無いメンバーを読む)。
    #[must_use]
    pub fn as_raw(&self) -> &RawStat {
        &self.0
    }
}

impl fmt::Debug for Stat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stat")
            .field("mode", &format_args!("{:o}", self.mode()))
            .field("dev", &self.dev())
            .field("ino", &self.ino())
            .field("nlink", &self.nlink())
            .field("size", &self.size())
            .finish_non_exhaustive()
    }
}

/// `dirfd` からの相対名 `name` をシンボリックリンクを辿って `stat` する (`fstatat (dirfd, name,
/// 0)`)。`dirfd` は `libc::AT_FDCWD` でもよい。
///
/// # Errors
///
/// `fstatat` が失敗した場合 (その `errno`)。
pub fn stat_at(dirfd: RawFd, name: &CStr) -> io::Result<Stat> {
    let mut st = Stat::zeroed();
    stat_into(dirfd, name, true, &mut st)?;
    Ok(st)
}

/// `dirfd` からの相対名 `name` をシンボリックリンクを辿らずに `stat` する
/// (`fstatat (dirfd, name, AT_SYMLINK_NOFOLLOW)`)。`dirfd` は `libc::AT_FDCWD` でもよい。
///
/// # Errors
///
/// `fstatat` が失敗した場合 (その `errno`)。
pub fn lstat_at(dirfd: RawFd, name: &CStr) -> io::Result<Stat> {
    let mut st = Stat::zeroed();
    stat_into(dirfd, name, false, &mut st)?;
    Ok(st)
}

/// [`stat_at`] (`follow` が真)・[`lstat_at`] の結果を `st` に書く (走査では項目ごとに
/// 144 バイトほどの構造体を写さないよう、1 つの領域を使い回す)。失敗したときの `st` の内容は
/// 不定 (有効な値のまま)。
fn stat_into(dirfd: RawFd, name: &CStr, follow: bool, st: &mut Stat) -> io::Result<()> {
    let flags = if follow { 0 } else { libc::AT_SYMLINK_NOFOLLOW };
    // SAFETY: name は NUL で終わる有効な文字列で、st.0 は stat_t の書き込み可能な領域。
    if unsafe { fstatat(dirfd, name.as_ptr(), &mut st.0, flags) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// 記述子 `fd` を `fstat` する。
pub(crate) fn stat_fd(fd: RawFd) -> io::Result<Stat> {
    let mut st = std::mem::MaybeUninit::<stat_t>::uninit();
    // SAFETY: fd は呼び出し側が所有する有効な記述子で、st は stat_t の大きさの書き込み可能な領域。
    if unsafe { fstat(fd, st.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstat が成功したので st は初期化されている。
    Ok(Stat(unsafe { st.assume_init() }))
}

/// `dirfd` からの相対名 `name` を `stat` して種類を決める (fts の `fts_stat`)。`follow` なら
/// シンボリックリンクを辿り、参照先が無ければ `lstat` の結果で [`Info::DanglingSymlink`]。
/// 結果は `st` に書き、書けたかを返す。
fn stat_entry(dirfd: RawFd, name: &CStr, follow: bool, st: &mut Stat) -> (Info, bool) {
    match stat_into(dirfd, name, follow, st) {
        Ok(()) if s_isdir(st.mode()) => (Info::Dir, true),
        Ok(()) => (Info::File, true),
        Err(e) => {
            if follow
                && e.raw_os_error() == Some(libc::ENOENT)
                && stat_into(dirfd, name, false, st).is_ok()
            {
                return (Info::DanglingSymlink, true);
            }
            (Info::NoStat(e), false)
        }
    }
}

/// 訪問した項目 (fts の `FTSENT`)。クロージャに渡される。
pub struct Entry<'a> {
    path: &'a [u8],
    dirfd: RawFd,
    name: &'a CStr,
    level: usize,
    info: Info,
    /// `stat` の結果 (`has_stat` のときだけ有効。走査側の領域を使い回す)。
    stat: &'a mut Stat,
    has_stat: bool,
    /// [`Info::NoStatNeeded`] のときの `d_type` から求めた種類のビット。
    dtype_mode: u32,
    /// [`Entry::restat`] でシンボリックリンクを辿るか。
    follow: bool,
    root_dev: u64,
    /// 走査中の祖先の (デバイス, i-node) ([`Entry::restat`] の輪の検出に使う)。
    ancestors: &'a HashSet<(u64, u64)>,
}

impl<'a> Entry<'a> {
    /// 表示用の名前 (fts の `fts_path`。コマンドラインのファイルの名前に `/名前` を続けたもの)。
    /// 訪問の間 (クロージャの中) だけ有効で、`Entry` を可変で借りている間も使える。
    #[must_use]
    pub fn path(&self) -> &'a [u8] {
        self.path
    }

    /// [`Entry::name`] の起点のディレクトリの記述子 (fts の `fts_cwd_fd`)。コマンドラインの
    /// ファイルでは `libc::AT_FDCWD`。訪問の間だけ有効 (閉じてはいけない)。
    #[must_use]
    pub fn dir_fd(&self) -> RawFd {
        self.dirfd
    }

    /// [`Entry::dir_fd`] からの相対名 (fts の `fts_accpath`)。コマンドラインのファイルでは
    /// (末尾の `/` を整えた) その名前。
    #[must_use]
    pub fn name(&self) -> &'a CStr {
        self.name
    }

    /// 深さ (fts の `fts_level`。コマンドラインのファイルは 0)。
    #[must_use]
    pub fn level(&self) -> usize {
        self.level
    }

    /// 種類 (fts の `fts_info`)。
    #[must_use]
    pub fn info(&self) -> &Info {
        &self.info
    }

    /// `stat` の結果。[`Info::NoStat`]・[`Info::NoStatNeeded`] では `None`。
    /// [`Info::DanglingSymlink`] ではリンク自体の、post-order の訪問では pre-order のときの結果。
    #[must_use]
    pub fn stat(&self) -> Option<&Stat> {
        self.has_stat.then_some(&*self.stat)
    }

    /// 種類のビット (`st_mode & S_IFMT`)。[`Info::NoStatNeeded`] では `d_type` から求めたもの
    /// (fts の `set_stat_type`)。わからなければ `None`。
    #[must_use]
    pub fn file_type(&self) -> Option<u32> {
        match (self.stat(), &self.info) {
            (Some(st), _) => Some(st.mode() & S_IFMT),
            (None, Info::NoStatNeeded) => Some(self.dtype_mode),
            _ => None,
        }
    }

    /// 処理中のコマンドラインのディレクトリのデバイス番号 (fts の `fts_dev`)。rm・du が
    /// `xdev` で別のデバイスのディレクトリを判定するのに使う。
    #[must_use]
    pub fn root_dev(&self) -> u64 {
        self.root_dev
    }

    /// `stat` し直して [`Entry::info`]・[`Entry::stat`] を更新する (fts の `FTS_AGAIN`)。
    /// シンボリックリンクを辿るかは最初の `stat` と同じ。chown が `FTS_NS` のコマンドラインの
    /// ファイルを、du が [`Info::NoStatNeeded`] の項目を `stat` するのに使う。ディレクトリに
    /// なった場合は、最初の `stat` と同じく祖先と比べて輪なら [`Info::Cycle`] にする。
    pub fn restat(&mut self) {
        let (mut info, has_stat) = stat_entry(self.dirfd, self.name, self.follow, self.stat);
        if matches!(info, Info::Dir) && self.ancestors.contains(&(self.stat.dev(), self.stat.ino()))
        {
            info = Info::Cycle;
        }
        self.info = info;
        self.has_stat = has_stat;
    }
}

impl fmt::Debug for Entry<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("path", &String::from_utf8_lossy(self.path))
            .field("name", &self.name)
            .field("level", &self.level)
            .field("info", &self.info)
            .field("stat", &self.stat())
            .finish_non_exhaustive()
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
    fn fd(&self) -> Option<RawFd> {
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
    /// 各項目の `names` での (開始位置, NUL を除く長さ, `d_type`)。処理する順に並べる。
    entries: Vec<(usize, usize, u8)>,
    /// 続きがある (`MAX_READDIR_ENTRIES` 件で読むのを止めた)。
    more: bool,
}

/// 走査中のディレクトリ。`frames` での位置がその深さ。
struct Frame {
    handle: Handle,
    batch: Batch,
    /// 次に処理する項目。
    next: usize,
    /// このディレクトリの表示用の名前の長さ (走査中の `path` の先頭がこの名前)。
    path_len: usize,
    /// 親の記述子からの相対名 (post-order の訪問に使う)。
    name: CString,
    stat: Stat,
    /// 読み込みの途中で失敗した (fts の `FTS_ERR`。読めた項目を処理した後で訪れる)。
    read_error: Option<io::Error>,
    /// `ancestors` に入れたか (同じものが既にあれば入れず、出るときにも消さない)。
    in_ancestors: bool,
    /// シンボリックリンクを辿って入った ([`Follow::Logical`] の木の中のディレクトリだけ)。
    /// その `..` は親のフレームとは限らないので、親を開き直すときは名前で開く。
    via_link: bool,
}

impl Frame {
    /// 記述子の数を抑えるために閉じてよいか (開いていて、続きを読む必要が無い)。
    fn evictable(&self) -> bool {
        !matches!(self.handle, Handle::Closed) && !self.batch.more
    }
}

/// errno を 0 にする (`readdir` の終わりとエラーを区別するため)。
fn clear_errno() {
    #[cfg(target_os = "linux")]
    // SAFETY: __errno_location はこのスレッドの errno への有効なポインタを返す。
    unsafe {
        *libc::__errno_location() = 0;
    }
    #[cfg(any(
        target_vendor = "apple",
        target_os = "freebsd",
        target_os = "dragonfly"
    ))]
    // SAFETY: __error はこのスレッドの errno への有効なポインタを返す。
    unsafe {
        *libc::__error() = 0;
    }
    #[cfg(any(target_os = "android", target_os = "netbsd", target_os = "openbsd"))]
    // SAFETY: __errno はこのスレッドの errno への有効なポインタを返す。
    unsafe {
        *libc::__errno() = 0;
    }
}

// errno を 0 にする方法がわからない Unix では、readdir の終わりとエラーを区別できない
#[cfg(not(any(
    target_os = "linux",
    target_vendor = "apple",
    target_os = "freebsd",
    target_os = "dragonfly",
    target_os = "android",
    target_os = "netbsd",
    target_os = "openbsd"
)))]
compile_error!("fts: このターゲットで errno を 0 にする方法 (clear_errno) を追加すること");

/// ディレクトリの項目を i-node 番号の順に並べると速くなりうるか (gnulib の
/// `dirent_inode_sort_may_be_useful`。tmpfs・NFS・CIFS では並べない)。
fn inode_sort_may_be_useful(fd: RawFd) -> bool {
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
    // (開始位置, 長さ, d_type, i-node 番号)
    let mut items: Vec<(usize, usize, u8, u64)> = Vec::new();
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
        let (name, ino, dtype) = unsafe {
            (
                CStr::from_ptr((*ent).d_name.as_ptr()).to_bytes(),
                (*ent).d_ino,
                (*ent).d_type,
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
        items.push((start, name.len(), dtype, ino as u64));
        if items.len() >= MAX_READDIR_ENTRIES {
            // 続きは、この区切りを処理し終えてから読む (fts と同じ)
            batch.more = true;
            break;
        }
    }
    // SAFETY: dir は closedir するまで有効な DIR。
    let fd = unsafe { libc::dirfd(dir.as_ptr()) };
    if items.len() > INODE_SORT_THRESHOLD && inode_sort_may_be_useful(fd) {
        items.sort_by_key(|&(_, _, _, ino)| ino);
    }
    batch.entries = items.into_iter().map(|(s, l, t, _)| (s, l, t)).collect();
    (batch, error)
}

/// `dirfd` からの相対名 `name` のディレクトリを開く。
fn open_dir(dirfd: RawFd, name: &CStr, nofollow: bool) -> io::Result<OwnedFd> {
    let flags = DIR_FLAGS | if nofollow { libc::O_NOFOLLOW } else { 0 };
    // SAFETY: name は NUL で終わる有効な文字列。
    let fd = unsafe { openat(dirfd, name.as_ptr(), flags) };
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

#[cfg(test)]
thread_local! {
    /// テストで開いておくディレクトリの数の上限を小さくする (プロセス全体の `setrlimit` を
    /// 避けるため、スレッドごと)。
    pub(super) static TEST_MAX_OPEN: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
    /// テストで数える、閉じた親を開き直した方法 ([`ReopenCounts`])。
    pub(super) static TEST_REOPEN: std::cell::Cell<ReopenCounts> =
        const { std::cell::Cell::new(ReopenCounts { dotdot: 0, by_name: 0, fallback: 0 }) };
}

/// 閉じた親を開き直した回数 (テスト用)。
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ReopenCounts {
    /// 子から `..` を開いた。
    pub dotdot: usize,
    /// 名前で 1 段開いた。
    pub by_name: usize,
    /// [`Follow::Logical`] で `..` が親でなく、名前で開き直した。
    pub fallback: usize,
}

#[cfg(test)]
fn count_reopen(f: impl FnOnce(&mut ReopenCounts)) {
    TEST_REOPEN.with(|c| {
        let mut v = c.get();
        f(&mut v);
        c.set(v);
    });
}

/// 開いた記述子 `fd` のデバイスと i-node 番号が `stat` と同じなら `fd` を返す (違えば `ENOENT`)。
fn check_dev_ino(fd: OwnedFd, stat: &Stat) -> io::Result<OwnedFd> {
    let st = stat_fd(fd.as_raw_fd())?;
    if (st.dev(), st.ino()) == (stat.dev(), stat.ino()) {
        Ok(fd)
    } else {
        Err(io::Error::from_raw_os_error(libc::ENOENT))
    }
}

/// `d_type` を種類のビットにする (`DTTOIF`)。
fn dtype_mode(dtype: u8) -> u32 {
    u32::from(dtype) << 12
}

/// コマンドラインの各ファイル `roots` とその下の木を走査し、項目ごとに `visit` を呼ぶ
/// (GNU の `fts_open` と `fts_read` のループ)。順序と扱いはモジュールの説明を参照。
///
/// # Errors
///
/// 閉じた祖先のディレクトリへ戻れなかった (`..` を開けない、デバイス・i-node 番号が変わった)
/// 場合。走査はそこで止まる (GNU の `fts_read failed`)。個々のファイルのエラーは
/// [`Info`] として `visit` に渡し、ここでは返さない。
pub fn walk<I, F>(roots: I, opts: &Options, visit: F) -> Result<(), WalkError>
where
    I: IntoIterator,
    I::Item: AsRef<OsStr>,
    F: FnMut(&mut Entry<'_>) -> Action,
{
    let mut walker = Walker {
        opts: *opts,
        visit,
        path: Vec::new(),
        frames: Vec::new(),
        open_count: 0,
        max_open: None,
        closed_below: 0,
        ancestors: HashSet::new(),
        name_buf: Vec::new(),
        root_dev: 0,
        st: Stat::zeroed(),
    };
    for root in roots {
        let name = trim_trailing_slashes(root.as_ref().as_bytes());
        walker.root(name)?;
    }
    Ok(())
}

/// 走査の状態。
struct Walker<F> {
    opts: Options,
    visit: F,
    /// 表示用の名前 (fts の `fts_path`)。
    path: Vec<u8>,
    frames: Vec<Frame>,
    /// 開いているフレームの数。
    open_count: usize,
    /// 同時に開いておくフレームの数の上限 (最初にディレクトリを開くときに決める)。
    max_open: Option<usize>,
    /// これより浅いフレームはすべて閉じている (閉じるフレームを探し始める位置)。
    closed_below: usize,
    /// 走査中のディレクトリの祖先の (デバイス, i-node)。輪の検出に使う。
    ancestors: HashSet<(u64, u64)>,
    /// 項目の名前 (NUL 終端) を写しておく作業領域。
    name_buf: Vec<u8>,
    /// 処理中のコマンドラインのディレクトリのデバイス番号 (fts の `fts_dev`)。
    root_dev: u64,
    /// 訪問中の項目の `stat` の結果 ([`Entry::stat`] が指す)。
    st: Stat,
}

impl<F: FnMut(&mut Entry<'_>) -> Action> Walker<F> {
    /// 深さ `level` の項目の `stat` でシンボリックリンクを辿るか (fts の `fts_stat`)。
    fn follow_at(&self, level: usize) -> bool {
        match self.opts.follow {
            Follow::Physical => false,
            Follow::CommandLine => level == 0,
            Follow::Logical => true,
        }
    }

    /// 深さ `level` のディレクトリを `O_NOFOLLOW` で開くか (fts の `fts_opendir`)。
    fn open_nofollow_at(&self, level: usize) -> bool {
        match self.opts.follow {
            Follow::Physical => true,
            Follow::CommandLine => level > 0,
            Follow::Logical => false,
        }
    }

    /// クロージャを呼んで、その戻り値と (`restat` で変わりうる) 種類・`stat` の結果が有効かを
    /// 返す。`stat` の結果は `self.st` (`has_stat` が真なら有効)。
    #[expect(clippy::too_many_arguments, reason = "Entry の各メンバー")]
    fn call(
        &mut self,
        dirfd: RawFd,
        name: &CStr,
        level: usize,
        info: Info,
        has_stat: bool,
        dtype_mode: u32,
        follow: bool,
    ) -> (Action, Info, bool) {
        let mut ent = Entry {
            path: &self.path,
            dirfd,
            name,
            level,
            info,
            stat: &mut self.st,
            has_stat,
            dtype_mode,
            follow,
            root_dev: self.root_dev,
            ancestors: &self.ancestors,
        };
        let action = (self.visit)(&mut ent);
        (action, ent.info, ent.has_stat)
    }

    /// post-order の訪問 (ディレクトリの `stat` の結果 `stat` を渡す)。
    fn call_post(&mut self, dirfd: RawFd, name: &CStr, level: usize, info: Info, stat: Stat) {
        self.st = stat;
        let follow = self.follow_at(level);
        self.call(dirfd, name, level, info, true, 0, follow);
    }

    /// コマンドラインのファイル `name` を処理する。
    fn root(&mut self, name: &[u8]) -> Result<(), WalkError> {
        self.path.clear();
        self.path.extend_from_slice(name);
        let follow = self.follow_at(0);
        let Ok(cname) = CString::new(name) else {
            // NUL を含む名前 (コマンドラインの引数には現れない)
            let e = io::Error::from_raw_os_error(libc::EINVAL);
            self.call(libc::AT_FDCWD, c"", 0, Info::NoStat(e), false, 0, follow);
            return Ok(());
        };
        let (info, has_stat) = stat_entry(libc::AT_FDCWD, &cname, follow, &mut self.st);
        if matches!(info, Info::Dir) {
            self.root_dev = self.st.dev();
        }
        let (action, info, has_stat) =
            self.call(libc::AT_FDCWD, &cname, 0, info, has_stat, 0, follow);
        if let (Action::Continue, Info::Dir, true) = (action, &info, has_stat) {
            // restat でディレクトリになった場合も、ここで記録する
            let st = self.st;
            self.root_dev = st.dev();
            // コマンドラインのファイルの親はフレームではないので、via_link は使わない
            self.enter(libc::AT_FDCWD, &cname, 0, st, false);
            self.walk_frames()?;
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

    /// 同時に開いておくフレームの数の上限 (最初に呼ばれたときに決める)。
    fn max_open(&mut self) -> usize {
        let max_open = *self.max_open.get_or_insert_with(max_open_dirs);
        #[cfg(test)]
        let max_open = TEST_MAX_OPEN.with(std::cell::Cell::get).unwrap_or(max_open);
        max_open
    }

    /// `path` のディレクトリ (`dirfd` からの相対名 `name`、深さ `level`) を開いて、フレームを積む。
    /// `via_link` はシンボリックリンクを辿って入ったか ([`Frame::via_link`])。
    /// 開けなければ [`Info::DirNotRead`] で訪れる。
    fn enter(&mut self, dirfd: RawFd, name: &CStr, level: usize, stat: Stat, via_link: bool) {
        if self.open_count >= self.max_open() {
            self.evict_one();
        }
        let nofollow = self.open_nofollow_at(level);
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
                self.call_post(dirfd, name, level, Info::DirNotRead(e), stat);
                return;
            }
        };
        let handle = Handle::Stream(dir);
        let (batch, mut read_error) = read_batch(dir);
        if batch.entries.is_empty() {
            if let Some(e) = read_error.take() {
                // 1 項目も読めずに失敗した (fts の `FTS_DNR`)
                drop(handle);
                self.call_post(dirfd, name, level, Info::DirNotRead(e), stat);
                return;
            }
        }
        // 輪は stat・restat の時点で Cycle にしているので、通常は必ず入る。万一既にあっても
        // (stat の後に木が変わった等)、祖先の記録を消さないよう、入れたものだけを出るときに消す
        let in_ancestors = self.ancestors.insert((stat.dev(), stat.ino()));
        self.open_count += 1;
        self.frames.push(Frame {
            handle,
            batch,
            next: 0,
            path_len: self.path.len(),
            name: name.to_owned(),
            stat,
            read_error,
            in_ancestors,
            via_link,
        });
    }

    /// 積んだフレームが無くなるまで走査する。
    fn walk_frames(&mut self) -> Result<(), WalkError> {
        let opts = self.opts;
        while let Some(top) = self.frames.last_mut() {
            if top.next == top.batch.entries.len() {
                if let (true, None, Handle::Stream(dir)) =
                    (top.batch.more, &top.read_error, &top.handle)
                {
                    // 続きを読む (fts の continue_readdir。失敗は `FTS_ERR` として後で訪れる)
                    let (batch, read_error) = read_batch(*dir);
                    top.batch = batch;
                    top.next = 0;
                    top.read_error = read_error;
                    continue;
                }
                self.leave()?;
                continue;
            }
            let (start, len, dtype) = top.batch.entries[top.next];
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
            let name =
                CStr::from_bytes_with_nul(&buf).expect("名前は NUL で終わり、途中に NUL は無い");
            let level = self.frames.len();
            let follow = self.follow_at(level);
            // FTS_NOSTAT: d_type でディレクトリでない (辿るならシンボリックリンクでもない) とわかれば
            // stat しない
            let skip_stat = opts.nostat
                && dtype != libc::DT_UNKNOWN
                && dtype != libc::DT_DIR
                && (opts.follow != Follow::Logical || dtype != libc::DT_LNK);
            let (info, has_stat, mode) = if skip_stat {
                (Info::NoStatNeeded, false, dtype_mode(dtype))
            } else {
                let (mut info, has_stat) = stat_entry(dirfd, name, follow, &mut self.st);
                if matches!(info, Info::Dir)
                    && self.ancestors.contains(&(self.st.dev(), self.st.ino()))
                {
                    info = Info::Cycle;
                }
                (info, has_stat, 0)
            };
            let (action, info, has_stat) =
                self.call(dirfd, name, level, info, has_stat, mode, follow);
            if let (Action::Continue, Info::Dir, true) = (action, &info, has_stat) {
                let st = self.st;
                if opts.xdev && st.dev() != self.root_dev {
                    // 別のデバイスのディレクトリの中へは進まない (post-order の訪問だけ)
                    if opts.postorder {
                        self.call_post(dirfd, name, level, Info::DirPost, st);
                    }
                } else {
                    // Logical では、シンボリックリンクを辿って入ったかを d_type (わからなければ
                    // lstat) で調べておく (閉じた親へ戻るときに `..` を使えるか)
                    let via_link = opts.follow == Follow::Logical
                        && match dtype {
                            libc::DT_LNK => true,
                            libc::DT_UNKNOWN => lstat_at(dirfd, name)
                                .is_ok_and(|l| crate::filemode::s_islnk(l.mode())),
                            _ => false,
                        };
                    self.enter(dirfd, name, level, st, via_link);
                }
            }
            self.name_buf = buf;
        }
        Ok(())
    }

    /// 最も深いフレームを処理し終えて親へ戻り、post-order の訪問をする。
    fn leave(&mut self) -> Result<(), WalkError> {
        let Frame {
            handle,
            path_len,
            name,
            stat,
            read_error,
            in_ancestors,
            via_link,
            ..
        } = self.frames.pop().expect("フレームがある");
        // 最も深いフレームは閉じない (evict_one の対象外) ので、開いている
        self.open_count -= 1;
        let level = self.frames.len();
        self.closed_below = self.closed_below.min(level);
        if in_ancestors {
            self.ancestors.remove(&(stat.dev(), stat.ino()));
        }
        // 親の記述子を閉じていたら開き直す (GNU と同じく、post-order の訪問より前に親へ戻る)
        if let Some(parent) = self.frames.last() {
            if matches!(parent.handle, Handle::Closed) {
                let child_fd = handle.fd().expect("最も深いフレームは開いている");
                let parent_path_len = parent.path_len;
                match self.reopen_parent(child_fd, via_link) {
                    Ok(fd) => {
                        self.frames[level - 1].handle = Handle::Fd(fd);
                        self.open_count += 1;
                        self.closed_below = self.closed_below.min(level - 1);
                    }
                    Err(error) => {
                        self.path.truncate(parent_path_len);
                        return Err(WalkError {
                            path: self.path.clone(),
                            error,
                        });
                    }
                }
            }
        }
        drop(handle);
        let info = match read_error {
            Some(e) => Info::Error(e),
            None if self.opts.postorder => Info::DirPost,
            None => return Ok(()),
        };
        self.path.truncate(path_len);
        let dirfd = match self.frames.last() {
            Some(parent) => parent.handle.fd().expect("親は開いている"),
            None => libc::AT_FDCWD,
        };
        self.call_post(dirfd, &name, level, info, stat);
        Ok(())
    }

    /// 閉じていた親 (最も深いフレーム) を開き直す。子の記述子 `child_fd` から `..` を開き、
    /// デバイスと i-node 番号が元と同じか確かめる (違えば `ENOENT`)。
    ///
    /// [`Follow::Logical`] で子がシンボリックリンクを辿って入ったディレクトリ (`child_via_link`)
    /// なら、その `..` は親とは限らないので [`Walker::reopen_by_name`] で開く。`..` が親で
    /// なかった場合 (バインドマウント等) も名前で開き直す。
    fn reopen_parent(&mut self, child_fd: RawFd, child_via_link: bool) -> io::Result<OwnedFd> {
        let parent_index = self.frames.len() - 1;
        let logical = self.opts.follow == Follow::Logical;
        if !(logical && child_via_link) {
            #[cfg(test)]
            count_reopen(|c| c.dotdot += 1);
            let r = open_dir(child_fd, c"..", false)
                .and_then(|fd| check_dev_ino(fd, &self.frames[parent_index].stat));
            if !logical || r.is_ok() {
                return r;
            }
            #[cfg(test)]
            count_reopen(|c| c.fallback += 1);
        }
        self.reopen_by_name(parent_index)
    }

    /// 閉じていたフレーム `target` を、開いている最も近い祖先 (無ければ作業ディレクトリ) から
    /// 閉じた各段の名前 (親からの相対名) で 1 段ずつ開き直し、各段のデバイスと i-node 番号を
    /// 確かめる (表示用の完全な名前は `PATH_MAX` を超えうるので使わない)。
    ///
    /// 途中の段は、開いておく数の上限の範囲 (`budget` 個) で、`target` の側から等間隔に開いたまま
    /// 残す。全段がシンボリックリンクを辿る鎖では親へ戻るたびにここへ来るため、次に開き直すときは
    /// 近くに残した段から始められる (親に近い側だけ、または根元に近い側だけを残すと、次の開き直しが
    /// また遠くから始まり、回数が深さの 2 乗に近くなる)。
    fn reopen_by_name(&mut self, target: usize) -> io::Result<OwnedFd> {
        let base = self.frames[..target]
            .iter()
            .rposition(|f| f.handle.fd().is_some());
        let (first, mut dirfd) = match base {
            Some(i) => (i + 1, self.frames[i].handle.fd().expect("開いている")),
            None => (0, libc::AT_FDCWD),
        };
        // 残す段: target - 1 から step 段おきに budget 個 (開き直す親の分を空けておく)
        let budget = self.max_open().saturating_sub(self.open_count + 1);
        let step = ((target - first) / (budget + 1)).max(1);
        let keep = |i: usize| {
            let d = target - 1 - i;
            d % step == 0 && d / step < budget
        };
        // 途中の段で開いたまま残さなかった記述子 (dirfd が指す)
        let mut owned: Option<OwnedFd> = None;
        for i in first..target {
            #[cfg(test)]
            count_reopen(|c| c.by_name += 1);
            let fd = check_dev_ino(
                open_dir(dirfd, &self.frames[i].name, false)?,
                &self.frames[i].stat,
            )?;
            dirfd = fd.as_raw_fd();
            if keep(i) {
                self.frames[i].handle = Handle::Fd(fd);
                self.open_count += 1;
                self.closed_below = self.closed_below.min(i);
                owned = None;
            } else {
                owned = Some(fd);
            }
        }
        #[cfg(test)]
        count_reopen(|c| c.by_name += 1);
        let fd = open_dir(dirfd, &self.frames[target].name, false)?;
        drop(owned);
        check_dev_ino(fd, &self.frames[target].stat)
    }
}
