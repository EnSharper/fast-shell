//! Unix での作成処理。gnulib の `savewd_process_files`・`make_dir_parents`・`mkancesdirs`・
//! `dirchownmod` と coreutils の `make_ancestor` を同じ順序のシステムコールで再現する。
//!
//! `-p` では途中のディレクトリへ `chdir` しながら作る (GNU と同じく、深い階層でも
//! `PATH_MAX` を超えず、同時に作る他のプロセスと競合しても動く)。複数のオペランドを扱うときは、
//! 最後の相対パスより前の相対パスを処理した後に元の作業ディレクトリへ戻す
//! (`open (".")` の記述子に `fchdir`)。作業ディレクトリが読めず保存できなければ、GNU と同じく
//! 子プロセスを作ってその中で `chdir` する。
//!
//! GNU との違いは、`-p` で途中のディレクトリがすべてある場合だけ。名前全体を一度に `mkdir` し
//! (結果は GNU の手順と同じ)、作れた・既にディレクトリがあった場合はそのまま進む。それ以外は
//! GNU と同じ手順でやり直す (`make_dir_parents` を参照)。

use std::ffi::{CString, OsString};
use std::io;

use libc::{c_int, pid_t};

use fsh_common::filemode::{self, S_IRWXUGO, S_ISGID, S_ISUID, S_ISVTX, S_IWGRP, S_IWOTH};
use fsh_common::modechange::CHMOD_MODE_BITS;
use fsh_common::{osstr, perm};

use crate::{Report, Settings};

// 32bit の glibc では、libc クレートの `stat`・`fstat`・`open` は LFS でない版 (`stat@GLIBC_2.33`・
// `open@GLIBC_2.0` など) に結び付き、inode 番号などが 32bit に収まらないファイルシステムで
// `EOVERFLOW` になる。GNU と同じく 64bit 版 (`stat64`・`fstat64`・`open64`) を使う
// (i686 版の `nm -D` で確かめている)
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
use libc::{fstat as fstat64, open as open64, stat as stat64, stat as Stat64};
#[cfg(all(target_os = "linux", target_env = "gnu"))]
use libc::{fstat64, open64, stat64, stat64 as Stat64};

/// `savewd_chdir` の選択肢: シンボリックリンクを辿らない (`O_NOFOLLOW` で開いて `fchdir`)。
const CHDIR_NOFOLLOW: u32 = 1;
/// `savewd_chdir` の選択肢: 開けたら `chdir` しない (記述子だけ使う)。
const CHDIR_SKIP_READABLE: u32 = 2;

/// 子プロセスが標準出力の書き込みに失敗したことを親に伝える終了コードのビット
/// (作成の失敗は 1)。
const CHILD_WRITE_FAILED: i32 = 2;

/// gnulib の `savewd_chdir` の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChdirResult {
    /// 成功 (0)。
    Ok,
    /// 失敗 (-1)。値は `errno`。
    Failed(i32),
    /// 子プロセスに処理を任せた親 (-2)。
    Delegated,
}

/// 作業ディレクトリの保存の状態 (gnulib の `struct savewd`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveWd {
    /// まだ保存していない。
    Initial,
    /// `open (".")` の記述子に保存した (作業ディレクトリは変えていない)。
    Fd(c_int),
    /// 記述子に保存した後に作業ディレクトリを変えた。
    FdPostChdir(c_int),
    /// 保存も戻すこともできない。値は `errno`。
    Error(i32),
    /// 子プロセスで処理する。値は子の pid (親で -1 なら子を待ち終えた、0 なら子自身)。
    Forking(pid_t),
    /// これ以上戻さない (最後の相対パス以降)。
    Final,
}

fn errno() -> i32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn cpath(bytes: &[u8]) -> Result<CString, i32> {
    CString::new(bytes).map_err(|_| libc::EINVAL)
}

fn is_absolute(name: &[u8]) -> bool {
    name.first() == Some(&b'/')
}

