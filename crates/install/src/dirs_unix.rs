//! `-d`・`-D` のディレクトリの作成 (Unix)。gnulib の `mkancesdirs`・`make_dir_parents`・
//! `dirchownmod` と、install の `make_ancestor` を移植する。
//!
//! GNU は途中のディレクトリへ `chdir` しながら作る (`savewd_chdir`)。ここでは作業ディレクトリを
//! 変えず、代わりに途中のディレクトリを記述子で開いて、次の要素はその記述子からの相対名で扱う
//! (`mkdirat`・`openat`)。名前を先頭から辿り直さないので、作ったディレクトリを途中で
//! シンボリックリンクに差し替えられても、その先には作らない (作ったディレクトリは
//! `O_NOFOLLOW` で開く。GNU の `SAVEWD_CHDIR_NOFOLLOW`)。最後の要素の所有者・モードも、
//! 開いた記述子で `fstat`・`fchown`・`fchmod` する (GNU と同じ)。
//!
//! 開くのが `EACCES` で失敗した場合 (読み取りの権限が無いディレクトリ) は、GNU は `chdir` する
//! (検索の権限だけ要る)。ここでは途中のディレクトリは検索だけのために開き (Linux の `O_PATH`・
//! macOS の `O_SEARCH`)、最後の要素は親の記述子からの相対名で設定する。途中のディレクトリに
//! 入るときは、`chdir` と同じく検索の権限 (`faccessat (X_OK, AT_EACCESS)`) も確かめる。

use std::ffi::{CStr, CString};

use libc::c_int;

use crate::{ancestor_components, dir_chmod_mode, need_chown, AncestorError};

// 32bit の glibc では、libc クレートの `fstat`・`fstatat` は LFS でない版に結び付き、i ノード番号
// などが 32bit に収まらないファイルシステムで `EOVERFLOW` になる。64bit 版を使う
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
use libc::{fstat as fstat64, fstatat as fstatat64, stat as Stat64};
#[cfg(all(target_os = "linux", target_env = "gnu"))]
use libc::{fstat64, fstatat64, stat64 as Stat64};

/// ディレクトリを開くフラグ (gnulib の `savewd_chdir` と同じ。`O_CLOEXEC` を加える)。
const OPEN_FLAGS: c_int =
    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOCTTY | libc::O_NONBLOCK | libc::O_CLOEXEC;

/// 検索だけのために開くフラグ (読み取りの権限が無いディレクトリも開ける)。
#[cfg(any(target_os = "linux", target_os = "android"))]
const O_SEARCH_ONLY: c_int = libc::O_PATH;
#[cfg(target_vendor = "apple")]
const O_SEARCH_ONLY: c_int = libc::O_SEARCH;
#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
const O_SEARCH_ONLY: c_int = libc::O_RDONLY;

/// 親ディレクトリ (`AT_FDCWD` か、開いた記述子)。
#[derive(Debug)]
pub struct Parent(c_int);

impl Parent {
    fn cwd() -> Parent {
        Parent(libc::AT_FDCWD)
    }
}

impl Drop for Parent {
    fn drop(&mut self) {
        if self.0 >= 0 {
            // SAFETY: self.0 はこの構造体が所有する、開いた記述子。
            unsafe { libc::close(self.0) };
        }
    }
}

fn errno() -> i32 {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(libc::EIO)
}

fn cpath(name: &[u8]) -> Result<CString, i32> {
    CString::new(name).map_err(|_| libc::EINVAL)
}

fn check(r: c_int) -> Result<(), i32> {
    if r == 0 {
        Ok(())
    } else {
        Err(errno())
    }
}

/// `fstat`・`fstatat` の結果のうち使う部分 (モード・所有者・グループ)。
#[derive(Clone, Copy, Debug)]
struct Stat {
    mode: u32,
    uid: u32,
    gid: u32,
}

#[allow(
    clippy::unnecessary_cast,
    reason = "mode_t が u32 のプラットフォームでは変換が不要になる (expect はプラットフォームにより外れる)"
)]
fn to_stat(st: &Stat64) -> Stat {
    Stat {
        mode: st.st_mode as u32,
        uid: st.st_uid,
        gid: st.st_gid,
    }
}

