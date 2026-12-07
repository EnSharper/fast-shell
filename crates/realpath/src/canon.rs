//! gnulib (GNU coreutils 9.4 に同梱) の `canonicalize.c` の `canonicalize_filename_mode` の移植。
//!
//! ファイル名を `.`・`..`・連続する `/`・(指定があれば) シンボリックリンクを含まない絶対パスにする。
//! 要素を 1 つずつ結果に足し、そのたびに `readlink` してシンボリックリンクなら値を残りの名前の
//! 前に置き直す。存在の要求は [`Mode`] で決める。
//!
//! GNU との違いは速さのためのものだけで、結果とエラー (`errno`) は同じになる。
//!
//! - 現在のディレクトリ (`getcwd`) は最初の 1 回だけ求めて覚えておく。
//! - 後ろに要素が続く位置 (ディレクトリとして使われる位置) の `readlink` の結果と、
//!   ディレクトリとして検索できること (`dir_check`) を覚えておき、同じパスでは呼び直さない
//!   (多数の引数で同じ親ディレクトリを何度も調べないため)。最後の要素は毎回調べる。
//! - `readlink` が `EINVAL` (シンボリックリンクでない) 以外で失敗した位置では、GNU が続けて行う
//!   `dir_check` を省く (同じパスなので同じ `errno` で失敗する)。ただし `dir_check` は末尾に `/` を
//!   足して 1 バイト長くなるため、足すと `PATH_MAX` に届く長さ (`ENAMETOOLONG` に変わりうる) では省かない。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::io;

/// 要素の存在の要求 (gnulib の `CAN_EXISTING`・`CAN_ALL_BUT_LAST`・`CAN_MISSING`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// すべての要素が存在しなければならない。
    Existing,
    /// 最後の要素以外が存在しなければならない。
    AllButLast,
    /// 存在しなくてもよい (ディレクトリでなくてもよい)。
    Missing,
}

/// `readlink` が失敗した長さ `len` のパスで、`dir_check` を省いてよいか (末尾に `/` を足しても
/// `PATH_MAX` (NUL を含む長さの上限) に届かなければ、`dir_check` も `readlink` と同じ `errno` で失敗する)。
#[cfg(unix)]
fn may_skip_dir_check(len: usize) -> bool {
    len + 1 < libc::PATH_MAX as usize
}

/// Windows ではパスの長さの扱いが異なるため省かない。
#[cfg(not(unix))]
fn may_skip_dir_check(_len: usize) -> bool {
    false
}

/// シンボリックリンクをこの数まではループの検査をせずにたどる (gnulib と同じ)。
const LINKS_BEFORE_LOOP_CHECK: u32 = 20;

/// 正規化に使うファイルシステムの操作。テストでは仮想のファイルシステムに差し替える。
///
/// パスは区切りを `/` にしたバイト列 (Unix ではそのままのバイト列)。
pub trait Fs {
    /// 現在のディレクトリの絶対パス (`getcwd`)。
    fn getcwd(&mut self) -> io::Result<Vec<u8>>;
    /// `path` がシンボリックリンクなら値を `target` に入れて `Ok(true)`。
    /// シンボリックリンクでなければ (`readlink` の `EINVAL`) `Ok(false)`。
    fn read_link(&mut self, path: &[u8], target: &mut Vec<u8>) -> io::Result<bool>;
    /// `path` が検索できるディレクトリか (gnulib の `dir_check`: `path/` に `faccessat`)。
    fn dir_check(&mut self, path: &[u8]) -> io::Result<()>;
    /// `path` が (シンボリックリンクをたどって) 存在するか (gnulib の `file_accessible`)。
    fn access(&mut self, path: &[u8]) -> io::Result<()>;
    /// `path` (シンボリックリンクをたどる) のデバイス番号と i ノード番号 (`stat`)。
    fn dev_ino(&mut self, path: &[u8]) -> io::Result<(u64, u64)>;
}

/// `readlink` の結果のキャッシュの値。
#[derive(Debug)]
struct Cached {
    /// `readlink` の結果。`None` はまだ調べていない (`dir_check` だけ確かめた)、
    /// `Some(None)` はシンボリックリンクでない、`Some(Some(値))` はシンボリックリンク。
    link: Option<Option<Box<[u8]>>>,
    /// 検索できるディレクトリだと確かめたか。
    dir_ok: bool,
}

/// キャッシュのキー (パス) 用の軽いハッシュ (FxHash と同じ方式)。
#[derive(Default)]
struct FxHasher(u64);