/// `mkdir (name, mode)` (モードには umask が掛かる)。
fn mkdir(name: &[u8], mode: u32) -> Result<(), i32> {
    let path = cpath(name)?;
    // SAFETY: path は NUL で終わる有効な文字列。mode は 0o7777 以下で mode_t に収まる。
    if unsafe { libc::mkdir(path.as_ptr(), (mode & CHMOD_MODE_BITS) as libc::mode_t) } == 0 {
        Ok(())
    } else {
        Err(errno())
    }
}

/// `fstat`・`stat` の結果のうち使う部分 (ディレクトリか、モードのビット)。
#[derive(Clone, Copy)]
struct Stat {
    is_dir: bool,
    mode: u32,
}

impl Stat {
    fn from(st: &Stat64) -> Stat {
        let mode = mode_u32(st.st_mode);
        Stat {
            is_dir: filemode::s_isdir(mode),
            mode,
        }
    }
}

/// `mode_t` (Linux では u32、macOS では u16) を u32 にする。
#[allow(
    clippy::useless_conversion,
    reason = "mode_t が u32 のプラットフォームでは変換が不要になる (expect はプラットフォームにより外れる)"
)]
fn mode_u32(mode: libc::mode_t) -> u32 {
    u32::from(mode)
}

fn stat(name: &[u8]) -> Result<Stat, i32> {
    let path = cpath(name)?;
    let mut st = std::mem::MaybeUninit::<Stat64>::uninit();
    // SAFETY: path は NUL で終わる有効な文字列で、st は stat 構造体の大きさの書き込み先。
    if unsafe { stat64(path.as_ptr(), st.as_mut_ptr()) } == 0 {
        // SAFETY: stat が成功したので st は初期化済み。
        Ok(Stat::from(unsafe { &st.assume_init() }))
    } else {
        Err(errno())
    }
}

fn fstat(fd: c_int) -> Result<Stat, i32> {
    let mut st = std::mem::MaybeUninit::<Stat64>::uninit();
    // SAFETY: st は stat 構造体の大きさの書き込み先。fd が無効なら EBADF で失敗するだけ。
    if unsafe { fstat64(fd, st.as_mut_ptr()) } == 0 {
        // SAFETY: fstat が成功したので st は初期化済み。
        Ok(Stat::from(unsafe { &st.assume_init() }))
    } else {
        Err(errno())
    }
}

/// 記述子を閉じる (失敗したらその `errno`)。
fn close(fd: c_int) -> Result<(), i32> {
    // SAFETY: fd はこのモジュールが開いて所有している記述子で、閉じた後は使わない。
    if unsafe { libc::close(fd) } == 0 {
        Ok(())
    } else {
        Err(errno())
    }
}

/// 複数のオペランドを処理する (gnulib の `savewd_process_files`)。終了コードを返す。
pub fn process_files(dirs: &[OsString], settings: &Settings, report: &mut Report) -> i32 {
    let files: Vec<Vec<u8>> = dirs
        .iter()
        .map(|d| osstr::to_bytes(d).into_owned())
        .collect();
    let mut mk = Mkdir {
        settings,
        report,
        wd: SaveWd::Initial,
    };
    let mut exit_status = 0;
    // 最後の相対パスより前のオペランドは、処理の後に作業ディレクトリを戻す
    let last_relative = files.iter().rposition(|f| !is_absolute(f));
    let mut i = 0;
    if let Some(last_relative) = last_relative {
        while i < last_relative {
            if !mk.delegating() {
                exit_status = exit_status.max(mk.process_dir(&files[i]));
            }
            if !is_absolute(&files[i + 1]) {
                if let Some(r) = mk.restore(exit_status) {
                    exit_status = exit_status.max(r);
                }
            }
            i += 1;
        }
    }
    mk.finish();
    for file in &files[i..] {
        exit_status = exit_status.max(mk.process_dir(file));
    }
    exit_status
}

