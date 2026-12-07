//! ファイルの走査 (Windows)。
//!
//! Windows にはモードのビットが無いため、読み込み専用の属性で近似する (README の「GNU との差異」)。
//!
//! - 現在のモードは、読み込み専用なら `r--r--r--` (ディレクトリは `r-xr-xr-x`)、そうでなければ
//!   `rw-rw-rw-` (ディレクトリは `rwxrwxrwx`) とみなす。シンボリックリンクは `rwxrwxrwx`。
//! - 新しいモードに所有者の書き込み (`u+w`) が無ければ読み込み専用にし、あれば外す。
//! - 走査の順序は `std::fs::read_dir` の順。シンボリックリンク (とジャンクション) は辿らない。
//!   `--preserve-root` の `/` の判定と、輪の検出は行わない。

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};

use fsh_common::filemode::{S_IFDIR, S_IFLNK, S_IFREG, S_IWUSR};
use fsh_common::osstr;

use crate::{Chmod, EntryOps, Info, Meta};

/// `--preserve-root` で `/` のデバイスと i-node 番号を比べられるか。
pub const HAS_ROOT_DEV_INO: bool = false;

fn meta_of(m: &std::fs::Metadata) -> Meta {
    let ft = m.file_type();
    let ro = m.permissions().readonly();
    let mode = if ft.is_symlink() {
        S_IFLNK | 0o777
    } else if ft.is_dir() {
        S_IFDIR | if ro { 0o555 } else { 0o777 }
    } else {
        S_IFREG | if ro { 0o444 } else { 0o666 }
    };
    Meta {
        mode,
        dev: 0,
        ino: 0,
    }
}

/// `name` を辿って `stat` する (`--reference`・`/`)。
pub fn stat_follow(name: &OsStr) -> io::Result<Meta> {
    std::fs::metadata(name).map(|m| meta_of(&m))
}

/// 名前 `path` への操作。
struct PathOps<'a> {
    path: &'a Path,
}

impl EntryOps for PathOps<'_> {
    /// 属性の読み書きを同じハンドルで行う。名前で読み書きすると、読み (`metadata`) は
    /// シンボリックリンクを辿るのに書き (`SetFileAttributesW`) はリンク自体に効くため、
    /// コマンドラインのリンクの参照先を変えられない。ハンドルは参照先を開く。
    fn chmod(&mut self, mode: u32) -> io::Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_READ_ATTRIBUTES: u32 = 0x0080;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
        // ディレクトリも開けるようにする
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let file = std::fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(self.path)?;
        let mut perm = file.metadata()?.permissions();
        perm.set_readonly(mode & S_IWUSR == 0);
        file.set_permissions(perm)
    }

    fn stat_mode(&mut self) -> io::Result<u32> {
        stat_follow(self.path.as_os_str()).map(|m| m.mode)
    }
}

/// コマンドラインの名前の末尾の `/` を 1 つにする (fts_open と同じ)。
fn trim_trailing_slashes(name: &[u8]) -> &[u8] {
    let mut len = name.len();
    if len > 2 && name[len - 1] == b'/' {
        while len > 1 && name[len - 2] == b'/' {
            len -= 1;
        }
    }
    &name[..len]
}

/// 走査中のディレクトリ。
struct Frame {
    dir: PathBuf,
    /// 表示用の名前の長さ。
    path_len: usize,
    names: std::vec::IntoIter<OsString>,
}

/// コマンドラインの各ファイルを処理する (GNU の `process_files`)。すべて成功したら真。
pub fn process_files(chmod: &mut Chmod, files: &[OsString]) -> bool {
    let mut ok = true;
    for file in files {
        let bytes = osstr::to_bytes(file);
        let shown = trim_trailing_slashes(&bytes).to_vec();
        let root = PathBuf::from(osstr::from_bytes(&shown));
        let info = match std::fs::metadata(&root) {
            Ok(m) => Info::Stat(meta_of(&m)),
            Err(e) => {
                if e.kind() == io::ErrorKind::NotFound && std::fs::symlink_metadata(&root).is_ok() {
                    Info::DanglingSymlink
                } else {
                    Info::NoStat(e)
                }
            }
        };
        let visit = chmod.visit(&shown, info, &mut PathOps { path: &root });
        ok &= visit.ok;
        if visit.descend {
            ok &= walk(chmod, root, shown);
        }
    }
    ok
}

/// ディレクトリ `root` (表示用の名前 `shown`) の中を走査する。
fn walk(chmod: &mut Chmod, root: PathBuf, mut path: Vec<u8>) -> bool {
    let mut ok = true;
    let mut frames: Vec<Frame> = Vec::new();
    ok &= enter(chmod, &mut frames, root, &path);
    while let Some(top) = frames.last_mut() {
        let Some(name) = top.names.next() else {
            frames.pop();
            continue;
        };
        let base = top.path_len - usize::from(path[top.path_len - 1] == b'/');
        path.truncate(base);
        path.push(b'/');
        path.extend_from_slice(&osstr::to_bytes(&name));
        let child = top.dir.join(&name);
        let info = match std::fs::symlink_metadata(&child) {
            Ok(m) => Info::Stat(meta_of(&m)),
            Err(e) => Info::NoStat(e),
        };
        let visit = chmod.visit(&path, info, &mut PathOps { path: &child });
        ok &= visit.ok;
        if visit.descend {
            ok &= enter(chmod, &mut frames, child, &path);
        }
    }
    ok
}

/// ディレクトリ `dir` (表示用の名前 `path`) を読んでフレームを積む。読めなければ偽。
fn enter(chmod: &mut Chmod, frames: &mut Vec<Frame>, dir: PathBuf, path: &[u8]) -> bool {
    let names: io::Result<Vec<OsString>> =
        std::fs::read_dir(&dir).and_then(|it| it.map(|e| e.map(|e| e.file_name())).collect());
    match names {
        Ok(names) => {
            frames.push(Frame {
                dir,
                path_len: path.len(),
                names: names.into_iter(),
            });
            true
        }
        Err(e) => {
            let visit = chmod.visit(path, Info::DirNotRead(e), &mut PathOps { path: &dir });
            visit.ok
        }
    }
}