impl Hasher for FxHasher {
    fn write(&mut self, bytes: &[u8]) {
        const K: u64 = 0x51_7c_c1_b7_27_22_0a_95;
        let mut chunks = bytes.chunks_exact(8);
        for c in &mut chunks {
            let w = u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]);
            self.0 = (self.0.rotate_left(5) ^ w).wrapping_mul(K);
        }
        for &b in chunks.remainder() {
            self.0 = (self.0.rotate_left(5) ^ u64::from(b)).wrapping_mul(K);
        }
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

type FxBuild = BuildHasherDefault<FxHasher>;

/// パスの正規化器。現在のディレクトリと `readlink` の結果を呼び出しをまたいで覚えておく。
#[derive(Debug)]
pub struct Canonicalizer<F> {
    fs: F,
    cwd: Option<Vec<u8>>,
    cache: HashMap<Box<[u8]>, Cached, FxBuild>,
    /// `readlink` の値を受け取るバッファ。
    link: Vec<u8>,
}

/// 区切りの文字か (Windows では `\` も区切り)。
#[inline]
fn is_slash(c: u8) -> bool {
    c == b'/' || (cfg!(windows) && c == b'\\')
}

/// 絶対パスの根の部分を解析する。正規化した根 (`/`、Windows では `C:/`・`//server/`・`//` も)
/// と、`name` の中の根の長さ (この位置から要素を読む) を返す。絶対パスでなければ `None`。
///
/// Unix では `//` も `/` と同じ根として扱う (gnulib の `DOUBLE_SLASH_IS_DISTINCT_ROOT` が偽)。
fn parse_root(name: &[u8]) -> Option<(Cow<'static, [u8]>, usize)> {
    if cfg!(windows) {
        let drive = name.len() >= 2 && name[0].is_ascii_alphabetic() && name[1] == b':';
        if drive {
            return name
                .get(2)
                .is_some_and(|&c| is_slash(c))
                .then(|| (Cow::Owned(vec![name[0], b':', b'/']), 2));
        }
        if !name.first().is_some_and(|&c| is_slash(c)) {
            return None;
        }
        // `//server/...` (UNC) は `//server/` までを根とする。`//` 単独や `///` は gnulib と同じく
        // 先頭の `//` だけ (`///` は `/`)
        if name.get(1).is_some_and(|&c| is_slash(c)) && !name.get(2).is_some_and(|&c| is_slash(c)) {
            let server_end = name[2..].iter().position(|&c| is_slash(c)).map(|p| p + 2);
            return Some(match server_end {
                Some(i) => {
                    let mut root = b"//".to_vec();
                    root.extend_from_slice(&name[2..i]);
                    root.push(b'/');
                    (Cow::Owned(root), i)
                }
                None => (Cow::Borrowed(&b"//"[..]), 1),
            });
        }
        return Some((Cow::Borrowed(&b"/"[..]), 0));
    }
    (name.first() == Some(&b'/')).then_some((Cow::Borrowed(&b"/"[..]), 0))
}

/// 根の長さ (この位置より前には `..` で戻らない)。`path` は正規化した根で始まる。
fn root_len(path: &[u8]) -> usize {
    parse_root(path).map_or(0, |(root, _)| root.len())
}

/// gnulib の `suffix_requires_dir_check`: `end` (空か `/` で始まる残りの名前) を続けるために、
/// 現在の位置が検索できるディレクトリだと確かめる必要があるか。
///
/// 末尾の `/`・`/.`、または (末尾でなくても) `/..` が続く場合に真。
fn suffix_requires_dir_check(mut end: &[u8]) -> bool {
    while end.first().is_some_and(|&c| is_slash(c)) {
        while end.first().is_some_and(|&c| is_slash(c)) {
            end = &end[1..];
        }
        match end.first() {
            None => return true,
            Some(b'.') => end = &end[1..],
            Some(_) => return false,
        }
        let ends = |s: &[u8]| s.first().is_none_or(|&c| is_slash(c));
        if end.is_empty() || (end[0] == b'.' && ends(&end[1..])) {
            return true;
        }
    }
    false
}

/// 最後の要素を取り除く (`/a/b` → `/a/`)。根より前には戻らない。
fn back_up(rname: &mut Vec<u8>, root_len: usize) {
    if rname.len() > root_len {
        rname.pop();
        while rname.len() > root_len && !is_slash(rname[rname.len() - 1]) {
            rname.pop();
        }
    }
}

