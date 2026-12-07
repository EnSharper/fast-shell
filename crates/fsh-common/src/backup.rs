//! バックアップ (gnulib の `backupfile.c`・`backup-find.c`・`backup-rename.c`・`xbackupfile` の移植)。
//!
//! - `--backup[=CONTROL]`・`-b`・`-S SUFFIX` と環境変数 `VERSION_CONTROL`・`SIMPLE_BACKUP_SUFFIX`
//!   の解釈: [`xget_version`]・[`get_version`]・[`simple_backup_suffix`]。
//! - 既存のファイルのバックアップの名前を決める (ln): [`find_backup_file_name`]。番号付きの
//!   バックアップの番号はディレクトリを読んで決める。
//! - 既存のファイルをバックアップの名前に変える (cp・mv・install): [`backup_file_rename`]。
//!   番号付きのバックアップでは、決めた名前に置き換えずに (`RENAME_NOREPLACE`) 名前を変え、競合で
//!   その名前が先に作られていれば (`EEXIST`) ディレクトリを読み直して次の番号で試し直す。
//!
//! ファイルシステムの操作は [`BackupFs`] で受け取る。実際のディレクトリには [`DirFs`] を使う
//! (現在のディレクトリからの名前なら [`DirFs::cwd`]。Unix では記述子からの相対名
//! (`DirFs::new(Some(fd))`)、Windows ではディレクトリの名前からの相対名 (`DirFs::new(Some(path))`)
//! も使える)。1 つの [`DirFs`] を、親ディレクトリの異なる複数のファイルに使い回してよい
//! (開いた親ディレクトリは 1 回の処理の終わりに閉じる)。
//!
//! 使い方 (cp・mv・install):
//!
//! ```no_run
//! use fsh_common::backup::{backup_file_rename, simple_backup_suffix, BackupType, DirFs};
//!
//! let suffix = simple_backup_suffix(None, None);
//! let mut fs = DirFs::cwd();
//! match backup_file_rename(&mut fs, b"dir/file", BackupType::Numbered, &suffix) {
//!     Ok(backup) => { /* `backup` は `dir/file.~N~` (-v の表示に使う) */ }
//!     // 元のファイルが無い (GNU の cp・mv は無視して続ける)
//!     Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
//!     Err(e) => { /* `cannot backup 'dir/file'` 等を表示する */ }
//! }
//! ```
//!
//! gnulib との違い:
//!
//! - 単純なバックアップ (`simple`。`existing` で番号付きのものが無い場合を含む) の名前の変更が
//!   `EEXIST` で失敗した場合 (置き換える先が空でないディレクトリ) は試し直さずに失敗とする。
//!   gnulib は同じ名前で試し直し続ける (終わらない)。
//! - 番号付きの名前の変更が `EEXIST` で失敗して読み直したときに、前回の候補以上の番号のものが
//!   見つからなければ (競合した名前が一覧に現れない: 親ディレクトリを読めない、大文字と
//!   小文字を区別しないファイルシステムで `F.~1~` がある等)、そのエラーで失敗とする。gnulib は
//!   同じ名前で試し直し続け (終わらない)、`existing` では単純なバックアップに切り替えてしまう。
//! - Windows では gnulib の 8.3 形式の名前の制限 (`HAVE_DOS_FILE_NAMES`) を扱わない。

use std::io;

use crate::argmatch::xargmatch;
use crate::filename::{base_len, last_component_offset};
use crate::getopt::UsageError;

/// バックアップの方式 (gnulib の `enum backup_type`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupType {
    /// バックアップを作らない (`none`・`off`)。
    None,
    /// 常に単純なバックアップ (`FILE~`。`simple`・`never`)。
    Simple,
    /// 番号付きのバックアップがあれば番号付き、無ければ単純 (`existing`・`nil`)。
    NumberedExisting,
    /// 常に番号付きのバックアップ (`FILE.~N~`。`numbered`・`t`)。
    Numbered,
}

/// `--backup=CONTROL` と `VERSION_CONTROL` の候補 (gnulib の `backup_args`・`backup_types`)。
const BACKUP_ARGS: &[(&str, BackupType)] = &[
    ("none", BackupType::None),
    ("off", BackupType::None),
    ("simple", BackupType::Simple),
    ("never", BackupType::Simple),
    ("existing", BackupType::NumberedExisting),
    ("nil", BackupType::NumberedExisting),
    ("numbered", BackupType::Numbered),
    ("t", BackupType::Numbered),
];

/// gnulib の `get_version`: `version` が無いか空なら `NumberedExisting`、そうでなければ候補と
/// 照合する (一意な省略形も受け付ける)。照合できなければ `context` を付けたエラー
/// (`Try '... --help'` を続けて表示するもの)。
pub fn get_version(
    context: &str,
    version: Option<&[u8]>,
    utf8: bool,
) -> Result<BackupType, UsageError> {
    match version {
        None | Some([]) => Ok(BackupType::NumberedExisting),
        Some(v) => xargmatch(context, v, BACKUP_ARGS, utf8),
    }
}

/// gnulib の `xget_version`: `version` (`--backup=` の値) が空でなければそれを、そうでなければ
/// 環境変数 `VERSION_CONTROL` の値 (`env`) を `$VERSION_CONTROL` として解釈する。
pub fn xget_version(
    context: &str,
    version: Option<&[u8]>,
    env: Option<&[u8]>,
    utf8: bool,
) -> Result<BackupType, UsageError> {
    match version {
        Some(v) if !v.is_empty() => get_version(context, Some(v), utf8),
        _ => get_version("$VERSION_CONTROL", env, utf8),
    }
}

