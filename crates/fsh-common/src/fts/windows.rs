//! 走査の Windows の実装 (`std::fs` の名前で処理する)。
//!
//! デバイス・i-node 番号が無いため、`xdev` は行わない。`nostat` は無視する。輪の検出は
//! [`Follow::Logical`] のときだけ、`std::fs::canonicalize` した名前を祖先と比べて行う
//! (それ以外ではシンボリックリンクとジャンクションを辿らないので輪にならない)。

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use super::{trim_trailing_slashes, Action, DevIno, Follow, Info, Options, WalkError};
use crate::filemode::{S_IFDIR, S_IFLNK, S_IFMT, S_IFREG};
use crate::osstr;

/// `stat` の結果 (fts の `fts_statp`)。
#[derive(Clone)]
pub struct Stat(std::fs::Metadata);

impl Stat {
    /// 属性から近似したモード (種類のビットを含む)。読み込み専用なら `r--r--r--`
    /// (ディレクトリは `r-xr-xr-x`)、そうでなければ `rw-rw-rw-` (ディレクトリは `rwxrwxrwx`)。
    /// シンボリックリンクは `rwxrwxrwx`。
    #[must_use]
    pub fn mode(&self) -> u32 {
        let ft = self.0.file_type();
        let ro = self.0.permissions().readonly();
        if ft.is_symlink() {
            S_IFLNK | 0o777
        } else if ft.is_dir() {
            S_IFDIR | if ro { 0o555 } else { 0o777 }
        } else {
            S_IFREG | if ro { 0o444 } else { 0o666 }
        }
    }

    /// デバイス番号 (Windows では常に 0)。
    #[must_use]
    pub fn dev(&self) -> u64 {
        0
    }

    /// i-node 番号 (Windows では常に 0)。
    #[must_use]
    pub fn ino(&self) -> u64 {
        0
    }

    /// デバイスと i-node 番号の組 (Windows では常に 0)。
    #[must_use]
    pub fn dev_ino(&self) -> DevIno {
        DevIno { dev: 0, ino: 0 }
    }

    /// ハードリンクの数 (Windows では常に 1)。
    #[must_use]
    pub fn nlink(&self) -> u64 {
        1
    }

    /// 所有者 (Windows では常に 0)。
    #[must_use]
    pub fn uid(&self) -> u32 {
        0
    }

    /// グループ (Windows では常に 0)。
    #[must_use]
    pub fn gid(&self) -> u32 {
        0
    }

    /// 大きさ (バイト)。
    #[must_use]
    pub fn size(&self) -> i64 {
        i64::try_from(self.0.len()).unwrap_or(i64::MAX)
    }

    /// 512 バイト単位のブロック数の近似 (大きさを 512 で切り上げたもの。圧縮・疎なファイルの
    /// 実際の割り当ては反映しない)。
    #[must_use]
    pub fn blocks(&self) -> u64 {
        self.0.len().div_ceil(512)
    }

    /// `std::fs` の属性。
    #[must_use]
    pub fn metadata(&self) -> &std::fs::Metadata {
        &self.0
    }
}

impl From<std::fs::Metadata> for Stat {
    fn from(m: std::fs::Metadata) -> Self {
        Stat(m)
    }
}

impl fmt::Debug for Stat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stat")
            .field("mode", &format_args!("{:o}", self.mode()))
            .field("size", &self.size())
            .finish_non_exhaustive()
    }
}

/// `path` を `stat` して種類を決める (fts の `fts_stat`)。
fn stat_entry(path: &Path, follow: bool) -> (Info, Option<Stat>) {
    let r = if follow {
        std::fs::metadata(path)
    } else {
        std::fs::symlink_metadata(path)
    };
    match r {
        Ok(m) if m.is_dir() => (Info::Dir, Some(Stat(m))),
        Ok(m) => (Info::File, Some(Stat(m))),
        Err(e) => {
            if follow && e.kind() == io::ErrorKind::NotFound {
                if let Ok(m) = std::fs::symlink_metadata(path) {
                    return (Info::DanglingSymlink, Some(Stat(m)));
                }
            }
            (Info::NoStat(e), None)
        }
    }
}