/// `ENOENT` (`No such file or directory`)。
fn enoent() -> io::Error {
    #[cfg(unix)]
    return io::Error::from_raw_os_error(libc::ENOENT);
    // ERROR_FILE_NOT_FOUND
    #[cfg(not(unix))]
    return io::Error::from_raw_os_error(2);
}

/// `ELOOP` (`Too many levels of symbolic links`)。
fn eloop() -> io::Error {
    #[cfg(unix)]
    return io::Error::from_raw_os_error(libc::ELOOP);
    // ERROR_CANT_RESOLVE_FILENAME
    #[cfg(not(unix))]
    return io::Error::from_raw_os_error(1921);
}

/// `ENOTDIR` (`Not a directory`)。
///
/// realpath の `-e` で `--relative-to`・`--relative-base` がディレクトリでないときのエラー
/// (GNU の `error (EXIT_FAILURE, ENOTDIR, ...)`) に使うため公開している。
pub fn not_a_directory() -> io::Error {
    #[cfg(unix)]
    return io::Error::from_raw_os_error(libc::ENOTDIR);
    // ERROR_DIRECTORY
    #[cfg(not(unix))]
    return io::Error::from_raw_os_error(267);
}

/// 内部の形 (区切りが `/`) のパスを出力の形にする。Windows では区切りを `\` にする。
/// Unix では何もしない。
#[cfg_attr(unix, expect(unused_variables, reason = "Unix では変換しない"))]
pub fn to_native(path: &mut [u8]) {
    #[cfg(windows)]
    for c in path.iter_mut() {
        if *c == b'/' {
            *c = b'\\';
        }
    }
}

/// `readlink` の結果。
enum Link {
    /// シンボリックリンク (値は `Canonicalizer::link`)。
    Yes,
    /// シンボリックリンクでない (`EINVAL`)。
    No,
    /// 失敗した。
    Err(io::Error),
}

impl<F: Fs> Canonicalizer<F> {
    /// `fs` を使う正規化器を作る (キャッシュは空)。
    pub fn new(fs: F) -> Self {
        Canonicalizer {
            fs,
            cwd: None,
            cache: HashMap::default(),
            link: Vec::with_capacity(1024),
        }
    }

    /// 現在のディレクトリ。成功した結果だけを覚える。
    fn cwd(&mut self) -> io::Result<&[u8]> {
        if self.cwd.is_none() {
            self.cwd = Some(self.fs.getcwd()?);
        }
        Ok(self.cwd.as_deref().unwrap_or_default())
    }

    /// `path` を `readlink` する。`dir_position` なら (後ろに要素が続く位置なので) 結果を覚える。
    fn readlink(&mut self, path: &[u8], dir_position: bool) -> Link {
        if let Some(Cached { link: Some(l), .. }) = self.cache.get(path) {
            return match l {
                Some(t) => {
                    self.link.clear();
                    self.link.extend_from_slice(t);
                    Link::Yes
                }
                None => Link::No,
            };
        }
        let link = match self.fs.read_link(path, &mut self.link) {
            Ok(true) => Some(self.link.as_slice().into()),
            Ok(false) => None,
            Err(e) => return Link::Err(e),
        };
        let yes = link.is_some();
        if dir_position {
            self.cache
                .entry(path.into())
                .or_insert(Cached {
                    link: None,
                    dir_ok: false,
                })
                .link = Some(link);
        }
        if yes {
            Link::Yes
        } else {
            Link::No
        }
    }

    /// `path` が検索できるディレクトリか ([`Fs::dir_check`])。成功した結果を覚える。
    fn dir_check(&mut self, path: &[u8]) -> io::Result<()> {
        if let Some(c) = self.cache.get(path) {
            if c.dir_ok {
                return Ok(());
            }
        }
        self.fs.dir_check(path)?;
        self.cache
            .entry(path.into())
            .or_insert(Cached {
                link: None,
                dir_ok: false,
            })
            .dir_ok = true;
        Ok(())
    }

    /// `name` を正規化する (gnulib の `canonicalize_filename_mode`)。`nolinks` (`CAN_NOLINKS`) なら
    /// シンボリックリンクを解決せず、`..` は直前の要素を取り除くだけにする。
    ///
    /// # Errors
    ///
    /// 要求を満たさない要素があった場合に、その原因 (`errno`) を返す。空の名前は `ENOENT`。
    pub fn canonicalize(&mut self, name: &[u8], mode: Mode, nolinks: bool) -> io::Result<Vec<u8>> {
        let mut rname = Vec::new();
        self.canonicalize_into(name, mode, nolinks, &mut rname)?;
        Ok(rname)
    }