/// gnulib の `set_simple_backup_suffix`: `s` (`-S` の値) が無ければ環境変数
/// `SIMPLE_BACKUP_SUFFIX` の値 (`env`) を使う。空か、`/` を含む (最後の要素でない) なら `~`。
pub fn simple_backup_suffix(s: Option<&[u8]>, env: Option<&[u8]>) -> Vec<u8> {
    match s.or(env) {
        Some(s) if !s.is_empty() && last_component_offset(s) == 0 => s.to_vec(),
        _ => b"~".to_vec(),
    }
}

/// バックアップの名前を決め、名前を変えるためのファイルシステムの操作。
///
/// 名前はどれも起点のディレクトリ (gnulib の `dir_fd`) からの相対名。
pub trait BackupFs {
    /// バックアップするファイルの親ディレクトリ `parent` の項目の名前をすべて `f` に渡す
    /// (gnulib の `numbered_backup` の `readdir`)。最初の呼び出しでディレクトリを開き (`opendirat`)、
    /// 開いたまま持っておく。2 回目からは先頭に戻して (`rewinddir`) 読み直す。開けなければ偽を
    /// 返す (番号付きのバックアップが無いものとして扱う)。読み込みエラーはそこまでで終わりとする。
    fn read_names(&mut self, parent: &[u8], f: &mut dyn FnMut(&[u8])) -> bool;

    /// 親ディレクトリのファイル名の長さの上限 (`_PC_NAME_MAX`)。[`read_names`] で開いた
    /// ディレクトリがあればその `fpathconf`、無ければ gnulib と同じく `parent` の `pathconf`
    /// (gnulib は現在のディレクトリから引く)。
    ///
    /// [`read_names`]: BackupFs::read_names
    fn name_max(&mut self, parent: &[u8]) -> NameMax;

    /// `from` の名前を `to` に変える (gnulib の `renameatu`)。`noreplace` なら `to` が既にあれば
    /// `EEXIST` (`io::ErrorKind::AlreadyExists`) で失敗する。[`read_names`] で開いた
    /// ディレクトリがあれば、そこからの最後の要素の名前 (`from[base_offset..]`・
    /// `to[base_offset..]`) で変える (gnulib の `sdir`)。
    ///
    /// [`read_names`]: BackupFs::read_names
    fn rename(
        &mut self,
        from: &[u8],
        to: &[u8],
        base_offset: usize,
        noreplace: bool,
    ) -> io::Result<()>;

    /// 1 回の処理 ([`find_backup_file_name`]・[`backup_file_rename`]) の終わりに必ず呼ばれる。
    /// [`read_names`] で開いたディレクトリを閉じる (gnulib の `closedir`)。次の処理では
    /// 親ディレクトリを開き直す。
    ///
    /// [`read_names`]: BackupFs::read_names
    fn finish(&mut self) {}
}

/// `pathconf (_PC_NAME_MAX)` の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameMax {
    /// 上限がある。
    Limit(u64),
    /// 上限が無い (`-1` を返し、`errno` は変わらない)。
    Unlimited,
    /// 調べられなかった (`-1` を返し、`errno` が設定された)。
    Error,
}

/// ファイル名の長さの検査をせずに済む長さ (`_POSIX_NAME_MAX`)。
const NAME_MAX_MINIMUM: usize = 14;

/// gnulib の `numbered_backup` の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Numbered {
    /// 既存のバックアップと同じ長さの名前 (長さの検査が要らない)。
    SameLength,
    /// 既存のバックアップより長い名前 (長さを検査する)。
    Longer,
    /// 番号付きのバックアップが無い。
    New,
}

/// `file` (起点のディレクトリからの相対名) のバックアップの名前 (gnulib の
/// `find_backup_file_name`。名前を決めるだけで、名前の変更はしない)。
///
/// `backup_type` は `None` 以外。`suffix` は [`simple_backup_suffix`] の結果。
pub fn find_backup_file_name(
    fs: &mut dyn BackupFs,
    file: &[u8],
    backup_type: BackupType,
    suffix: &[u8],
) -> Vec<u8> {
    match backupfile_internal(fs, file, backup_type, suffix, false) {
        Ok(s) => s,
        Err(_) => unreachable!("名前を変えない場合は失敗しない"),
    }
}

/// `file` (起点のディレクトリからの相対名) をバックアップの名前に変え、その名前 (起点の
/// ディレクトリからの相対名) を返す (gnulib の `backup_file_rename`)。
///
/// 番号付きのバックアップでは、置き換えずに名前を変え (`RENAME_NOREPLACE`)、その名前が既に
/// あれば (他のプロセスとの競合) ディレクトリを読み直して次の番号で試し直す。単純な
/// バックアップでは既存のバックアップを置き換える。
///
/// 失敗すればそのエラー (`file` が無ければ `ENOENT` (`io::ErrorKind::NotFound`)。GNU の cp・mv は
/// それを無視して続ける)。`backup_type` は
/// `None` 以外。`suffix` は [`simple_backup_suffix`] の結果。
pub fn backup_file_rename(
    fs: &mut dyn BackupFs,
    file: &[u8],
    backup_type: BackupType,
    suffix: &[u8],
) -> io::Result<Vec<u8>> {
    backupfile_internal(fs, file, backup_type, suffix, true)
}

/// gnulib の `backupfile_internal`。終わりに必ず [`BackupFs::finish`] を呼ぶ。
fn backupfile_internal(
    fs: &mut dyn BackupFs,
    file: &[u8],
    backup_type: BackupType,
    suffix: &[u8],
    rename: bool,
) -> io::Result<Vec<u8>> {
    let r = backupfile_inner(fs, file, backup_type, suffix, rename);
    fs.finish();
    r
}