fn fstat(fd: c_int) -> Result<Stat, i32> {
    let mut st = std::mem::MaybeUninit::<Stat64>::uninit();
    // SAFETY: st は stat 構造体の大きさの書き込み先。fd が無効なら EBADF で失敗するだけ。
    check(unsafe { fstat64(fd, st.as_mut_ptr()) })?;
    // SAFETY: fstat が成功したので st は初期化済み。
    Ok(to_stat(unsafe { &st.assume_init() }))
}

fn fstatat(dir: &Parent, name: &CStr, flags: c_int) -> Result<Stat, i32> {
    let mut st = std::mem::MaybeUninit::<Stat64>::uninit();
    // SAFETY: name は NUL で終わる有効な文字列、st は stat 構造体の大きさの書き込み先。
    check(unsafe { fstatat64(dir.0, name.as_ptr(), st.as_mut_ptr(), flags) })?;
    // SAFETY: fstatat が成功したので st は初期化済み。
    Ok(to_stat(unsafe { &st.assume_init() }))
}

fn openat(dir: &Parent, name: &CStr, flags: c_int) -> Result<Parent, i32> {
    // SAFETY: name は NUL で終わる有効な文字列。
    let fd = unsafe { libc::openat(dir.0, name.as_ptr(), flags) };
    if fd < 0 {
        Err(errno())
    } else {
        Ok(Parent(fd))
    }
}

/// 開いたディレクトリ `dir` を検索できるか (GNU で `chdir` が成功するか。実効 ID で調べる)。
fn can_search(dir: &Parent) -> Result<(), i32> {
    // SAFETY: 引数は NUL で終わる有効な文字列。
    check(unsafe { libc::faccessat(dir.0, c".".as_ptr(), libc::X_OK, libc::AT_EACCESS) })
}

/// 検索だけのために開く。macOS 13 未満では `O_SEARCH` が `EINVAL` になるので、`O_RDONLY` で
/// 開き直す (cp の `target_directory_operand` と同じ)。
fn open_search_only(dir: &Parent, name: &CStr, nf: c_int) -> Result<Parent, i32> {
    let r = openat(
        dir,
        name,
        O_SEARCH_ONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | nf,
    );
    if cfg!(target_vendor = "apple") && r.as_ref().is_err_and(|&e| e == libc::EINVAL) {
        return openat(
            dir,
            name,
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | nf,
        );
    }
    r
}

/// `dir` の中のディレクトリ `name` に入る (gnulib の `savewd_chdir` の代わり)。`nofollow` なら
/// シンボリックリンクを辿らない。`chdir` と同じく検索の権限を要り、エラーも `chdir` と同じ
/// `errno` になる。
fn enter(dir: &Parent, name: &[u8], nofollow: bool) -> Result<Parent, i32> {
    let p = cpath(name)?;
    let nf = if nofollow { libc::O_NOFOLLOW } else { 0 };
    let fd = match openat(dir, &p, OPEN_FLAGS | nf) {
        // 読めないディレクトリ: GNU は chdir する (検索の権限だけ要る)
        Err(libc::EACCES) => open_search_only(dir, &p, nf)?,
        r => r?,
    };
    can_search(&fd)?;
    Ok(fd)
}