    /// [`Canonicalizer::canonicalize`] の結果を `rname` に入れる (`rname` の元の内容は消す)。
    /// 失敗した場合の `rname` の内容は不定。
    ///
    /// # Errors
    ///
    /// [`Canonicalizer::canonicalize`] と同じ。
    pub fn canonicalize_into(
        &mut self,
        name: &[u8],
        mode: Mode,
        nolinks: bool,
        rname: &mut Vec<u8>,
    ) -> io::Result<()> {
        rname.clear();
        if name.is_empty() {
            return Err(enoent());
        }
        #[cfg(windows)]
        let absolute;
        #[cfg(windows)]
        let name = match windows::drive_relative(name) {
            Some(abs) => {
                absolute = abs;
                absolute.as_slice()
            }
            None => name,
        };
        // 残りの名前 (シンボリックリンクを解決したら、その値と残りをつないだものに置き換わる)
        let mut src = Cow::Borrowed(name);
        let mut start;
        match parse_root(name) {
            Some((root, consumed)) => {
                rname.extend_from_slice(&root);
                start = consumed;
            }
            None => {
                let cwd = self.cwd()?;
                rname.extend_from_slice(cwd);
                start = 0;
            }
        }
        let mut root = root_len(rname);
        let mut num_links = 0;
        let mut seen: Option<HashSet<(u64, u64, Vec<u8>)>> = None;

        while start < src.len() {
            while start < src.len() && is_slash(src[start]) {
                start += 1;
            }
            let mut end = start;
            while end < src.len() && !is_slash(src[end]) {
                end += 1;
            }
            let component = &src[start..end];
            if component.is_empty() {
                break;
            }
            if component == b"." {
                start = end;
                continue;
            }
            if component == b".." {
                back_up(rname, root);
                start = end;
                continue;
            }
            if !rname.last().is_some_and(|&c| is_slash(c)) {
                rname.push(b'/');
            }
            let component_start = rname.len();
            rname.extend_from_slice(component);
            let rest = &src[end..];

            let link = if nolinks {
                None
            } else {
                Some(self.readlink(rname, !rest.is_empty()))
            };
            if let Some(Link::Yes) = link {
                if num_links < LINKS_BEFORE_LOOP_CHECK {
                    num_links += 1;
                } else {
                    // ループの検出: (親ディレクトリ, 残りの名前) の組を 2 度見たらループ
                    let parent = &rname[..component_start];
                    let parent: &[u8] = if parent.is_empty() { b"." } else { parent };
                    let (dev, ino) = self.fs.dev_ino(parent)?;
                    let key = (dev, ino, src[start..].to_vec());
                    if !seen.get_or_insert_with(HashSet::new).insert(key) {
                        if mode == Mode::Missing {
                            start = end;
                            continue;
                        }
                        return Err(eloop());
                    }
                }
                // シンボリックリンクの値を残りの名前の前に置く
                let mut next = Vec::with_capacity(self.link.len() + src.len() - end);
                next.extend_from_slice(&self.link);
                next.extend_from_slice(&src[end..]);
                src = Cow::Owned(next);
                match parse_root(&self.link) {
                    Some((r, consumed)) => {
                        rname.clear();
                        rname.extend_from_slice(&r);
                        root = r.len();
                        start = consumed;
                    }
                    None => {
                        // 相対パスのリンクはリンク自身の親ディレクトリから
                        back_up(rname, root);
                        start = 0;
                    }
                }
                continue;
            }
            if mode != Mode::Missing {
                let readlink_err = match link {
                    Some(Link::Err(e)) => Some(e),
                    _ => None,
                };
                let checked = if suffix_requires_dir_check(rest) {
                    match readlink_err {
                        // readlink と同じパスなので dir_check も同じ errno で失敗する。ただし
                        // dir_check は `/` を足すので、それで PATH_MAX に届くなら (ENAMETOOLONG に
                        // なりうるので) 省かない
                        Some(e) if may_skip_dir_check(rname.len()) => Err(e),
                        _ => self.dir_check(rname),
                    }
                } else if !nolinks {
                    readlink_err.map_or(Ok(()), Err)
                } else if !rest.is_empty() {
                    Ok(())
                } else {
                    self.fs.access(rname)
                };
                if let Err(e) = checked {
                    let only_slashes = rest.iter().all(|&c| is_slash(c));
                    if !(mode == Mode::AllButLast
                        && e.kind() == io::ErrorKind::NotFound
                        && only_slashes)
                    {
                        return Err(e);
                    }
                }
            }
            start = end;
        }
        if rname.len() > root && rname.last().is_some_and(|&c| is_slash(c)) {
            rname.pop();
        }
        Ok(())
    }
}

