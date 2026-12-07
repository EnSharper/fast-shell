//! ファイルの権限に関わるシステムの処理 (umask の読み書きと、シンボリックリンクを辿らない
//! `chmod`)。
//!
//! モードの文字列の解析と適用は [`crate::modechange`] にある (こちらはシステムコールだけ)。
//! mkfifo・mknod・mkdir・install の `-m`・`--mode` と、chmod の umask の読み取りで使う。

#[cfg(unix)]
use std::ffi::{CString, OsStr};
#[cfg(unix)]
use std::io;

/// 現在の umask を返す (GNU と同じく `umask (0)` で読んで、すぐに元の値へ戻す)。
///
/// 読んでから戻すまでの間は umask が 0 になるため、他のスレッドがその間にファイルを作ると
/// 権限が広くなる。**スレッドを使わない (ファイルを作るスレッドが他に無い) 前提で使うこと。**
/// fast-shell のコマンドは単一スレッドで、起動直後に一度だけ読むことを想定している。
///
/// Windows には umask が無いため、常に 0 を返す。
#[must_use]
pub fn umask() -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: umask は常に成功し、直前の値を返す。すぐに元の値へ戻す。
        let old = unsafe { libc::umask(0) };
        // SAFETY: 同上。
        unsafe { libc::umask(old) };
        old as u32
    }
    #[cfg(not(unix))]
    {
        0
    }
}

/// umask を `mask` にして、直前の値を返す (C の `umask (mask)`)。
///
/// mkdir の `-p` のように、作成する途中のディレクトリと最後のディレクトリで umask を変える
/// 場合や、install のように umask を 0 にしてから作る場合に使う。`mask` は 0o777 の範囲だけが
/// 使われる。プロセス全体の設定なので、[`umask`] と同じくスレッドを使わない前提で使うこと。
///
/// Windows には umask が無いため、何もせずに 0 を返す。
pub fn set_umask(mask: u32) -> u32 {
    #[cfg(unix)]
    {
        // `mode_t` は Linux では u32、macOS では u16。0o777 以下なのでどちらにも収まる
        let mask = (mask & 0o777) as libc::mode_t;
        // SAFETY: umask は常に成功し、直前の値を返す。
        let old = unsafe { libc::umask(mask) };
        old as u32
    }
    #[cfg(not(unix))]
    {
        let _ = mask;
        0
    }
}