/// gnulib の `mkancesdirs`。途中のディレクトリを `mode` で作り、作ったら `announce` を呼ぶ
/// (先頭からそのディレクトリまでの名前)。成功なら最後の要素の親と、最後の要素の先頭の位置。
pub fn mkancesdirs(
    file: &[u8],
    mode: u32,
    announce: &mut dyn FnMut(&[u8]),
) -> Result<(Parent, usize), AncestorError> {
    let (components, last) = ancestor_components(file);
    let Some(&(_, last_sep)) = components.last() else {
        return Ok((Parent::cwd(), last));
    };
    // 高速化: 最後の途中のディレクトリまでを一度に開けるなら、途中のディレクトリはすべてある。
    // GNU の手順でも何も作らず (mkdir はすべて EEXIST になる)、既存のディレクトリはシンボリック
    // リンクを辿って入るので、結果は同じ
    if let Ok(parent) = enter(&Parent::cwd(), &file[..last_sep], false) {
        return Ok((parent, last));
    }
    let mut parent = Parent::cwd();
    // gnulib と同じく、mkdir に失敗した要素では前の要素の値を保つ
    let mut made = false;
    for (start, sep) in components {
        let name = &file[start..sep];
        // "." は作業ディレクトリを変えないので飛ばす
        if name == b"." {
            continue;
        }
        let mut make_dir_errno = 0;
        // ".." は親があれば必ずあるので作らない
        if name == b".." {
            made = false;
        } else {
            match mkdir(&parent, file, name, mode) {
                Ok(()) => {
                    made = true;
                    announce(&file[..sep]);
                }
                Err(e) => make_dir_errno = e,
            }
        }
        match enter(&parent, name, made) {
            Ok(p) => parent = p,
            Err(e) => {
                let errno = if make_dir_errno != 0 && e == libc::ENOENT {
                    make_dir_errno
                } else {
                    e
                };
                return Err(AncestorError { errno, len: sep });
            }
        }
    }
    Ok((parent, last))
}

/// `parent` の中に `name` を作る (`mkdirat`)。`_full` は先頭からの名前 (Windows で使う)。
pub fn mkdir(parent: &Parent, _full: &[u8], name: &[u8], mode: u32) -> Result<(), i32> {
    let p = cpath(name)?;
    // SAFETY: p は NUL で終わる有効な文字列。モードは 0o7777 以下で mode_t に収まる。
    check(unsafe { libc::mkdirat(parent.0, p.as_ptr(), (mode & 0o7777) as libc::mode_t) })
}

/// gnulib の `dirchownmod`。`made` は `name` をこの実行で作ったか (GNU の `mkdir_mode != -1`)。
/// 作ったならシンボリックリンクを辿らない。
#[expect(
    clippy::too_many_arguments,
    reason = "gnulib の dirchownmod と同じ引数"
)]
pub fn dirchownmod(
    parent: &Parent,
    _full: &[u8],
    name: &[u8],
    made: bool,
    owner: u32,
    group: u32,
    mode: u32,
    mode_bits: u32,
) -> Result<(), i32> {
    let p = cpath(name)?;
    let nf = if made { libc::O_NOFOLLOW } else { 0 };
    match openat(parent, &p, OPEN_FLAGS | nf) {
        Ok(dir) => {
            // O_DIRECTORY で開けたのでディレクトリ
            let st = fstat(dir.0)?;
            let chowned = need_chown(st.uid, st.gid, owner, group);
            if chowned {
                // SAFETY: dir.0 は開いた記述子。
                check(unsafe { libc::fchown(dir.0, owner, group) })?;
            }
            if let Some(m) = dir_chmod_mode(st.mode, chowned, mode, mode_bits) {
                // SAFETY: dir.0 は開いた記述子。モードは 0o7777 以下で mode_t に収まる。
                check(unsafe { libc::fchmod(dir.0, m as libc::mode_t) })?;
            }
            // GNU と同じく閉じるエラーも失敗とする
            let fd = dir.0;
            std::mem::forget(dir);
            // SAFETY: fd は開いた記述子で、所有者 (dir) は forget したのでここで一度だけ閉じる。
            check(unsafe { libc::close(fd) })
        }
        Err(libc::EACCES) => {
            // 読めないディレクトリ: GNU は chdir して (できなければそのまま) 名前で設定する
            #[cfg(any(target_os = "linux", target_os = "android"))]
            {
                chownmod_unreadable(parent, &p, made, owner, group, mode, mode_bits)
            }
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            {
                chownmod_by_name(parent, &p, made, owner, group, mode, mode_bits)
            }
        }
        Err(e) => Err(e),
    }
}