/// 実際のファイルシステム (Unix)。
#[cfg(unix)]
mod unix {
    use std::ffi::{c_char, OsStr};
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    use super::Fs;

    /// 実際のファイルシステム。
    #[derive(Debug, Default)]
    pub struct SysFs {
        /// NUL で終わるパスを作るバッファ。
        cpath: Vec<u8>,
        /// 実 ID と実効 ID が等しいか (最初の [`SysFs::accessible`] で調べる)。
        same_ids: Option<bool>,
    }

    impl SysFs {
        /// 実際のファイルシステムを作る。
        pub fn new() -> Self {
            SysFs::default()
        }

        /// `path` (と `suffix`) を NUL で終えたものへのポインタ。次に呼ぶまで有効。
        fn c_path(&mut self, path: &[u8], suffix: &[u8]) -> *const c_char {
            self.cpath.clear();
            self.cpath.extend_from_slice(path);
            self.cpath.extend_from_slice(suffix);
            self.cpath.push(0);
            self.cpath.as_ptr().cast()
        }

        /// gnulib の `file_accessible` (`faccessat (AT_FDCWD, file, F_OK, AT_EACCESS)`)。
        fn accessible(&mut self, path: &[u8], suffix: &[u8]) -> io::Result<()> {
            // 実 ID と実効 ID が等しければ、実 ID で調べる access と結果は同じ。glibc の faccessat
            // (AT_EACCESS) は faccessat2 を使い、seccomp で拒む環境 (古い Docker の既定のプロファイル等)
            // で失敗するため、glibc の euidaccess と同じく access を使う。euidaccess は呼ぶたびに
            // ID を取得し直す (システムコール 4 回) ので、ID の比較は 1 回だけにする
            let same_ids = *self.same_ids.get_or_insert_with(|| {
                // SAFETY: 引数を取らず、失敗しない。
                unsafe { libc::getuid() == libc::geteuid() && libc::getgid() == libc::getegid() }
            });
            let p = self.c_path(path, suffix);
            let ret = if same_ids {
                // SAFETY: `p` は NUL で終わるバッファ (`self.cpath`) を指し、呼び出し中は変更されない。
                unsafe { libc::access(p, libc::F_OK) }
            } else {
                // SAFETY: 同上。
                unsafe { libc::faccessat(libc::AT_FDCWD, p, libc::F_OK, libc::AT_EACCESS) }
            };
            if ret == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        }
    }

    impl Fs for SysFs {
        fn getcwd(&mut self) -> io::Result<Vec<u8>> {
            Ok(std::env::current_dir()?
                .into_os_string()
                .into_encoded_bytes())
        }

        fn read_link(&mut self, path: &[u8], target: &mut Vec<u8>) -> io::Result<bool> {
            let p = self.c_path(path, b"");
            target.clear();
            target.reserve(1024);
            loop {
                let cap = target.capacity();
                // SAFETY: `p` は NUL で終わるバッファを指す。`target` には `cap` バイトの領域がある。
                let n = unsafe { libc::readlink(p, target.as_mut_ptr().cast(), cap) };
                if n < 0 {
                    let e = io::Error::last_os_error();
                    return if e.raw_os_error() == Some(libc::EINVAL) {
                        Ok(false)
                    } else {
                        Err(e)
                    };
                }
                // 非負なので usize に収まる
                let n = n.unsigned_abs();
                if n < cap {
                    // SAFETY: readlink が先頭の `n` (< cap) バイトを書いた。
                    unsafe { target.set_len(n) };
                    return Ok(true);
                }
                // 切り詰められたかもしれないので広げて読み直す
                target.reserve(cap * 2);
            }
        }

        fn dir_check(&mut self, path: &[u8]) -> io::Result<()> {
            // Linux 等の lstat は末尾の `/` でシンボリックリンクをたどるので `/` を足すだけでよい
            // (gnulib の dir_suffix)
            self.accessible(path, b"/")
        }

        fn access(&mut self, path: &[u8]) -> io::Result<()> {
            self.accessible(path, b"")
        }

        fn dev_ino(&mut self, path: &[u8]) -> io::Result<(u64, u64)> {
            let m = std::fs::metadata(OsStr::from_bytes(path))?;
            Ok((m.dev(), m.ino()))
        }
    }
}