struct Mkdir<'a> {
    settings: &'a Settings,
    report: &'a mut Report,
    wd: SaveWd,
}

/// `mkancesdirs` の結果。
enum Ancestors {
    /// 途中のディレクトリはそろった。値は作業ディレクトリから見た残りの名前の先頭の位置。
    Done(usize),
    /// 子プロセスに処理を任せた親。
    Delegated,
    /// 失敗した。`errno` と、失敗した途中のディレクトリまでの長さ (エラーメッセージに使う)。
    Failed { errno: i32, len: usize },
}

impl Mkdir<'_> {
    /// gnulib の `savewd_errno`。
    fn wd_errno(&self) -> i32 {
        match self.wd {
            SaveWd::Error(e) => e,
            _ => 0,
        }
    }

    /// gnulib の `savewd_delegating`。
    fn delegating(&self) -> bool {
        matches!(self.wd, SaveWd::Forking(child) if child > 0)
    }

    /// 作業ディレクトリを保存する (gnulib の `savewd_save`)。子に処理を任せた親なら真。
    fn save(&mut self) -> bool {
        if self.wd == SaveWd::Initial {
            // SAFETY: 引数は NUL で終わる有効な文字列。
            let fd = unsafe { open64(c".".as_ptr(), libc::O_RDONLY) };
            if fd >= 0 {
                self.wd = SaveWd::Fd(fd);
                return false;
            }
            let e = errno();
            if e != libc::EACCES && e != libc::ESTALE {
                self.wd = SaveWd::Error(e);
                return false;
            }
            self.wd = SaveWd::Forking(-1);
        }
        if self.wd == SaveWd::Forking(-1) {
            // 子が親の溜めた出力を二重に書かないよう、先に書き出す
            self.report.flush();
            // SAFETY: このプロセスは単一スレッドなので、子は fork 後もそのまま動ける。
            let child = unsafe { libc::fork() };
            if child > 0 {
                self.wd = SaveWd::Forking(child);
                return true;
            }
            if child < 0 {
                self.wd = SaveWd::Error(errno());
            } else {
                self.wd = SaveWd::Forking(0);
            }
        }
        false
    }

    /// gnulib の `savewd_chdir`。`want_fd` なら開いた記述子 (開けなければ -1) も返す
    /// (`open_result`。記述子は呼び出し側が閉じる)。
    fn chdir(&mut self, dir: &[u8], options: u32, want_fd: bool) -> (ChdirResult, c_int) {
        let path = match cpath(dir) {
            Ok(p) => p,
            Err(e) => return (ChdirResult::Failed(e), -1),
        };
        let mut fd = -1;
        let mut result = ChdirResult::Ok;
        if want_fd || options & CHDIR_NOFOLLOW != 0 {
            let flags = libc::O_RDONLY
                | libc::O_DIRECTORY
                | libc::O_NOCTTY
                | libc::O_NONBLOCK
                | if options & CHDIR_NOFOLLOW != 0 {
                    libc::O_NOFOLLOW
                } else {
                    0
                };
            // SAFETY: path は NUL で終わる有効な文字列。
            fd = unsafe { open64(path.as_ptr(), flags) };
            if fd < 0 {
                let e = errno();
                if e != libc::EACCES {
                    result = ChdirResult::Failed(e);
                }
            }
        }
        let mut want_fd = want_fd;
        if result == ChdirResult::Ok && !(fd >= 0 && options & CHDIR_SKIP_READABLE != 0) {
            if self.save() {
                want_fd = false;
                result = ChdirResult::Delegated;
            } else {
                // SAFETY: path は NUL で終わる有効な文字列、fd は開いている記述子。
                let rc = unsafe {
                    if fd < 0 {
                        libc::chdir(path.as_ptr())
                    } else {
                        libc::fchdir(fd)
                    }
                };
                if rc == 0 {
                    if let SaveWd::Fd(saved) = self.wd {
                        self.wd = SaveWd::FdPostChdir(saved);
                    }
                } else {
                    result = ChdirResult::Failed(errno());
                }
            }
        }
        if fd >= 0 && !want_fd {
            let _ = close(fd);
            fd = -1;
        }
        (result, fd)
    }

    /// 作業ディレクトリを戻す (gnulib の `savewd_restore`)。戻せなければ `None` (GNU の -1。
    /// 終了コードには影響しない)、子を待ったならその終了コード。子自身ならここで終了する。
    fn restore(&mut self, status: i32) -> Option<i32> {
        match self.wd {
            SaveWd::Initial | SaveWd::Fd(_) | SaveWd::Final => Some(0),
            SaveWd::FdPostChdir(fd) => {
                // SAFETY: fd は保存した作業ディレクトリの記述子。
                if unsafe { libc::fchdir(fd) } == 0 {
                    self.wd = SaveWd::Fd(fd);
                    Some(0)
                } else {
                    let e = errno();
                    let _ = close(fd);
                    self.wd = SaveWd::Error(e);
                    None
                }
            }
            SaveWd::Error(_) => None,
            SaveWd::Forking(0) => {
                // 子は処理を終えたので、溜めた出力を書き出して終了する。書き込みの失敗は
                // 終了コードのビット (CHILD_WRITE_FAILED) で親に伝え、表示は親に任せる
                let status = if self.report.finish_child() {
                    status | CHILD_WRITE_FAILED
                } else {
                    status
                };
                // SAFETY: _exit は常に安全に呼べる (後始末をせずにプロセスを終了する)。
                unsafe { libc::_exit(status) }
            }
            SaveWd::Forking(child) if child > 0 => {
                let mut wstatus = 0;
                // SAFETY: child はこのプロセスが作った子の pid で、wstatus は書き込み可能。
                while unsafe { libc::waitpid(child, &mut wstatus, 0) } < 0 {
                    if errno() != libc::EINTR {
                        break;
                    }
                }
                self.wd = SaveWd::Forking(-1);
                if !libc::WIFEXITED(wstatus) {
                    // SAFETY: 子を終了させたシグナルを自分にも送る (GNU と同じ)。
                    unsafe { libc::raise(libc::WTERMSIG(wstatus)) };
                }
                let status = libc::WEXITSTATUS(wstatus);
                if status & CHILD_WRITE_FAILED != 0 {
                    self.report.record_child_write_failure();
                }
                Some(status & !CHILD_WRITE_FAILED)
            }
            SaveWd::Forking(_) => Some(0),
        }
    }

    /// gnulib の `savewd_finish`。
    fn finish(&mut self) {
        if let SaveWd::Fd(fd) | SaveWd::FdPostChdir(fd) = self.wd {
            let _ = close(fd);
        }
        self.wd = SaveWd::Final;
    }

    /// 途中のディレクトリを作る (coreutils の `make_ancestor`)。`dir` は先頭からその
    /// ディレクトリまでの名前 (表示用)、`component` は作業ディレクトリから見た名前。
    fn make_ancestor(&mut self, dir: &[u8], component: &[u8]) -> Result<(), i32> {
        let s = self.settings;
        if s.umask_ancestor != s.umask_self {
            perm::set_umask(s.umask_ancestor);
        }
        let r = mkdir(component, S_IRWXUGO);
        if s.umask_ancestor != s.umask_self {
            perm::set_umask(s.umask_self);
        }
        // GNU はここで作ったディレクトリが読めるか (`umask_ancestor & S_IRUSR`) も返すが、
        // mkancesdirs は成功か失敗かしか見ない
        r?;
        self.report.announce(dir);
        Ok(())
    }

    /// 途中のディレクトリを作りながら `chdir` する (gnulib の `mkancesdirs`)。
    fn mkancesdirs(&mut self, file: &[u8]) -> Ancestors {
        // 普通のバイトに続く直前の区切りの位置 (gnulib の `sep`)
        let mut sep: Option<usize> = None;
        // まだ処理していない最初の要素の先頭
        let mut component = 0;
        let mut made_dir = false;
        for (i, &c) in file.iter().enumerate() {
            let p = i + 1;
            let next = file.get(p).copied();
            if next == Some(b'/') {
                if c != b'/' {
                    sep = Some(p);
                }
            } else if let (b'/', Some(_), Some(sep)) = (c, next, sep) {
                let name = &file[component..sep];
                // "." は作業ディレクトリを変えないので飛ばす
                if name != b"." {
                    let mut make_dir_errno = 0;
                    // ".." は親があれば必ずあるので作らない
                    if name == b".." {
                        made_dir = false;
                    } else {
                        match self.make_ancestor(&file[..sep], name) {
                            Ok(()) => made_dir = true,
                            Err(e) => make_dir_errno = e,
                        }
                    }
                    let options = if made_dir { CHDIR_NOFOLLOW } else { 0 };
                    match self.chdir(name, options, false).0 {
                        ChdirResult::Ok => {}
                        ChdirResult::Delegated => return Ancestors::Delegated,
                        ChdirResult::Failed(e) => {
                            let errno = if make_dir_errno != 0 && e == libc::ENOENT {
                                make_dir_errno
                            } else {
                                e
                            };
                            return Ancestors::Failed { errno, len: sep };
                        }
                    }
                }
                component = p;
            }
        }
        Ancestors::Done(component)
    }

    /// 1 個のオペランドを処理する (coreutils の `process_dir` と gnulib の
    /// `make_dir_parents`)。終了コードを返す。
    fn process_dir(&mut self, dir: &[u8]) -> i32 {
        if self.make_dir_parents(dir) {
            0
        } else {
            1
        }
    }

    fn make_dir_parents(&mut self, dir: &[u8]) -> bool {
        let s = *self.settings;
        let mut mkdir_errno = if is_absolute(dir) { 0 } else { self.wd_errno() };
        // エラーメッセージに出す名前 (途中のディレクトリで失敗したらそこまで)
        let mut shown = dir;
        if mkdir_errno == 0 {
            // 特殊なビットを設定する場合は、設定し終えるまで他のユーザーが書き込めないように作る
            let keep_special_mode_bits =
                ((s.mode_bits & (S_ISUID | S_ISGID)) | (s.mode & S_ISVTX)) == 0;
            let mut mkdir_mode = s.mode;
            if !keep_special_mode_bits {
                mkdir_mode &= !(S_IWGRP | S_IWOTH);
            }
            // umask で落ちたビットを気にしないなら作成後に設定し直さなくてよい
            let umask_must_be_ok = (s.mode & s.mode_bits & S_IRWXUGO) == 0;
            let mut prefix_len = Some(0);
            if s.parents {
                // 高速化: 途中のディレクトリがすべてあれば、GNU の手順 (途中のディレクトリごとの
                // mkdir と chdir) と結果が同じなので、名前全体で一度に作る。作れたか、既に
                // ディレクトリがある場合だけで、それ以外 (途中が無い・ファイル・権限が無い等) は
                // GNU と同じ手順でやり直し、同じエラーメッセージにする。
                // 作成後に chmod が要る場合は使わない (名前全体で開き直すと、mkdir との間に途中の
                // 要素をシンボリックリンクに差し替えられて別のディレクトリを chmod しうる。GNU と
                // 同じく途中へ chdir してから、作ったディレクトリだけを相対の名前で開く)
                if keep_special_mode_bits && umask_must_be_ok {
                    match mkdir(dir, mkdir_mode) {
                        Ok(()) => {
                            self.report.announce(dir);
                            return true;
                        }
                        Err(libc::EEXIST) if stat(dir).is_ok_and(|st| st.is_dir) => return true,
                        Err(_) => {}
                    }
                }
                match self.mkancesdirs(dir) {
                    Ancestors::Done(n) => prefix_len = Some(n),
                    Ancestors::Delegated => return true,
                    Ancestors::Failed { errno, len } => {
                        mkdir_errno = errno;
                        shown = &dir[..len];
                        prefix_len = None;
                    }
                }
            }
            if let Some(prefix_len) = prefix_len {
                let name = &dir[prefix_len..];
                let mut chdir_options = CHDIR_SKIP_READABLE;
                let mut preserve_existing = true;
                match mkdir(name, mkdir_mode) {
                    Ok(()) => {
                        self.report.announce(dir);
                        preserve_existing = keep_special_mode_bits && umask_must_be_ok;
                        chdir_options |= CHDIR_NOFOLLOW;
                    }
                    Err(e) => mkdir_errno = e,
                }
                if preserve_existing {
                    if mkdir_errno == 0 {
                        return true;
                    }
                    if mkdir_errno != libc::ENOENT && s.parents {
                        match stat(name) {
                            Ok(st) => {
                                if st.is_dir {
                                    return true;
                                }
                            }
                            Err(e) => {
                                if mkdir_errno == libc::EEXIST
                                    && e != libc::ENOENT
                                    && e != libc::ENOTDIR
                                {
                                    self.report.error(
                                        "cannot stat",
                                        dir,
                                        &io::Error::from_raw_os_error(e),
                                    );
                                    return false;
                                }
                            }
                        }
                    }
                } else {
                    // ここに来るのは mkdir が成功した場合だけ (mkdir_errno == 0)
                    let (result, fd) = self.chdir(name, chdir_options, true);
                    let subdir: &[u8] = match result {
                        ChdirResult::Delegated => return true,
                        ChdirResult::Ok => b".",
                        ChdirResult::Failed(_) => name,
                    };
                    return match dirchownmod(fd, subdir, s.mode, s.mode_bits) {
                        Ok(()) => true,
                        Err(e) => {
                            self.report.error(
                                "cannot change permissions of",
                                dir,
                                &io::Error::from_raw_os_error(e),
                            );
                            false
                        }
                    };
                }
            }
        }
        self.report.error(
            "cannot create directory",
            shown,
            &io::Error::from_raw_os_error(mkdir_errno),
        );
        false
    }
}