/// 読めないディレクトリの所有者・モードを設定する (Linux)。`O_PATH` で開いた記述子で `fstat`・
/// `fchownat (AT_EMPTY_PATH)`・`fchmodat2 (AT_EMPTY_PATH)` する (使えなければ `/proc/self/fd/N` を
/// `chmod`。どちらも使えなければ名前で設定する)。名前を一度だけ辿るので、途中ですり替えられても
/// 調べたものと別のファイルを変えない (GNU は名前で設定するので競合が残る)。
#[cfg(any(target_os = "linux", target_os = "android"))]
fn chownmod_unreadable(
    parent: &Parent,
    p: &CStr,
    made: bool,
    owner: u32,
    group: u32,
    mode: u32,
    mode_bits: u32,
) -> Result<(), i32> {
    let nf = if made { libc::O_NOFOLLOW } else { 0 };
    // O_DIRECTORY なので、シンボリックリンク (辿らない場合) やファイルなら ENOTDIR
    let dir = openat(
        parent,
        p,
        libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC | nf,
    )?;
    let st = fstat(dir.0)?;
    let chowned = need_chown(st.uid, st.gid, owner, group);
    if chowned {
        // SAFETY: 引数は NUL で終わる有効な文字列、dir.0 は開いた記述子。
        check(unsafe { libc::fchownat(dir.0, c"".as_ptr(), owner, group, libc::AT_EMPTY_PATH) })?;
    }
    let Some(m) = dir_chmod_mode(st.mode, chowned, mode, mode_bits) else {
        return Ok(());
    };
    match fchmodat2_empty_path(dir.0, m) {
        Err(libc::ENOSYS | libc::EINVAL | libc::EPERM | libc::EOPNOTSUPP) => {}
        r => return r,
    }
    let proc_path = CString::new(format!("/proc/self/fd/{}", dir.0))
        .expect("数字だけの文字列に NUL は含まれない");
    // SAFETY: proc_path は NUL で終わる有効な文字列。
    match check(unsafe { libc::chmod(proc_path.as_ptr(), m as libc::mode_t) }) {
        // /proc が無い: GNU と同じく名前で設定する
        Err(libc::ENOENT) => {}
        r => return r,
    }
    chmod_by_name(parent, p, made, m)
}

/// `fchmodat2 (fd, "", mode, AT_EMPTY_PATH)` のシステムコール (Linux 6.6 以降)。番号がわかっている
/// アーキテクチャ以外では `ENOSYS`。
#[cfg(any(target_os = "linux", target_os = "android"))]
fn fchmodat2_empty_path(fd: c_int, mode: u32) -> Result<(), i32> {
    // fsh_common::perm の fchmodat2 と同じく番号を書く (452 を使うアーキテクチャだけ)
    #[cfg(any(
        target_arch = "x86",
        all(target_arch = "x86_64", target_pointer_width = "64"),
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "riscv64"
    ))]
    {
        const SYS_FCHMODAT2: libc::c_long = 452;
        // SAFETY: 引数は fchmodat2 の (int, const char *, mode_t, unsigned int)。名前は NUL で
        // 終わる空の文字列。
        let rc = unsafe {
            libc::syscall(
                SYS_FCHMODAT2,
                fd,
                c"".as_ptr(),
                mode as libc::c_uint,
                libc::AT_EMPTY_PATH as libc::c_uint,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(errno())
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
        let _ = (fd, mode);
        Err(libc::ENOSYS)
    }
}

/// 名前で所有者・モードを設定する (GNU の `dirchownmod` の記述子を使わない場合。Linux 以外の
/// 読めないディレクトリ)。作ったならシンボリックリンクを辿らない。
#[cfg_attr(
    any(target_os = "linux", target_os = "android"),
    expect(dead_code, reason = "Linux では記述子で設定する")
)]
fn chownmod_by_name(
    parent: &Parent,
    p: &CStr,
    made: bool,
    owner: u32,
    group: u32,
    mode: u32,
    mode_bits: u32,
) -> Result<(), i32> {
    let at = if made { libc::AT_SYMLINK_NOFOLLOW } else { 0 };
    let st = fstatat(parent, p, at)?;
    if !fsh_common::filemode::s_isdir(st.mode) {
        return Err(libc::ENOTDIR);
    }
    let chowned = need_chown(st.uid, st.gid, owner, group);
    if chowned {
        // SAFETY: p は NUL で終わる有効な文字列。
        check(unsafe { libc::fchownat(parent.0, p.as_ptr(), owner, group, at) })?;
    }
    match dir_chmod_mode(st.mode, chowned, mode, mode_bits) {
        Some(m) => chmod_by_name(parent, p, made, m),
        None => Ok(()),
    }
}