#[cfg(unix)]
pub use unix::SysFs;

/// 実際のファイルシステム (Windows)。パスは区切りを `/` にした UTF-8 として扱う。
#[cfg(windows)]
mod windows {
    use std::ffi::OsString;
    use std::hash::{Hash, Hasher};
    use std::io;
    use std::path::Path;

    use super::{not_a_directory, Fs};

    /// 実際のファイルシステム。
    #[derive(Debug, Default)]
    pub struct SysFs {
        _private: (),
    }

    impl SysFs {
        /// 実際のファイルシステムを作る。
        pub fn new() -> Self {
            SysFs::default()
        }
    }

    fn os(path: &[u8]) -> OsString {
        fsh_common::osstr::from_bytes(path)
    }

    /// Windows のパスを内部の形 (`\\?\` を除き、区切りを `/` にしたバイト列) にする。
    pub(super) fn internal(path: &Path) -> Vec<u8> {
        let s = path.to_string_lossy();
        let s = if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{rest}")
        } else if let Some(rest) = s.strip_prefix(r"\\?\").or_else(|| s.strip_prefix(r"\??\")) {
            rest.to_owned()
        } else {
            s.into_owned()
        };
        s.into_bytes()
            .into_iter()
            .map(|c| if c == b'\\' { b'/' } else { c })
            .collect()
    }

    /// ドライブからの相対パス (`C:foo`) なら、そのドライブの現在のディレクトリから絶対パスにする。
    pub(super) fn drive_relative(name: &[u8]) -> Option<Vec<u8>> {
        let drive = name.len() >= 2 && name[0].is_ascii_alphabetic() && name[1] == b':';
        if !drive || name.get(2).is_some_and(|&c| c == b'/' || c == b'\\') {
            return None;
        }
        std::path::absolute(os(name)).ok().map(|p| internal(&p))
    }

    impl Fs for SysFs {
        fn getcwd(&mut self) -> io::Result<Vec<u8>> {
            Ok(internal(&std::env::current_dir()?))
        }

        fn read_link(&mut self, path: &[u8], target: &mut Vec<u8>) -> io::Result<bool> {
            let p = os(path);
            // シンボリックリンクとジャンクションだけを解決する
            if !std::fs::symlink_metadata(&p)?.file_type().is_symlink() {
                return Ok(false);
            }
            *target = internal(&std::fs::read_link(&p)?);
            Ok(true)
        }

        fn dir_check(&mut self, path: &[u8]) -> io::Result<()> {
            if std::fs::metadata(os(path))?.is_dir() {
                Ok(())
            } else {
                Err(not_a_directory())
            }
        }

        fn access(&mut self, path: &[u8]) -> io::Result<()> {
            std::fs::metadata(os(path)).map(|_| ())
        }

        fn dev_ino(&mut self, path: &[u8]) -> io::Result<(u64, u64)> {
            // ファイルの識別子 (volume serial・file index) は安定版の std では取れないため、
            // シンボリックリンクを解決したパスのハッシュで代用する
            let canon = std::fs::canonicalize(os(path))?;
            let mut h = std::collections::hash_map::DefaultHasher::new();
            canon.hash(&mut h);
            Ok((0, h.finish()))
        }
    }
}