#[cfg(unix)]
fn c_path(name: &OsStr) -> io::Result<CString> {
    use std::os::unix::ffi::OsStrExt;
    CString::new(name.as_bytes()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

/// シンボリックリンクを辿らずにモードを `mode` にする (gnulib の `lchmod`)。
///
/// Linux では `name` がシンボリックリンクなら変更せずに `EOPNOTSUPP` を返す (リンクの権限を
/// 変えられないため。gnulib・glibc と同じ)。macOS ではシンボリックリンク自体の権限を変える。`mode` は [`crate::modechange::CHMOD_MODE_BITS`]
/// の範囲のモードのビット (umask は掛からない)。mkfifo・mknod の `-m` で作成後にモードを
/// 設定し直す場合や、mkdir の `-m` で使う。
///
/// gnulib の lchmod.c と同じ順に試す (2 のシンボリックリンクの判定だけは glibc の `fchmodat` と
/// 同じく記述子の stat。gnulib の `readlinkat (fd, "")` は新しいカーネルでは常に 3 へ進んでしまう)。
/// 1. `fchmodat (AT_FDCWD, name, mode, AT_SYMLINK_NOFOLLOW)` (glibc 2.32 以降の Linux・macOS
///    ではこれで完結する。Linux ではシンボリックリンクなら EOPNOTSUPP)。
/// 2. 1 が EOPNOTSUPP・ENOSYS なら、Linux では `O_PATH | O_NOFOLLOW` で開いた記述子の stat で
///    シンボリックリンクでないことを確かめてから `/proc/self/fd/N` を `chmod` する
///    (`/proc` が無ければ 3 へ)。
/// 3. それも使えなければ、`readlink` でシンボリックリンクでないことを確かめてから `chmod` する
///    (間にすり替えられる競合が残るが、gnulib と同じ最後の手段)。
///
/// Unix 専用 (Windows にはモードのビットが無い)。
///
/// # Errors
///
/// `name` に NUL が含まれる (`EINVAL`)・シンボリックリンクである (`EOPNOTSUPP`) 場合と、
/// 各段の `fchmodat`・`open`・`chmod` が失敗した場合 (その `errno`)。
#[cfg(unix)]
pub fn lchmod(name: &OsStr, mode: u32) -> io::Result<()> {
    let path = c_path(name)?;
    // `mode_t` は Linux では u32、macOS では u16。CHMOD_MODE_BITS の範囲に限る
    let mode = (mode & crate::modechange::CHMOD_MODE_BITS) as libc::mode_t;
    // SAFETY: path は NUL で終わる有効な文字列。
    let rc = unsafe {
        libc::fchmodat(
            libc::AT_FDCWD,
            path.as_ptr(),
            mode,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc == 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    // Linux では ENOTSUP と EOPNOTSUPP は同じ値、macOS では別の値
    let code = err.raw_os_error();
    if code != Some(libc::EOPNOTSUPP) && code != Some(libc::ENOTSUP) && code != Some(libc::ENOSYS) {
        return Err(err);
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Some(result) = chmod_via_proc(&path, mode) {
        return result;
    }
    let mut buf = [0u8; 1];
    // SAFETY: path は NUL で終わる有効な文字列で、buf は 1 バイトの書き込み可能な領域。
    if unsafe { libc::readlink(path.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) } >= 0 {
        return Err(io::Error::from_raw_os_error(libc::EOPNOTSUPP));
    }
    // SAFETY: path は NUL で終わる有効な文字列。
    if unsafe { libc::chmod(path.as_ptr(), mode) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// `O_PATH | O_NOFOLLOW` で開いた記述子の stat でシンボリックリンクでないと確かめてから、
/// `/proc/self/fd/N` 経由で `chmod` する (gnulib の `lchmod` の `O_PATH` の経路。判定は glibc の
/// `fchmodat` と同じく記述子の stat。std の `metadata` (statx・fstat64) を使う)。
/// `/proc` が使えない (ENOENT) なら `None`。
#[cfg(any(target_os = "linux", target_os = "android"))]
fn chmod_via_proc(path: &CString, mode: libc::mode_t) -> Option<io::Result<()>> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    // SAFETY: path は NUL で終わる有効な文字列。
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Some(Err(io::Error::last_os_error()));
    }
    // SAFETY: fd は直前に開いた有効な記述子で、ほかに所有者はいない (drop で閉じる)。
    let file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    // シンボリックリンクかどうかは記述子の stat で調べる (O_PATH の記述子への fstat は Linux 3.6
    // 以降。glibc の fchmodat と同じ方法。readlinkat (fd, "") は新しいカーネルでは
    // シンボリックリンクでなくても EINVAL ではなく ENOENT を返すため使わない)。
    // std の metadata は statx・fstat64 を使うため、32 ビットのターゲットでも i-node 番号等が
    // 32 ビットを超えるファイルシステムで EOVERFLOW にならない (libc::fstat は 32 ビット版になる)
    match file.metadata() {
        Ok(meta) if meta.file_type().is_symlink() => {
            // シンボリックリンク (Linux ではリンクの権限を変えられない)
            return Some(Err(io::Error::from_raw_os_error(libc::EOPNOTSUPP)));
        }
        Ok(_) => {}
        Err(e) => return Some(Err(e)),
    }
    let proc_path = CString::new(format!("/proc/self/fd/{}", file.as_raw_fd()))
        .expect("数字だけの文字列に NUL は含まれない");
    // SAFETY: proc_path は NUL で終わる有効な文字列。
    if unsafe { libc::chmod(proc_path.as_ptr(), mode) } == 0 {
        return Some(Ok(()));
    }
    let err = io::Error::last_os_error();
    // /proc が使えない
    if err.raw_os_error() == Some(libc::ENOENT) {
        None
    } else {
        Some(Err(err))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn umask_reads_and_sets() {
        // umask はプロセス全体の設定なので、umask を変えるテストはこの 1 つだけにする
        // (増やすならテスト用の static Mutex で直列化する)
        let before = umask();
        assert_eq!(umask(), before);
        #[cfg(unix)]
        {
            /// assert が途中で失敗しても、後のテストが変えた umask のまま走らないよう戻す。
            struct Restore(u32);
            impl Drop for Restore {
                fn drop(&mut self) {
                    set_umask(self.0);
                }
            }
            let _restore = Restore(before);
            assert_eq!(set_umask(0o1027), before);
            assert_eq!(umask(), 0o027);
            assert_eq!(set_umask(before), 0o027);
            assert_eq!(umask(), before);
        }
        #[cfg(not(unix))]
        {
            assert_eq!(before, 0);
            assert_eq!(set_umask(0o027), 0);
            assert_eq!(umask(), 0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn lchmod_sets_mode_and_rejects_symlinks() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("fsh-common-perm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("f");
        std::fs::write(&file, b"").unwrap();
        lchmod(file.as_os_str(), 0o640).unwrap();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o640);

        // macOS はシンボリックリンク自体の権限を変えられる (EOPNOTSUPP にならない) ため Linux だけ
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let link = dir.join("l");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            let e = lchmod(link.as_os_str(), 0o600).unwrap_err();
            assert_eq!(e.raw_os_error(), Some(libc::EOPNOTSUPP));
            // リンク先は変わらない
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o7777, 0o640);
        }

        let e = lchmod(dir.join("missing").as_os_str(), 0o600).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        let e = lchmod(OsStr::new("a\0b"), 0o600).unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::EINVAL));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