/// 名前でモードを設定する (作ったならシンボリックリンクを辿らない)。
fn chmod_by_name(parent: &Parent, p: &CStr, made: bool, m: u32) -> Result<(), i32> {
    if made {
        fsh_common::perm::fchmodat_nofollow(parent.0, p, m)
            .map_err(|e| e.raw_os_error().unwrap_or(libc::EIO))
    } else {
        // SAFETY: p は NUL で終わる有効な文字列。
        check(unsafe { libc::fchmodat(parent.0, p.as_ptr(), m as libc::mode_t, 0) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    fn temp(name: &str) -> std::path::PathBuf {
        let d =
            std::env::temp_dir().join(format!("fsh-install-dirs-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir(&d).unwrap();
        d
    }

    fn open_dir(p: &std::path::Path) -> Parent {
        use std::os::unix::ffi::OsStrExt;
        let c = CString::new(p.as_os_str().as_bytes()).unwrap();
        openat(&Parent::cwd(), &c, OPEN_FLAGS).unwrap()
    }

    /// 作った直後の要素がシンボリックリンクに差し替えられたら、辿らずに失敗し、リンク先を
    /// 変えない (所有者・モードの設定と、途中のディレクトリとしての使用)。
    #[test]
    fn made_component_replaced_by_symlink() {
        let d = temp("swap");
        std::fs::write(d.join("target"), "").unwrap();
        std::fs::set_permissions(d.join("target"), std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::create_dir(d.join("tdir")).unwrap();
        std::fs::set_permissions(d.join("tdir"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let parent = open_dir(&d);
        for target in ["target", "tdir"] {
            // 作った直後に差し替えられた状態
            let _ = std::fs::remove_file(d.join("x"));
            std::os::unix::fs::symlink(target, d.join("x")).unwrap();
            let r = dirchownmod(
                &parent, b"x", b"x", true, NO_ID_TEST, NO_ID_TEST, 0o700, 0o7777,
            );
            assert!(
                matches!(r, Err(libc::ELOOP | libc::ENOTDIR)),
                "{target}: {r:?}"
            );
            assert!(matches!(
                enter(&parent, b"x", true),
                Err(libc::ELOOP | libc::ENOTDIR)
            ));
        }
        let mode = |n: &str| std::fs::metadata(d.join(n)).unwrap().mode() & 0o7777;
        assert_eq!(mode("target"), 0o644);
        assert_eq!(mode("tdir"), 0o755);
        drop(parent);
        std::fs::remove_dir_all(&d).unwrap();
    }

    const NO_ID_TEST: u32 = u32::MAX;

    /// 既存のディレクトリへのシンボリックリンクは辿る (GNU と同じ)。
    #[test]
    fn existing_symlink_to_directory_is_followed() {
        let d = temp("follow");
        std::fs::create_dir(d.join("real")).unwrap();
        std::fs::set_permissions(d.join("real"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("real", d.join("l")).unwrap();
        let parent = open_dir(&d);
        dirchownmod(
            &parent, b"l", b"l", false, NO_ID_TEST, NO_ID_TEST, 0o700, 0o7777,
        )
        .unwrap();
        assert_eq!(
            std::fs::metadata(d.join("real")).unwrap().mode() & 0o7777,
            0o700
        );
        assert!(enter(&parent, b"l", false).is_ok());
        drop(parent);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