fn backupfile_inner(
    fs: &mut dyn BackupFs,
    file: &[u8],
    mut backup_type: BackupType,
    suffix: &[u8],
    rename: bool,
) -> io::Result<Vec<u8>> {
    debug_assert!(backup_type != BackupType::None);
    let base_offset = last_component_offset(file);
    let filelen = base_offset + base_len(&file[base_offset..]);
    // ファイルの親ディレクトリ (最後の要素を `.` に置き換えた名前)
    let mut parent = file[..base_offset].to_vec();
    parent.push(b'.');
    let mut s = file[..filelen].to_vec();
    // ディレクトリを開いたか (gnulib の `dirp`)
    let mut opened = false;
    // gnulib の `base_max` (0 は未取得)
    let mut base_max = None;
    // 前回の名前の変更の EEXIST (試し直している間)
    let mut retry: Option<io::Error> = None;
    loop {
        // 前回の候補が残っている (gnulib と同じく、番号付きの名前は前回の候補から数え直す)。
        // 試し直すのは名前を切り詰めなかった場合だけなので、`s[..filelen]` は `file` のまま
        let mut extended = true;
        if backup_type == BackupType::Simple {
            s.truncate(filelen);
            s.extend_from_slice(suffix);
        } else {
            let result = numbered_backup(fs, &parent, &mut s, filelen, base_offset, &mut opened);
            // 読み直しても競合した名前が見つからない: 同じ名前で試し続けないよう、前回の
            // エラーで終える
            if result == Numbered::New {
                if let Some(e) = retry.take() {
                    return Err(e);
                }
            }
            match result {
                Numbered::SameLength => {}
                result => {
                    if result == Numbered::New && backup_type == BackupType::NumberedExisting {
                        backup_type = BackupType::Simple;
                        s.truncate(filelen);
                        s.extend_from_slice(suffix);
                    }
                    extended = check_extension(fs, &parent, &mut s, filelen, &mut base_max);
                }
            }
        }
        if !rename {
            break;
        }
        let noreplace = backup_type != BackupType::Simple;
        match fs.rename(file, &s, base_offset, noreplace) {
            Ok(()) => break,
            // 決めた番号の名前が先に作られた: 読み直して次の番号で試す
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && extended && noreplace => {
                retry = Some(e);
            }
            Err(e) => return Err(e),
        }
    }
    Ok(s)
}

/// gnulib の `numbered_backup`: 親ディレクトリの既存の番号付きのバックアップ (`BASE.~N~`) のうち
/// 最大の番号に 1 を足した名前を `s` に入れる。無ければ `FILE.~1~`。
///
/// ディレクトリを初めて開くときは候補を `.~1~` にする。開いたディレクトリを読み直すとき
/// (名前の変更の競合で試し直すとき) は、前回の候補 (その名前が既にあった) から数え直す。
fn numbered_backup(
    fs: &mut dyn BackupFs,
    parent: &[u8],
    s: &mut Vec<u8>,
    filelen: usize,
    base_offset: usize,
    opened: &mut bool,
) -> Numbered {
    if !*opened {
        s.truncate(filelen);
        s.extend_from_slice(b".~1~");
    }
    let mut result = Numbered::New;
    let mut versionlenmax = 1;
    let baselen = filelen - base_offset;
    let mut prefix = s[base_offset..filelen].to_vec();
    prefix.extend_from_slice(b".~");
    let ok = fs.read_names(parent, &mut |name: &[u8]| {
        if name.len() < baselen + 4 || !name.starts_with(&prefix) {
            return;
        }
        let p = &name[baselen + 2..];
        if !(b'1'..=b'9').contains(&p[0]) {
            return;
        }
        let versionlen = p.iter().take_while(|c| c.is_ascii_digit()).count();
        let all_9s = p[..versionlen].iter().all(|&c| c == b'9');
        // 数字の後ろは `~` で終わり、これまでの最大 (に 1 を足したもの) 以上の番号
        if &p[versionlen..] != b"~"
            || !(versionlenmax < versionlen
                || (versionlenmax == versionlen
                    && s[filelen + 2..filelen + 2 + versionlen] <= p[..versionlen]))
        {
            return;
        }
        versionlenmax = usize::from(all_9s) + versionlen;
        result = if all_9s {
            Numbered::Longer
        } else {
            Numbered::SameLength
        };
        // 番号に 1 を足す (すべて 9 なら先頭に 0 を足してから)
        s.truncate(filelen);
        s.extend_from_slice(b".~");
        if all_9s {
            s.push(b'0');
        }
        s.extend_from_slice(&p[..versionlen]);
        let mut q = s.len();
        while s[q - 1] == b'9' {
            s[q - 1] = b'0';
            q -= 1;
        }
        s[q - 1] += 1;
        s.push(b'~');
    });
    *opened = ok;
    result
}

/// gnulib の `check_extension`: `s` の最後の要素が長すぎれば、付けた部分を `~` 1 文字に置き換え、
/// それでも長すぎれば `~` の直前を削る。切り詰めなければ真。
fn check_extension(
    fs: &mut dyn BackupFs,
    parent: &[u8],
    s: &mut Vec<u8>,
    filelen: usize,
    base_max: &mut Option<usize>,
) -> bool {
    let base = last_component_offset(s);
    let baselen = base_len(&s[base..]);
    if baselen <= NAME_MAX_MINIMUM {
        return true;
    }
    // gnulib は pathconf が成功したとき (errno が 0 のまま) に 1 を引く
    let baselen_max = *base_max.get_or_insert_with(|| match fs.name_max(parent) {
        NameMax::Limit(n) => usize::try_from(n.saturating_sub(1)).unwrap_or(usize::MAX),
        NameMax::Unlimited => NAME_MAX_MINIMUM,
        NameMax::Error => usize::MAX,
    });
    if baselen <= baselen_max {
        return true;
    }
    // 接尾辞に `/` があると (`-S x/`) 最後の要素が `filelen` より後ろから始まりうる
    let mut baselen = filelen.saturating_sub(base);
    if baselen_max <= baselen {
        baselen = baselen_max.saturating_sub(1);
    }
    s.truncate(base + baselen);
    s.push(b'~');
    false
}