/// 訪問した項目 (fts の `FTSENT`)。クロージャに渡される。
pub struct Entry<'a> {
    path: &'a [u8],
    access: &'a Path,
    level: usize,
    info: Info,
    stat: Option<Stat>,
    follow: bool,
    /// 走査中の祖先の正規化した名前 ([`Follow::Logical`] のときだけ。輪の検出に使う)。
    ancestors: &'a [PathBuf],
    /// [`Follow::Logical`] か (ディレクトリの名前を正規化する)。
    logical: bool,
    /// このディレクトリの正規化した名前 (`logical` のときだけ。中へ進むときに使い回す)。
    canon: Option<PathBuf>,
}

impl<'a> Entry<'a> {
    /// 表示用の名前 (fts の `fts_path`)。
    #[must_use]
    pub fn path(&self) -> &'a [u8] {
        self.path
    }

    /// 処理に使う名前 (fts の `fts_accpath`。コマンドラインのファイルからの完全な名前)。
    #[must_use]
    pub fn access_path(&self) -> &'a Path {
        self.access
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

    /// `stat` の結果。[`Info::NoStat`] では `None`。
    #[must_use]
    pub fn stat(&self) -> Option<&Stat> {
        self.stat.as_ref()
    }

    /// 種類のビット (`st_mode & S_IFMT`)。わからなければ `None`。
    #[must_use]
    pub fn file_type(&self) -> Option<u32> {
        self.stat.as_ref().map(|st| st.mode() & S_IFMT)
    }

    /// 処理中のコマンドラインのディレクトリのデバイス番号 (Windows では常に 0)。
    #[must_use]
    pub fn root_dev(&self) -> u64 {
        0
    }

    /// `stat` し直して [`Entry::info`]・[`Entry::stat`] を更新する (fts の `FTS_AGAIN`)。
    /// ディレクトリになった場合は、最初の `stat` と同じく祖先と比べて輪なら [`Info::Cycle`]。
    pub fn restat(&mut self) {
        let (info, stat) = stat_entry(self.access, self.follow);
        (self.info, self.canon) = check_cycle(info, self.access, self.ancestors, self.logical);
        self.stat = stat;
    }
}

impl fmt::Debug for Entry<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("path", &String::from_utf8_lossy(self.path))
            .field("level", &self.level)
            .field("info", &self.info)
            .field("stat", &self.stat)
            .finish_non_exhaustive()
    }
}

/// [`Follow::Logical`] (`logical`) で `info` がディレクトリなら、`path` を正規化して祖先
/// `ancestors` (正規化した名前) と比べ、同じなら [`Info::Cycle`] にする。正規化した名前も返す
/// (中へ進むときに祖先として積む。正規化できなければ `None`)。
fn check_cycle(
    info: Info,
    path: &Path,
    ancestors: &[PathBuf],
    logical: bool,
) -> (Info, Option<PathBuf>) {
    if !logical || !matches!(info, Info::Dir) {
        return (info, None);
    }
    match std::fs::canonicalize(path) {
        Ok(canon) if ancestors.contains(&canon) => (Info::Cycle, Some(canon)),
        Ok(canon) => (info, Some(canon)),
        Err(_) => (info, None),
    }
}

/// 走査中のディレクトリ。`frames` での位置がその深さ。
struct Frame {
    dir: PathBuf,
    /// 表示用の名前の長さ。
    path_len: usize,
    names: std::vec::IntoIter<OsString>,
    stat: Stat,
    /// 読み込みの途中で失敗した (fts の `FTS_ERR`)。
    read_error: Option<io::Error>,
}