#[cfg(windows)]
pub use windows::SysFs;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// 仮想のファイルシステム。
    #[derive(Default)]
    struct MockFs {
        cwd: Vec<u8>,
        /// パス → 種類 (`d` ディレクトリ・`f` ファイル・`l:<値>` シンボリックリンク)。
        nodes: BTreeMap<Vec<u8>, String>,
        /// readlink の回数。
        readlinks: usize,
    }

    impl MockFs {
        fn new(cwd: &str, nodes: &[(&str, &str)]) -> Self {
            let mut fs = MockFs {
                cwd: cwd.into(),
                ..MockFs::default()
            };
            fs.nodes.insert(b"/".to_vec(), "d".into());
            for &(p, k) in nodes {
                fs.nodes.insert(p.into(), k.into());
            }
            fs
        }

        /// シンボリックリンクをすべて解決したノード (簡易な実装。テストのパスは正規化済み)。
        fn resolve(&self, path: &[u8], depth: u32) -> io::Result<(Vec<u8>, String)> {
            if depth > 40 {
                return Err(eloop());
            }
            let mut cur = b"/".to_vec();
            let comps: Vec<&[u8]> = path
                .split(|&c| c == b'/')
                .filter(|c| !c.is_empty())
                .collect();
            for (i, c) in comps.iter().enumerate() {
                let kind = &self.nodes[&cur];
                if kind != "d" {
                    return Err(io::Error::from_raw_os_error(20));
                }
                let mut next = cur.clone();
                if next.len() > 1 {
                    next.push(b'/');
                }
                next.extend_from_slice(c);
                let Some(k) = self.nodes.get(&next) else {
                    return Err(enoent());
                };
                if let Some(t) = k.strip_prefix("l:") {
                    let mut full = if t.starts_with('/') {
                        t.as_bytes().to_vec()
                    } else {
                        let mut p = cur.clone();
                        p.push(b'/');
                        p.extend_from_slice(t.as_bytes());
                        p
                    };
                    for rest in &comps[i + 1..] {
                        full.push(b'/');
                        full.extend_from_slice(rest);
                    }
                    let lexical = lexical(&full);
                    return self.resolve(&lexical, depth + 1);
                }
                cur = next;
            }
            Ok((cur.clone(), self.nodes[&cur].clone()))
        }
    }

    /// `..` を字面で解決する (仮想のファイルシステムの中だけで使う)。
    fn lexical(path: &[u8]) -> Vec<u8> {
        let mut out: Vec<&[u8]> = Vec::new();
        for c in path.split(|&c| c == b'/') {
            match c {
                b"" | b"." => {}
                b".." => {
                    out.pop();
                }
                c => out.push(c),
            }
        }
        let mut r = Vec::new();
        for c in out {
            r.push(b'/');
            r.extend_from_slice(c);
        }
        if r.is_empty() {
            r.push(b'/');
        }
        r
    }

    impl Fs for MockFs {
        fn getcwd(&mut self) -> io::Result<Vec<u8>> {
            Ok(self.cwd.clone())
        }

        fn read_link(&mut self, path: &[u8], target: &mut Vec<u8>) -> io::Result<bool> {
            self.readlinks += 1;
            let parent_end = path.iter().rposition(|&c| c == b'/').unwrap_or(0);
            let parent = if parent_end == 0 {
                b"/"
            } else {
                &path[..parent_end]
            };
            let (dir, kind) = self.resolve(parent, 0)?;
            if kind != "d" {
                return Err(io::Error::from_raw_os_error(20));
            }
            let mut p = dir;
            if p.len() > 1 {
                p.push(b'/');
            }
            p.extend_from_slice(&path[parent_end + 1..]);
            match self.nodes.get(&p) {
                None => Err(enoent()),
                Some(k) => match k.strip_prefix("l:") {
                    Some(t) => {
                        *target = t.as_bytes().to_vec();
                        Ok(true)
                    }
                    None => Ok(false),
                },
            }
        }

        fn dir_check(&mut self, path: &[u8]) -> io::Result<()> {
            let (_, kind) = self.resolve(path, 0)?;
            if kind == "d" {
                Ok(())
            } else {
                Err(io::Error::from_raw_os_error(20))
            }
        }

        fn access(&mut self, path: &[u8]) -> io::Result<()> {
            self.resolve(path, 0).map(|_| ())
        }

        fn dev_ino(&mut self, path: &[u8]) -> io::Result<(u64, u64)> {
            let (p, _) = self.resolve(path, 0)?;
            let ino = self.nodes.keys().position(|k| *k == p).unwrap_or(0);
            Ok((0, ino as u64))
        }
    }

    fn fs() -> MockFs {
        MockFs::new(
            "/home",
            &[
                ("/home", "d"),
                ("/home/f", "f"),
                ("/home/d", "d"),
                ("/home/d/g", "f"),
                ("/home/ld", "l:d"),
                ("/home/lf", "l:/home/f"),
                ("/home/lup", "l:../home/d/.."),
                ("/home/loop1", "l:loop2"),
                ("/home/loop2", "l:loop1"),
                ("/home/dangling", "l:nowhere"),
            ],
        )
    }

    fn canon(c: &mut Canonicalizer<MockFs>, name: &str, mode: Mode, nolinks: bool) -> String {
        match c.canonicalize(name.as_bytes(), mode, nolinks) {
            Ok(r) => String::from_utf8(r).unwrap(),
            Err(e) => format!("E{}", e.raw_os_error().unwrap_or(-1)),
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn modes() {
        let mut c = Canonicalizer::new(fs());
        let cases: &[(&str, &str, &str, &str)] = &[
            // name, -e, (default), -m
            ("", "E2", "E2", "E2"),
            (".", "/home", "/home", "/home"),
            ("/", "/", "/", "/"),
            ("//", "/", "/", "/"),
            ("///a/..", "E2", "E2", "/"),
            ("f", "/home/f", "/home/f", "/home/f"),
            ("f/", "E20", "E20", "/home/f"),
            ("f/.", "E20", "E20", "/home/f"),
            ("f/..", "E20", "E20", "/home"),
            ("f/x", "E20", "E20", "/home/f/x"),
            ("x", "E2", "/home/x", "/home/x"),
            ("x/", "E2", "/home/x", "/home/x"),
            ("x//", "E2", "/home/x", "/home/x"),
            ("x/.", "E2", "E2", "/home/x"),
            ("x/y", "E2", "E2", "/home/x/y"),
            ("x/..", "E2", "E2", "/home"),
            ("ld", "/home/d", "/home/d", "/home/d"),
            ("ld/g", "/home/d/g", "/home/d/g", "/home/d/g"),
            ("ld/..", "/home", "/home", "/home"),
            ("lf", "/home/f", "/home/f", "/home/f"),
            ("lf/", "E20", "E20", "/home/f"),
            ("lup", "/home", "/home", "/home"),
            ("dangling", "E2", "/home/nowhere", "/home/nowhere"),
            ("dangling/", "E2", "/home/nowhere", "/home/nowhere"),
            ("loop1", "E40", "E40", "/home/loop1"),
            ("loop1/x", "E40", "E40", "/home/loop1/x"),
            ("../../home/./d//g/", "E20", "E20", "/home/d/g"),
        ];
        for &(name, e, def, m) in cases {
            assert_eq!(canon(&mut c, name, Mode::Existing, false), e, "-e {name}");
            assert_eq!(canon(&mut c, name, Mode::AllButLast, false), def, "{name}");
            assert_eq!(canon(&mut c, name, Mode::Missing, false), m, "-m {name}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn no_links() {
        let mut c = Canonicalizer::new(fs());
        let cases: &[(&str, &str, &str, &str)] = &[
            ("ld/..", "/home", "/home", "/home"),
            ("ld/g", "/home/ld/g", "/home/ld/g", "/home/ld/g"),
            ("lf/", "E20", "E20", "/home/lf"),
            // 途中の要素は (後ろに `.`・`..`・末尾の `/` が無ければ) 調べない
            ("x/y", "E2", "/home/x/y", "/home/x/y"),
            ("x/y/", "E2", "/home/x/y", "/home/x/y"),
            ("loop1", "E40", "E40", "/home/loop1"),
            ("dangling", "E2", "/home/dangling", "/home/dangling"),
        ];
        for &(name, e, def, m) in cases {
            assert_eq!(canon(&mut c, name, Mode::Existing, true), e, "-e {name}");
            assert_eq!(canon(&mut c, name, Mode::AllButLast, true), def, "{name}");
            assert_eq!(canon(&mut c, name, Mode::Missing, true), m, "-m {name}");
        }
    }

    #[test]
    fn caches_directory_lookups() {
        let mut c = Canonicalizer::new(fs());
        canon(&mut c, "/home/d/g", Mode::AllButLast, false);
        assert_eq!(c.fs.readlinks, 3);
        canon(&mut c, "/home/d/g", Mode::AllButLast, false);
        // 最後の要素だけ調べ直す
        assert_eq!(c.fs.readlinks, 4);
    }

    /// `dir_check` だけで覚えた位置も、シンボリックリンクを解決するときには `readlink` する
    /// (`-L` は字面の正規化の後にもう一度シンボリックリンクを解決する)。
    #[test]
    fn dir_check_cache_does_not_hide_links() {
        let mut c = Canonicalizer::new(fs());
        assert_eq!(canon(&mut c, "ld/", Mode::AllButLast, true), "/home/ld");
        assert_eq!(
            canon(&mut c, "/home/ld/", Mode::AllButLast, false),
            "/home/d"
        );
        assert_eq!(
            canon(&mut c, "/home/ld/g", Mode::AllButLast, false),
            "/home/d/g"
        );
    }

    #[test]
    fn dir_check_suffixes() {
        for (s, want) in [
            ("", false),
            ("/", true),
            ("//", true),
            ("/.", true),
            ("/..", true),
            ("/../a", true),
            ("/./a", false),
            ("/.a", false),
            ("/a", false),
            ("/a/..", false),
            ("//.//", true),
        ] {
            assert_eq!(suffix_requires_dir_check(s.as_bytes()), want, "{s}");
        }
    }
}