#[cfg(unix)]
pub use unix::DirFs;
#[cfg(windows)]
pub use windows::DirFs;

#[cfg(unix)]
mod unix {
    use std::ffi::{c_int, CStr, CString};
    use std::io;
    use std::marker::PhantomData;
    use std::os::fd::{AsRawFd, BorrowedFd};

    use super::{BackupFs, NameMax};
    use crate::errno::{errno, set_errno};

    // 32bit の glibc では、libc クレートの `readdir` は LFS でない版に結び付き、32bit に収まらない
    // i ノード番号の項目で `EOVERFLOW` になって読み込みが止まる (番号を小さく見積もる)。GNU と同じく
    // 64bit 版を使う (64bit の glibc では同じ関数)
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    use libc::readdir;
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    use libc::readdir64 as readdir;

    fn c_path(name: &[u8]) -> io::Result<CString> {
        CString::new(name).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
    }

    /// 実際のディレクトリでの [`BackupFs`]。名前は起点のディレクトリの記述子 (`None` は現在の
    /// ディレクトリ `AT_FDCWD`) からの相対名。
    ///
    /// 使い回してよい (処理の間だけ開いた親ディレクトリを持ち、処理の終わりに閉じる)。
    #[derive(Debug)]
    pub struct DirFs<'a> {
        dir_fd: c_int,
        _dir: PhantomData<BorrowedFd<'a>>,
        /// 開いた親ディレクトリ (gnulib の `dirp`。開いていなければ null)。
        dirp: *mut libc::DIR,
    }

    impl Drop for DirFs<'_> {
        fn drop(&mut self) {
            self.close();
        }
    }

    impl DirFs<'static> {
        /// 現在のディレクトリからの名前で操作する (`AT_FDCWD`)。
        pub fn cwd() -> DirFs<'static> {
            DirFs::new(None)
        }
    }

    impl<'a> DirFs<'a> {
        /// 開いた親ディレクトリを閉じる。
        fn close(&mut self) {
            if !self.dirp.is_null() {
                // SAFETY: dirp は fdopendir が返し、まだ閉じていないストリーム。
                unsafe { libc::closedir(self.dirp) };
                self.dirp = std::ptr::null_mut();
            }
        }

        /// 記述子 `dir` (`None` は現在のディレクトリ) からの相対名で操作する。
        pub fn new(dir: Option<BorrowedFd<'a>>) -> DirFs<'a> {
            DirFs {
                dir_fd: dir.map_or(libc::AT_FDCWD, |d| d.as_raw_fd()),
                _dir: PhantomData,
                dirp: std::ptr::null_mut(),
            }
        }

        /// 開いた親ディレクトリの記述子 (gnulib の `sdir`)。
        fn sdir(&self) -> Option<c_int> {
            // SAFETY: dirp は fdopendir が返した有効なストリーム。
            (!self.dirp.is_null()).then(|| unsafe { libc::dirfd(self.dirp) })
        }

        /// gnulib の `opendirat`。
        fn open(&mut self, parent: &[u8]) -> bool {
            let Ok(p) = c_path(parent) else {
                return false;
            };
            let flags = libc::O_RDONLY
                | libc::O_CLOEXEC
                | libc::O_DIRECTORY
                | libc::O_NOCTTY
                | libc::O_NONBLOCK;
            // SAFETY: p は NUL で終わる有効な文字列。
            let fd = unsafe { libc::openat(self.dir_fd, p.as_ptr(), flags) };
            if fd < 0 {
                return false;
            }
            // SAFETY: fd は開いたディレクトリの記述子。成功すれば DIR が記述子を所有する。
            let dirp = unsafe { libc::fdopendir(fd) };
            if dirp.is_null() {
                // SAFETY: fd は開いた記述子。
                unsafe { libc::close(fd) };
                return false;
            }
            self.dirp = dirp;
            true
        }
    }

    impl BackupFs for DirFs<'_> {
        fn read_names(&mut self, parent: &[u8], f: &mut dyn FnMut(&[u8])) -> bool {
            if self.dirp.is_null() {
                if !self.open(parent) {
                    return false;
                }
            } else {
                // SAFETY: dirp は有効なストリーム。
                unsafe { libc::rewinddir(self.dirp) };
            }
            loop {
                // SAFETY: dirp は fdopendir が返した有効なストリーム。
                let ent = unsafe { readdir(self.dirp) };
                if ent.is_null() {
                    break;
                }
                // SAFETY: readdir が返した項目の d_name は NUL で終わる。次の readdir まで有効。
                let name = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
                f(name.to_bytes());
            }
            true
        }

        fn name_max(&mut self, parent: &[u8]) -> NameMax {
            // 上限が無い (`-1` で errno がそのまま) と失敗を区別するため、errno を 0 にしてから呼ぶ
            let n = match self.sdir() {
                Some(fd) => {
                    set_errno(0);
                    // SAFETY: fd は開いた記述子。
                    unsafe { libc::fpathconf(fd, libc::_PC_NAME_MAX) }
                }
                None => {
                    let Ok(p) = c_path(parent) else {
                        return NameMax::Error;
                    };
                    set_errno(0);
                    // SAFETY: p は NUL で終わる有効な文字列。
                    unsafe { libc::pathconf(p.as_ptr(), libc::_PC_NAME_MAX) }
                }
            };
            let err = errno();
            match u64::try_from(n) {
                Ok(n) => NameMax::Limit(n),
                Err(_) if err == 0 => NameMax::Unlimited,
                Err(_) => NameMax::Error,
            }
        }

        fn rename(
            &mut self,
            from: &[u8],
            to: &[u8],
            base_offset: usize,
            noreplace: bool,
        ) -> io::Result<()> {
            let (fd, from, to) = match self.sdir() {
                Some(fd) => (fd, &from[base_offset..], &to[base_offset..]),
                None => (self.dir_fd, from, to),
            };
            let (from, to) = (c_path(from)?, c_path(to)?);
            // SAFETY: fd は AT_FDCWD か、この構造体が借りている (または所有している) 開いた記述子で、
            // 呼び出しの間は閉じない。
            let fd = (fd != libc::AT_FDCWD).then(|| unsafe { BorrowedFd::borrow_raw(fd) });
            crate::rename::renameatu(fd, &from, fd, &to, noreplace)
        }

        fn finish(&mut self) {
            self.close();
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::io;
    use std::path::{Path, PathBuf};

    use super::{BackupFs, NameMax};

    /// 実際のディレクトリでの [`BackupFs`]。名前は起点のディレクトリ (`None` は現在の
    /// ディレクトリ) からの相対名。使い回してよい (状態を持たない)。
    #[derive(Debug)]
    pub struct DirFs<'a> {
        dir: Option<&'a Path>,
    }

    impl DirFs<'static> {
        /// 現在のディレクトリからの名前で操作する。
        pub fn cwd() -> DirFs<'static> {
            DirFs::new(None)
        }
    }

    impl<'a> DirFs<'a> {
        /// ディレクトリ `dir` (`None` は現在のディレクトリ) からの相対名で操作する。
        pub fn new(dir: Option<&'a Path>) -> DirFs<'a> {
            DirFs { dir }
        }

        fn join(&self, name: &[u8]) -> PathBuf {
            let name = crate::osstr::from_bytes(name);
            match self.dir {
                Some(d) => d.join(name),
                None => PathBuf::from(name),
            }
        }
    }

    impl BackupFs for DirFs<'_> {
        fn read_names(&mut self, parent: &[u8], f: &mut dyn FnMut(&[u8])) -> bool {
            // 開いたままにはせず、毎回読み直す
            let Ok(it) = std::fs::read_dir(self.join(parent)) else {
                return false;
            };
            for ent in it {
                let Ok(ent) = ent else {
                    break;
                };
                f(&crate::osstr::to_bytes(&ent.file_name()));
            }
            true
        }

        fn name_max(&mut self, _parent: &[u8]) -> NameMax {
            // NTFS・ReFS・FAT32 (長い名前) の上限
            NameMax::Limit(255)
        }

        fn rename(
            &mut self,
            from: &[u8],
            to: &[u8],
            _base_offset: usize,
            noreplace: bool,
        ) -> io::Result<()> {
            crate::rename::rename(&self.join(from), &self.join(to), noreplace)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeFs {
        names: Vec<String>,
        name_max: NameMax,
        dirs: Vec<Vec<u8>>,
        opened: bool,
        /// 名前を変えるときに、先に作られている名前 (競合を模す)。名前の変更が `EEXIST` で失敗し、
        /// その名前を `names` に加える。
        racers: Vec<String>,
        /// 競合した名前を一覧に加えない (読めない親ディレクトリ・大文字と小文字を区別しない
        /// ファイルシステムを模す)。
        hidden_racers: bool,
        finished: usize,
        renames: Vec<(String, String, bool)>,
        name_max_calls: usize,
    }

    impl BackupFs for FakeFs {
        fn read_names(&mut self, parent: &[u8], f: &mut dyn FnMut(&[u8])) -> bool {
            self.dirs.push(parent.to_vec());
            self.opened = true;
            for n in &self.names {
                f(n.as_bytes());
            }
            true
        }
        fn name_max(&mut self, _parent: &[u8]) -> NameMax {
            self.name_max_calls += 1;
            self.name_max
        }
        fn rename(
            &mut self,
            from: &[u8],
            to: &[u8],
            base_offset: usize,
            noreplace: bool,
        ) -> io::Result<()> {
            let s = |b: &[u8]| String::from_utf8(b.to_vec()).unwrap();
            let (from, to) = if self.opened {
                (s(&from[base_offset..]), s(&to[base_offset..]))
            } else {
                (s(from), s(to))
            };
            self.renames.push((from, to.clone(), noreplace));
            if let Some(i) = self.racers.iter().position(|r| *r == to) {
                let r = self.racers.remove(i);
                if !self.hidden_racers {
                    self.names.push(r);
                }
                if noreplace {
                    return Err(io::Error::from(io::ErrorKind::AlreadyExists));
                }
            }
            if noreplace && self.names.contains(&to) {
                return Err(io::Error::from(io::ErrorKind::AlreadyExists));
            }
            Ok(())
        }
        fn finish(&mut self) {
            self.opened = false;
            self.finished += 1;
        }
    }

    fn fake(names: &[&str]) -> FakeFs {
        FakeFs {
            names: names.iter().map(|s| s.to_string()).collect(),
            name_max: NameMax::Limit(255),
            dirs: Vec::new(),
            opened: false,
            racers: Vec::new(),
            hidden_racers: false,
            finished: 0,
            renames: Vec::new(),
            name_max_calls: 0,
        }
    }

    fn find(fs: &mut FakeFs, file: &str, t: BackupType, suffix: &str) -> String {
        fs.opened = false;
        String::from_utf8(find_backup_file_name(
            fs,
            file.as_bytes(),
            t,
            suffix.as_bytes(),
        ))
        .unwrap()
    }

    fn rename(fs: &mut FakeFs, file: &str, t: BackupType, suffix: &str) -> io::Result<String> {
        fs.opened = false;
        backup_file_rename(fs, file.as_bytes(), t, suffix.as_bytes())
            .map(|s| String::from_utf8(s).unwrap())
    }

    #[test]
    fn versions() {
        use BackupType::{Numbered, NumberedExisting, Simple};
        assert_eq!(get_version("c", None, false), Ok(NumberedExisting));
        assert_eq!(get_version("c", Some(b""), false), Ok(NumberedExisting));
        assert_eq!(get_version("c", Some(b"nu"), false), Ok(Numbered));
        assert_eq!(get_version("c", Some(b"ne"), false), Ok(Simple));
        assert_eq!(get_version("c", Some(b"o"), false), Ok(BackupType::None));
        assert!(get_version("c", Some(b"n"), false).is_err());
        assert_eq!(
            xget_version("c", Some(b""), Some(b"t"), false),
            Ok(Numbered)
        );
        assert_eq!(xget_version("c", None, None, false), Ok(NumberedExisting));
        assert_eq!(
            xget_version("c", Some(b"s"), Some(b"bad"), false),
            Ok(Simple)
        );
        let e = xget_version("c", None, Some(b"bad"), false).unwrap_err();
        assert!(e
            .0
            .starts_with("invalid argument 'bad' for '$VERSION_CONTROL'\n"));
    }

    #[test]
    fn suffixes() {
        assert_eq!(simple_backup_suffix(None, None), b"~");
        assert_eq!(simple_backup_suffix(Some(b".b"), Some(b".e")), b".b");
        assert_eq!(simple_backup_suffix(None, Some(b".e")), b".e");
        assert_eq!(simple_backup_suffix(Some(b""), Some(b".e")), b"~");
        assert_eq!(simple_backup_suffix(Some(b"a/b"), None), b"~");
        assert_eq!(simple_backup_suffix(Some(b"/b"), None), b"~");
        assert_eq!(simple_backup_suffix(Some(b"b/"), None), b"b/");
    }

    #[test]
    fn numbered() {
        use BackupType::{Numbered, NumberedExisting, Simple};
        let mut fs = fake(&[]);
        assert_eq!(find(&mut fs, "d/f", Numbered, "~"), "d/f.~1~");
        assert_eq!(fs.dirs, [b"d/.".to_vec()]);
        assert_eq!(find(&mut fs, "f", NumberedExisting, ".s"), "f.s");
        assert_eq!(find(&mut fs, "f", Simple, ".s"), "f.s");
        assert_eq!(find(&mut fs, "d//f//", Numbered, "~"), "d//f.~1~");
        let mut fs = fake(&[
            "f.~1~", "f.~3~", "f.~2~", "f.~10x~", "f.~01~", "g.~20~", "f.~",
        ]);
        assert_eq!(find(&mut fs, "f", Numbered, "~"), "f.~4~");
        assert_eq!(find(&mut fs, "f", NumberedExisting, "~"), "f.~4~");
        let mut fs = fake(&["f.~9~", "f.~8~"]);
        assert_eq!(find(&mut fs, "f", Numbered, "~"), "f.~10~");
        assert_eq!(find(&mut fs, "f", NumberedExisting, "~"), "f.~10~");
        let mut fs = fake(&["f.~99~", "f.~100~", "f.~7~"]);
        assert_eq!(find(&mut fs, "f", Numbered, "~"), "f.~101~");
        let mut fs = fake(&["f.~199~"]);
        assert_eq!(find(&mut fs, "f", Numbered, "~"), "f.~200~");
        // `f.~1~` だけがある existing は番号付き
        let mut fs = fake(&["f.~1~"]);
        assert_eq!(find(&mut fs, "f", NumberedExisting, "~"), "f.~2~");
    }

    #[test]
    fn long_names() {
        use BackupType::{NumberedExisting, Simple};
        let mut fs = fake(&[]);
        let long = "x".repeat(254);
        // 番号付きが無い existing は単純な名前になり、長さを調べる。上限 255 から 1 を引いた 254 を
        // 超えるので `~` 1 文字に置き換え、さらに 1 文字削る
        let got = find(&mut fs, &long, NumberedExisting, "0");
        assert_eq!(got, format!("{}~", "x".repeat(253)));
        let got = find(&mut fs, &"x".repeat(250), NumberedExisting, "0123456789");
        assert_eq!(got, format!("{}~", "x".repeat(250)));
        let got = find(&mut fs, &"x".repeat(253), NumberedExisting, "0");
        assert_eq!(got, format!("{}0", "x".repeat(253)));
        // simple では切り詰めない (gnulib は接尾辞を付けるだけ)
        let got = find(&mut fs, &"x".repeat(253), Simple, "0123");
        assert_eq!(got, format!("{}0123", "x".repeat(253)));
        fs.name_max = NameMax::Error;
        let got = find(&mut fs, &long, NumberedExisting, "0");
        assert_eq!(got, format!("{long}0"));
        fs.name_max = NameMax::Unlimited;
        assert_eq!(
            find(&mut fs, "abcdefghijklmn", NumberedExisting, "~"),
            "abcdefghijklm~"
        );
        assert_eq!(
            find(&mut fs, "abcdefghijklm", NumberedExisting, "~"),
            "abcdefghijklm~"
        );
        assert_eq!(
            find(&mut fs, "abcdefghijklmn", Simple, "~"),
            "abcdefghijklmn~"
        );
    }

    #[test]
    fn rename_numbered_existing_names() {
        use BackupType::{Numbered, NumberedExisting, Simple};
        let mut fs = fake(&["f.~1~", "f.~2~"]);
        assert_eq!(rename(&mut fs, "d/f", Numbered, "~").unwrap(), "d/f.~3~");
        // 開いたディレクトリからの最後の要素の名前で、置き換えずに変える
        assert_eq!(fs.renames, [("f".into(), "f.~3~".into(), true)]);
        let mut fs = fake(&["f.~1~"]);
        assert_eq!(
            rename(&mut fs, "f", NumberedExisting, "~").unwrap(),
            "f.~2~"
        );
        // 番号付きが無い existing と simple は単純な名前で、置き換える
        let mut fs = fake(&["f~"]);
        assert_eq!(rename(&mut fs, "f", NumberedExisting, "~").unwrap(), "f~");
        assert_eq!(rename(&mut fs, "f", Simple, "~").unwrap(), "f~");
        assert_eq!(
            fs.renames,
            [
                ("f".into(), "f~".into(), false),
                ("f".into(), "f~".into(), false)
            ]
        );
    }

    #[test]
    fn rename_retries_on_eexist() {
        use BackupType::{Numbered, NumberedExisting, Simple};
        // 読んだ後に他のプロセスが f.~3~ と f.~4~ を作った: 読み直して f.~5~ にする
        let mut fs = fake(&["f.~1~", "f.~2~"]);
        fs.racers = vec!["f.~3~".into(), "f.~4~".into()];
        assert_eq!(rename(&mut fs, "f", Numbered, "~").unwrap(), "f.~5~");
        let tried: Vec<_> = fs.renames.iter().map(|r| r.1.as_str()).collect();
        assert_eq!(tried, ["f.~3~", "f.~4~", "f.~5~"]);
        assert_eq!(fs.dirs.len(), 3);
        // 番号付きが無い場合の f.~1~ の競合 (numbered)
        let mut fs = fake(&[]);
        fs.racers = vec!["f.~1~".into()];
        assert_eq!(rename(&mut fs, "f", Numbered, "~").unwrap(), "f.~2~");
        // 9 の繰り上がりの競合
        let mut fs = fake(&["f.~9~"]);
        fs.racers = vec!["f.~10~".into()];
        assert_eq!(rename(&mut fs, "f", Numbered, "~").unwrap(), "f.~11~");
        // 単純なバックアップの EEXIST (空でないディレクトリ) は試し直さない
        let mut fs = fake(&[]);
        fs.racers = vec!["f~".into()];
        fs.names = vec!["f~".into()];
        struct Eexist(FakeFs);
        impl BackupFs for Eexist {
            fn read_names(&mut self, p: &[u8], f: &mut dyn FnMut(&[u8])) -> bool {
                self.0.read_names(p, f)
            }
            fn name_max(&mut self, p: &[u8]) -> NameMax {
                self.0.name_max(p)
            }
            fn rename(&mut self, f: &[u8], t: &[u8], o: usize, n: bool) -> io::Result<()> {
                self.0.renames.push((String::new(), String::new(), n));
                let _ = (f, t, o);
                Err(io::Error::from(io::ErrorKind::AlreadyExists))
            }
        }
        let mut e = Eexist(fs);
        let r = backup_file_rename(&mut e, b"f", Simple, b"~");
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(e.0.renames.len(), 1);
        let r = backup_file_rename(&mut e, b"f", NumberedExisting, b"~");
        assert!(r.is_err());
        assert_eq!(e.0.renames.len(), 2);
    }

    /// 競合した名前が読み直しても一覧に現れない: 同じ名前で試し続けず、EEXIST で終える。
    #[test]
    fn rename_racer_not_listed() {
        use BackupType::{Numbered, NumberedExisting};
        for t in [Numbered, NumberedExisting] {
            // 既存の f.~1~ があるので 1 回目は (existing でも) f.~2~。競合した f.~2~ は一覧に
            // 現れない
            let mut fs = fake(&["f.~1~"]);
            fs.hidden_racers = true;
            fs.racers = vec!["f.~2~".into()];
            let e = rename(&mut fs, "f", t, "~").unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
            // 読み直しでは f.~1~ が見つかり、候補 f.~2~ 以上の番号は無いので New: 試し直さない
            assert_eq!(fs.renames.len(), 1, "{t:?}");
            assert_eq!(fs.finished, 1);
        }
        let mut fs = fake(&[]);
        fs.hidden_racers = true;
        fs.racers = vec!["f.~1~".into()];
        let e = rename(&mut fs, "f", Numbered, "~").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        let tried: Vec<_> = fs.renames.iter().map(|r| r.1.as_str()).collect();
        assert_eq!(tried, ["f.~1~"]);
    }

    #[test]
    fn rename_long_names() {
        use BackupType::{Numbered, Simple};
        let mut fs = fake(&[]);
        // 長すぎて切り詰めた名前は、競合しても試し直さない (gnulib の `extended` が偽)
        let long = "x".repeat(252);
        fs.racers = vec![format!("{}~", "x".repeat(252))];
        let r = rename(&mut fs, &long, Numbered, "~");
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs.renames.len(), 1);
        assert_eq!(fs.renames[0].1, format!("{}~", "x".repeat(252)));
        // 切り詰めなかった長い名前は試し直す。pathconf は 1 度だけ
        let mut fs = fake(&[]);
        let name = "y".repeat(240);
        fs.racers = vec![format!("{name}.~1~")];
        let got = rename(&mut fs, &name, Numbered, "~").unwrap();
        assert_eq!(got, format!("{name}.~2~"));
        assert_eq!(fs.name_max_calls, 1);
        // すべて 9 の番号の次で長くなる場合は長さを調べる
        let name = "z".repeat(250);
        let mut fs = fake(&[]);
        fs.names = vec![format!("{name}.~99~")];
        let got = rename(&mut fs, &name, Numbered, "~").unwrap();
        assert_eq!(got, format!("{name}~"));
        assert_eq!(fs.renames[0].1, format!("{name}~"));
        // simple は切り詰めない
        let mut fs = fake(&[]);
        let got = rename(&mut fs, &"w".repeat(254), Simple, "~~").unwrap();
        assert_eq!(got, format!("{}~~", "w".repeat(254)));
    }

    /// 実際のディレクトリでの名前の変更。
    #[test]
    fn rename_real_dir() {
        use BackupType::{Numbered, NumberedExisting, Simple};
        let dir = std::env::temp_dir().join(format!("fsh-backup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let p = |n: &str| dir.join(n);
        let file = crate::osstr::to_bytes(p("f").as_os_str()).into_owned();
        let w = |n: &str, c: &str| std::fs::write(p(n), c).unwrap();
        let r = |n: &str| std::fs::read_to_string(p(n)).unwrap();
        w("f", "1");
        w("f.~1~", "old");
        let b = backup_file_rename(&mut DirFs::new(None), &file, Numbered, b"~").unwrap();
        assert_eq!(b, crate::osstr::to_bytes(p("f.~2~").as_os_str()).as_ref());
        assert_eq!(r("f.~2~"), "1");
        assert!(!p("f").exists());
        w("f", "2");
        backup_file_rename(&mut DirFs::new(None), &file, NumberedExisting, b"~").unwrap();
        assert_eq!(r("f.~3~"), "2");
        w("f", "3");
        w("f.b", "old");
        backup_file_rename(&mut DirFs::new(None), &file, Simple, b".b").unwrap();
        assert_eq!(r("f.b"), "3");
        // 決めた名前を名前の変更の直前に他のプロセスが作った (EEXIST の競合): その名前は
        // 置き換えず、ディレクトリを読み直して次の番号にする
        struct Racer<'a> {
            inner: DirFs<'a>,
            dir: &'a std::path::Path,
            left: usize,
        }
        impl BackupFs for Racer<'_> {
            fn read_names(&mut self, p: &[u8], f: &mut dyn FnMut(&[u8])) -> bool {
                self.inner.read_names(p, f)
            }
            fn name_max(&mut self, p: &[u8]) -> NameMax {
                self.inner.name_max(p)
            }
            fn rename(&mut self, f: &[u8], t: &[u8], o: usize, n: bool) -> io::Result<()> {
                if self.left > 0 {
                    self.left -= 1;
                    let base = crate::osstr::from_bytes(&t[o..]);
                    std::fs::write(self.dir.join(base), "racer").unwrap();
                }
                self.inner.rename(f, t, o, n)
            }
        }
        w("f", "4");
        let mut racer = Racer {
            inner: DirFs::new(None),
            dir: &dir,
            left: 2,
        };
        let b = backup_file_rename(&mut racer, &file, Numbered, b"~").unwrap();
        assert_eq!(b, crate::osstr::to_bytes(p("f.~6~").as_os_str()).as_ref());
        assert_eq!(r("f.~4~"), "racer");
        assert_eq!(r("f.~5~"), "racer");
        assert_eq!(r("f.~6~"), "4");
        // 無いファイルは ENOENT
        let e = backup_file_rename(&mut DirFs::new(None), &file, Numbered, b"~").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        // 長い名前: 上限を超えるので切り詰める (255 - 1 = 254 文字)
        let long = "L".repeat(252);
        w(&long, "x");
        let lf = crate::osstr::to_bytes(p(&long).as_os_str()).into_owned();
        let b = backup_file_rename(&mut DirFs::new(None), &lf, Numbered, b"~").unwrap();
        assert!(b.ends_with(format!("{long}~").as_bytes()));
        assert_eq!(r(&format!("{long}~")), "x");
        #[cfg(unix)]
        {
            // 記述子からの相対名
            use std::os::fd::AsFd;
            let d = std::fs::File::open(&dir).unwrap();
            w("g", "g");
            let b =
                backup_file_rename(&mut DirFs::new(Some(d.as_fd())), b"g", Numbered, b"~").unwrap();
            assert_eq!(b, b"g.~1~");
            assert_eq!(r("g.~1~"), "g");
            let b = find_backup_file_name(&mut DirFs::new(Some(d.as_fd())), b"g", Numbered, b"~");
            assert_eq!(b, b"g.~2~");
        }
        // 1 つの DirFs を親の異なるファイルに使い回す (開いた親ディレクトリは処理ごとに閉じる)
        std::fs::create_dir(p("a")).unwrap();
        std::fs::create_dir(p("b")).unwrap();
        w("a/f", "af");
        w("a/g", "ag");
        w("a/g~", "ag-old");
        w("a/f.~1~", "af1");
        w("b/g", "bg");
        let af = crate::osstr::to_bytes(p("a/f").as_os_str()).into_owned();
        let bg = crate::osstr::to_bytes(p("b/g").as_os_str()).into_owned();
        let mut fs = DirFs::cwd();
        let b = backup_file_rename(&mut fs, &af, NumberedExisting, b"~").unwrap();
        assert!(b.ends_with(b"f.~2~"));
        let b = backup_file_rename(&mut fs, &bg, NumberedExisting, b"~").unwrap();
        assert_eq!(b, crate::osstr::to_bytes(p("b/g~").as_os_str()).as_ref());
        assert_eq!(r("b/g~"), "bg");
        assert!(!p("b/g").exists());
        assert_eq!(r("a/g"), "ag");
        assert_eq!(r("a/g~"), "ag-old");
        assert_eq!(r("a/f.~2~"), "af");
        let b = find_backup_file_name(&mut fs, &af, NumberedExisting, b"~");
        assert!(b.ends_with(b"a/f.~3~") || b.ends_with(b"a\\f.~3~"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