/// コマンドラインの各ファイル `roots` とその下の木を走査し、項目ごとに `visit` を呼ぶ
/// (GNU の `fts_open` と `fts_read` のループ)。
///
/// # Errors
///
/// Windows では走査全体を止めるエラーは起きない (常に `Ok`)。
pub fn walk<I, F>(roots: I, opts: &Options, mut visit: F) -> Result<(), WalkError>
where
    I: IntoIterator,
    I::Item: AsRef<OsStr>,
    F: FnMut(&mut Entry<'_>) -> Action,
{
    let follow_at = |level: usize| match opts.follow {
        Follow::Physical => false,
        Follow::CommandLine => level == 0,
        Follow::Logical => true,
    };
    let logical = opts.follow == Follow::Logical;
    let mut call = |path: &[u8],
                    access: &Path,
                    level: usize,
                    info: Info,
                    stat: Option<Stat>,
                    ancestors: &[PathBuf],
                    canon: Option<PathBuf>| {
        let mut ent = Entry {
            path,
            access,
            level,
            info,
            stat,
            follow: follow_at(level),
            ancestors,
            logical,
            canon,
        };
        let action = visit(&mut ent);
        (action, ent.info, ent.stat, ent.canon)
    };
    let mut path: Vec<u8> = Vec::new();
    let mut frames: Vec<Frame> = Vec::new();
    // 走査中のディレクトリの正規化した名前 (Logical のときだけ。frames と同じ深さ)
    let mut canon: Vec<PathBuf> = Vec::new();
    // 入ったディレクトリを積む (Logical なら check_cycle で求めた正規化した名前も)
    let push =
        |frames: &mut Vec<Frame>, canon: &mut Vec<PathBuf>, frame: Frame, name: Option<PathBuf>| {
            if logical {
                // 正規化できなければ元の名前 (比べても一致しない) を積んで深さをそろえる
                canon.push(name.unwrap_or_else(|| frame.dir.clone()));
            }
            frames.push(frame);
        };
    for root in roots {
        let bytes = osstr::to_bytes(root.as_ref());
        path.clear();
        path.extend_from_slice(trim_trailing_slashes(&bytes));
        let access = PathBuf::from(osstr::from_bytes(&path));
        let (info, stat) = stat_entry(&access, follow_at(0));
        let (info, name) = check_cycle(info, &access, &canon, logical);
        let (action, info, stat, name) = call(&path, &access, 0, info, stat, &canon, name);
        if let (Action::Continue, Info::Dir, Some(st)) = (action, &info, stat) {
            if let Some(frame) = enter(&mut call, &path, access, 0, st, &canon) {
                push(&mut frames, &mut canon, frame, name);
            }
        }
        while let Some(top) = frames.last_mut() {
            let Some(name) = top.names.next() else {
                let frame = frames.pop().expect("フレームがある");
                if logical {
                    canon.pop();
                }
                let info = match frame.read_error {
                    Some(e) => Info::Error(e),
                    None if opts.postorder => Info::DirPost,
                    None => continue,
                };
                path.truncate(frame.path_len);
                call(
                    &path,
                    &frame.dir,
                    frames.len(),
                    info,
                    Some(frame.stat),
                    &canon,
                    None,
                );
                continue;
            };
            let base = top.path_len - usize::from(path[top.path_len - 1] == b'/');
            path.truncate(base);
            path.push(b'/');
            path.extend_from_slice(&osstr::to_bytes(&name));
            let child = top.dir.join(&name);
            let level = frames.len();
            let (info, stat) = stat_entry(&child, follow_at(level));
            let (info, name) = check_cycle(info, &child, &canon, logical);
            let (action, info, stat, name) = call(&path, &child, level, info, stat, &canon, name);
            if let (Action::Continue, Info::Dir, Some(st)) = (action, &info, stat) {
                if let Some(frame) = enter(&mut call, &path, child, level, st, &canon) {
                    push(&mut frames, &mut canon, frame, name);
                }
            }
        }
    }
    Ok(())
}

/// ディレクトリ `dir` (表示用の名前 `path`、深さ `level`) を読んでフレームを返す。
/// 1 件も読めなければ [`Info::DirNotRead`] で訪れて `None`。
fn enter<C>(
    call: &mut C,
    path: &[u8],
    dir: PathBuf,
    level: usize,
    stat: Stat,
    ancestors: &[PathBuf],
) -> Option<Frame>
where
    C: FnMut(
        &[u8],
        &Path,
        usize,
        Info,
        Option<Stat>,
        &[PathBuf],
        Option<PathBuf>,
    ) -> (Action, Info, Option<Stat>, Option<PathBuf>),
{
    let mut names = Vec::new();
    let mut read_error = None;
    match std::fs::read_dir(&dir) {
        Ok(it) => {
            for e in it {
                match e {
                    Ok(e) => names.push(e.file_name()),
                    Err(e) => {
                        read_error = Some(e);
                        break;
                    }
                }
            }
        }
        Err(e) => read_error = Some(e),
    }
    if names.is_empty() {
        if let Some(e) = read_error {
            call(
                path,
                &dir,
                level,
                Info::DirNotRead(e),
                Some(stat),
                ancestors,
                None,
            );
            return None;
        }
    }
    Some(Frame {
        dir,
        path_len: path.len(),
        names: names.into_iter(),
        stat,
        read_error,
    })
}