/// 作ったディレクトリのモードを `mode` にする (gnulib の `dirchownmod`。所有者は変えない)。
/// `fd` が開いていればその記述子で `fstat`・`fchmod` し、最後に閉じる。開いていなければ
/// `dir` を `stat`・`lchmod` する。umask は 0 の前提 (`mode` のビットをそのまま設定する)。
fn dirchownmod(fd: c_int, dir: &[u8], mode: u32, mode_bits: u32) -> Result<(), i32> {
    let st = if fd < 0 { stat(dir) } else { fstat(fd) };
    let mut result = st.and_then(|st| {
        if !st.is_dir {
            return Err(libc::ENOTDIR);
        }
        // 指定と違うビットがあれば chmod する (指定に関係しないビットは今の値を保つ)
        if (st.mode ^ mode) & mode_bits == 0 {
            return Ok(());
        }
        let chmod_mode = mode | (st.mode & CHMOD_MODE_BITS & !mode_bits);
        if fd >= 0 {
            // SAFETY: fd は開いている記述子。モードは 0o7777 以下で mode_t に収まる。
            if unsafe { libc::fchmod(fd, chmod_mode as libc::mode_t) } == 0 {
                Ok(())
            } else {
                Err(errno())
            }
        } else {
            perm::lchmod(&osstr::from_bytes(dir), chmod_mode)
                .map_err(|e| e.raw_os_error().unwrap_or(libc::EIO))
        }
    });
    if fd >= 0 {
        let closed = close(fd);
        if result.is_ok() {
            result = closed;
        }
    }
    result
}
