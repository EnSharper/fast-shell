//! OS に依存する処理 (ファイルを開く・フラグの設定・シーク・同期・キャッシュの破棄・シグナル)。
//!
//! Unix では GNU と同じシステムコール (`open`・`fcntl`・`lseek`・`posix_fadvise`・`fsync` 等) を
//! 直接呼ぶ。Windows では近い動作を `std::fs` で行う (差異は README を参照)。

use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::{self, Seek, SeekFrom};

use crate::args::flag;

/// ページサイズ (直接 I/O のためのバッファの境界)。
pub fn page_size() -> usize {
    #[cfg(unix)]
    {
        // SAFETY: 引数の検査だけを行う sysconf の呼び出し。
        let n = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        usize::try_from(n).ok().filter(|&n| n > 0).unwrap_or(4096)
    }
    #[cfg(not(unix))]
    {
        4096
    }
}

/// `ESPIPE` (`Illegal seek`) のエラー。
pub fn espipe() -> io::Error {
    #[cfg(unix)]
    {
        io::Error::from_raw_os_error(libc::ESPIPE)
    }
    #[cfg(not(unix))]
    {
        io::Error::new(io::ErrorKind::NotSeekable, "Illegal seek")
    }
}

/// `e` が `ESPIPE` か。
pub fn is_espipe(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        e.raw_os_error() == Some(libc::ESPIPE)
    }
    #[cfg(not(unix))]
    {
        e.kind() == io::ErrorKind::NotSeekable
    }
}

/// `EOVERFLOW` のエラー。
pub fn eoverflow() -> io::Error {
    #[cfg(unix)]
    {
        io::Error::from_raw_os_error(libc::EOVERFLOW)
    }
    #[cfg(not(unix))]
    {
        io::Error::other(fsh_common::xstrtol::EOVERFLOW_MESSAGE)
    }
}

/// `ENOSPC` のエラー (書き込みが 0 バイトを返したときに GNU が使う)。
pub fn enospc() -> io::Error {
    #[cfg(unix)]
    {
        io::Error::from_raw_os_error(libc::ENOSPC)
    }
    #[cfg(windows)]
    {
        // ERROR_DISK_FULL
        io::Error::from_raw_os_error(112)
    }
}

/// `e` が `EINVAL` か。
pub fn is_einval(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        e.raw_os_error() == Some(libc::EINVAL)
    }
    #[cfg(not(unix))]
    {
        e.kind() == io::ErrorKind::InvalidInput
    }
}

/// fdatasync の失敗のうち、fsync で代わりに同期する (エラーにしない) ものか (`ENOSYS`・`EINVAL`)。
pub fn is_fdatasync_unsupported(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        matches!(e.raw_os_error(), Some(libc::ENOSYS | libc::EINVAL))
    }
    #[cfg(not(unix))]
    {
        let _ = e;
        true
    }
}

/// `iflag=` / `oflag=` のビットを `open` のフラグにする。
#[cfg(unix)]
fn os_flags(flags: u32) -> libc::c_int {
    let mut f = 0;
    let table: &[(u32, libc::c_int)] = &[
        (flag::APPEND, libc::O_APPEND),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        (flag::DIRECT, libc::O_DIRECT),
        (flag::DIRECTORY, libc::O_DIRECTORY),
        (flag::DSYNC, libc::O_DSYNC),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        (flag::NOATIME, libc::O_NOATIME),
        (flag::NOCTTY, libc::O_NOCTTY),
        (flag::NOFOLLOW, libc::O_NOFOLLOW),
        (flag::NONBLOCK, libc::O_NONBLOCK),
        (flag::SYNC, libc::O_SYNC),
    ];
    for &(bit, os) in table {
        if flags & bit != 0 {
            f |= os;
        }
    }
    f
}

/// 入力のファイルを開く (`open (file, O_RDONLY | input_flags)`)。
pub fn open_input(path: &OsStr, flags: u32) -> io::Result<File> {
    #[cfg(unix)]
    {
        // GNU は dsync・sync の入力に O_RSYNC を付ける (Linux では O_SYNC と同じ値)
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let rsync = if flags & (flag::DSYNC | flag::SYNC) != 0 {
            libc::O_RSYNC
        } else {
            0
        };
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let rsync = 0;
        open_raw(path, libc::O_RDONLY | os_flags(flags) | rsync, 0)
    }
    #[cfg(windows)]
    {
        let _ = flags;
        File::open(path)
    }
}

/// 出力のファイルを開く (GNU の `ifd_reopen (STDOUT_FILENO, file, O_RDWR | opts, perms)` 等)。
pub fn open_output(
    path: &OsStr,
    flags: u32,
    read: bool,
    create: bool,
    excl: bool,
    truncate: bool,
) -> io::Result<File> {
    #[cfg(unix)]
    {
        let mut f = os_flags(flags) | if read { libc::O_RDWR } else { libc::O_WRONLY };
        if create {
            f |= libc::O_CREAT;
        }
        if excl {
            f |= libc::O_EXCL;
        }
        if truncate {
            f |= libc::O_TRUNC;
        }
        open_raw(path, f, 0o666)
    }
    #[cfg(windows)]
    {
        let mut o = std::fs::OpenOptions::new();
        o.read(read).write(true);
        if flags & flag::APPEND != 0 {
            o.append(true);
        }
        if excl {
            o.create_new(true);
        } else if create {
            o.create(true);
        }
        // std は追記と切り詰めの組み合わせを受け付けないので、開いてから切り詰める
        let append = flags & flag::APPEND != 0;
        if truncate && !append {
            o.truncate(true);
        }
        let file = o.open(path)?;
        if truncate && append {
            file.set_len(0)?;
        }
        Ok(file)
    }
}

/// `open` を直接呼ぶ (`EINTR` なら繰り返す)。
#[cfg(unix)]
fn open_raw(path: &OsStr, flags: libc::c_int, mode: libc::c_uint) -> io::Result<File> {
    use std::os::fd::FromRawFd;
    use std::os::unix::ffi::OsStrExt;
    // 32 ビットの Linux でも 2 GiB を超えるファイルを扱えるようにする
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let flags = flags | libc::O_LARGEFILE;
    let cpath = std::ffi::CString::new(path.as_bytes())
        .map_err(|_| io::Error::from_raw_os_error(libc::ENOENT))?;
    loop {
        // SAFETY: NUL 終端された有効なパスを渡す。
        let fd = unsafe { fsh_common::time64::open(cpath.as_ptr(), flags, mode) };
        if fd >= 0 {
            // SAFETY: open が返した新しい記述子の所有権を File に移す。
            return Ok(unsafe { File::from_raw_fd(fd) });
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// 標準入出力にフラグを加える (GNU の `set_fd_flags`)。
///
/// `flags` は `iflag=` / `oflag=` のビット。`nonzero` は GNU で `add_flags` が 0 でないか
/// (OS のフラグに当たらない独自のビットも含む)。
pub fn set_fd_flags(file: &File, fd: i32, flags: u32, nonzero: bool) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        if !nonzero {
            return Ok(());
        }
        if let Some(e) = fsh_common::stdfds::closed_error(fd) {
            return Err(e);
        }
        let add = os_flags(flags & !(flag::NOCTTY | flag::NOFOLLOW));
        let raw = file.as_raw_fd();
        // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
        let old = unsafe { libc::fcntl(raw, libc::F_GETFL) };
        if old < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut new = old | add;
        if old != new {
            if new & libc::O_DIRECTORY != 0 {
                let meta = file.metadata()?;
                if !meta.is_dir() {
                    return Err(io::Error::from_raw_os_error(libc::ENOTDIR));
                }
                new &= !libc::O_DIRECTORY;
            }
            // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
            if old != new && unsafe { libc::fcntl(raw, libc::F_SETFL, new) } == -1 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        let _ = (file, fd, flags, nonzero);
        Ok(())
    }
}

/// 出力の `O_DIRECT` を外す (最後の半端なブロックを書く前)。
pub fn clear_direct(file: &File) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::fd::AsRawFd;
        let raw = file.as_raw_fd();
        // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
        let old = unsafe { libc::fcntl(raw, libc::F_GETFL) };
        // SAFETY: 同上。
        if unsafe { libc::fcntl(raw, libc::F_SETFL, old & !libc::O_DIRECT) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let _ = file;
        Ok(())
    }
}

/// シークできる (Windows ではディスク上のファイル) か。シークできなければ `ESPIPE`。
fn check_seekable(file: &File) -> io::Result<()> {
    #[cfg(windows)]
    {
        // パイプ・コンソールではシークが意味を持たないため、Unix の ESPIPE と同じにする
        let meta = file.metadata()?;
        if !meta.is_dir() && fsh_common::regular_file_metadata(file)?.is_none() {
            return Err(espipe());
        }
    }
    #[cfg(not(windows))]
    let _ = file;
    Ok(())
}

/// `lseek (fd, offset, SEEK_CUR)`。
pub fn seek_cur(file: &File, offset: i64) -> io::Result<i64> {
    check_seekable(file)?;
    let mut f = file;
    f.seek(SeekFrom::Current(offset)).map(|p| p as i64)
}

/// `lseek (fd, 0, SEEK_END)`。
pub fn seek_end(file: &File) -> io::Result<i64> {
    check_seekable(file)?;
    fsh_common::seek_end(file)
}

/// `lseek (fd, 0, SEEK_CUR)`。
pub fn tell(file: &File) -> io::Result<i64> {
    seek_cur(file, 0)
}

/// `st_size` がファイルの大きさを表すか (gnulib の `usable_st_size`。通常ファイル)。
pub fn usable_st_size(meta: &Metadata) -> bool {
    meta.is_file()
}

/// `posix_fadvise (fd, offset, len, POSIX_FADV_DONTNEED)`。結果は GNU と同じく無視する。
/// 使えない OS では `ENOTSUP` (GNU と同じく、キャッシュの破棄に失敗したことになる)。
pub fn fadvise_dontneed(file: &File, offset: i64, len: i64) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: 有効な記述子に対する、ポインタを伴わない呼び出し。32 ビットでも 64 ビットの
        // オフセットを渡せるよう 64 版を使う。
        unsafe {
            libc::posix_fadvise64(file.as_raw_fd(), offset, len, libc::POSIX_FADV_DONTNEED);
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (file, offset, len);
        #[cfg(unix)]
        return Err(io::Error::from_raw_os_error(libc::ENOTSUP));
        #[cfg(not(unix))]
        return Err(io::Error::from(io::ErrorKind::Unsupported));
    }
}

/// `fdatasync`。
pub fn fdatasync(file: &File) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: 有効な記述子に対する、ポインタを伴わない呼び出し。
        if unsafe { libc::fdatasync(file.as_raw_fd()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        // GNU の fdatasync が無い環境と同じく ENOSYS にして、fsync で代わりに同期させる
        let _ = file;
        #[cfg(unix)]
        return Err(io::Error::from_raw_os_error(libc::ENOSYS));
        #[cfg(not(unix))]
        return Err(io::Error::from(io::ErrorKind::Unsupported));
    }
}

/// `fsync`。
pub fn fsync(file: &File) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: 有効な記述子に対する、ポインタを伴わない呼び出し。
        if unsafe { libc::fsync(file.as_raw_fd()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        // パイプ・コンソールは FlushFileBuffers が失敗するため、Linux の EINVAL と同じにする
        if fsh_common::regular_file_metadata(file)?.is_none() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        file.sync_all()
    }
}

/// 記述子を閉じる (GNU の `iclose`)。
pub fn close(file: File) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::fd::IntoRawFd;
        let fd = file.into_raw_fd();
        // SAFETY: 所有していた記述子を閉じる (以後は使わない)。
        if unsafe { libc::close(fd) } != 0 {
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
            // EINTR の後の状態は未規定なので、EBADF になるまで閉じ直す
            loop {
                // SAFETY: 同じ記述子を閉じ直す (既に閉じていれば EBADF)。
                if unsafe { libc::close(fd) } == 0 {
                    break;
                }
                let e = io::Error::last_os_error();
                if e.raw_os_error() == Some(libc::EBADF) {
                    break;
                }
                if e.kind() != io::ErrorKind::Interrupted {
                    return Err(e);
                }
            }
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        drop(file);
        Ok(())
    }
}

/// カーネル内コピー (`fsh_common::fastcopy`) の出力先として使ってよいか。
///
/// 書き込みの大きさが意味を持たない出力 (通常ファイル・パイプ・`/dev/null`) だけを許す。
/// テープ等のデバイスでは、ブロックごとに書く必要がある。
pub fn fast_output_ok(meta: &Metadata) -> bool {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let ft = meta.file_type();
        if ft.is_file() || ft.is_fifo() {
            return true;
        }
        ft.is_char_device()
            && std::fs::metadata("/dev/null")
                .is_ok_and(|null| null.rdev() == meta.rdev() && null.file_type().is_char_device())
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let _ = meta;
        false
    }
}

/// Linux のパイプの既定の容量 (4 KiB ページの環境で 16 ページ分)。
///
/// 1 回の書き込みがこれ以上なら、書き込みのたびにパイプがいっぱいになって読み手を待つ。
pub const DEFAULT_PIPE_SIZE: u64 = 64 * 1024;

/// [`grow_output_pipe`] で広げた後の容量 (根拠の計測は README を参照)。
pub const GROWN_PIPE_SIZE: i64 = 128 * 1024;

/// 出力が既定の容量のパイプなら、[`GROWN_PIPE_SIZE`] まで広げる。
///
/// 容量が既定と違うパイプ (他のプロセスが変えたもの・ユーザーごとの上限で小さく作られたもの) は
/// 変えない。`O_NONBLOCK` (`EAGAIN` になる位置が変わる) と `O_DIRECT` (書き込みごとに区切られる)
/// のパイプも変えない。速度が変わるだけなので、失敗は無視する。
pub fn grow_output_pipe(file: &File) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::fd::AsRawFd;
        let fd = file.as_raw_fd();
        // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。パイプでなければ失敗するだけ。
        unsafe {
            if libc::fcntl(fd, libc::F_GETPIPE_SZ) != DEFAULT_PIPE_SIZE as libc::c_int {
                return;
            }
            let flags = libc::fcntl(fd, libc::F_GETFL);
            if flags != -1 && flags & (libc::O_NONBLOCK | libc::O_DIRECT) == 0 {
                libc::fcntl(fd, libc::F_SETPIPE_SZ, GROWN_PIPE_SIZE as libc::c_int);
            }
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let _ = file;
}

/// シグナルの処理 (GNU の `install_signal_handlers` と `process_signals` の受け取り側)。
pub mod signals {
    #[cfg(unix)]
    use std::sync::atomic::{AtomicI32, Ordering};

    /// 受けた終了のシグナル (SIGINT) の番号。0 なら受けていない。
    #[cfg(unix)]
    static INTERRUPT_SIGNAL: AtomicI32 = AtomicI32::new(0);
    /// 受けた情報のシグナル (SIGUSR1、BSD 系では SIGINFO) の未処理の数。
    #[cfg(unix)]
    static INFO_SIGNAL_COUNT: AtomicI32 = AtomicI32::new(0);

    /// 統計を表示させるシグナル (GNU の `SIGINFO`。無い OS では `SIGUSR1`)。
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const SIGINFO: libc::c_int = libc::SIGUSR1;
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
    const SIGINFO: libc::c_int = libc::SIGINFO;

    /// `--help` の表示に使うシグナル名。
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub const INFO_NAME: &str = "USR1";
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
    pub const INFO_NAME: &str = "INFO";

    #[cfg(unix)]
    extern "C" fn interrupt_handler(sig: libc::c_int) {
        INTERRUPT_SIGNAL.store(sig, Ordering::SeqCst);
    }

    #[cfg(unix)]
    extern "C" fn siginfo_handler(_sig: libc::c_int) {
        INFO_SIGNAL_COUNT.fetch_add(1, Ordering::SeqCst);
    }

    /// 捕まえたシグナルの集合 (処理中に止める)。
    #[cfg(unix)]
    pub type Caught = fsh_common::signal::SigMask;
    /// 捕まえたシグナルの集合 (Unix 以外ではシグナルを扱わない)。
    #[cfg(not(unix))]
    #[derive(Clone, Copy, Debug)]
    pub struct Caught;

    /// ハンドラーを設定する。`POSIXLY_CORRECT` のときは SIGUSR1 を捕まえない (GNU と同じ)。
    #[cfg(unix)]
    pub fn install(posixly_correct: bool) -> Caught {
        use fsh_common::signal::SigMask;
        let catch_siginfo = !(SIGINFO == libc::SIGUSR1 && posixly_correct);
        let mut caught = SigMask::empty();
        // SAFETY: sigset_t は全ビットが 0 でも有効で、sigemptyset で初期化する。
        let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };
        // SAFETY: 有効な sigset_t へのポインタを渡す。
        unsafe { libc::sigemptyset(&mut set) };
        if catch_siginfo {
            caught.add(SIGINFO);
            // SAFETY: 初期化済みの sigset_t。
            unsafe { libc::sigaddset(&mut set, SIGINFO) };
        }
        let catch_int = fsh_common::signal::is_ignored(libc::SIGINT).is_ok_and(|i| !i);
        if catch_int {
            caught.add(libc::SIGINT);
            // SAFETY: 初期化済みの sigset_t。
            unsafe { libc::sigaddset(&mut set, libc::SIGINT) };
        }
        // SAFETY: sigaction は全ビットが 0 でも有効な C の構造体。
        let mut act: libc::sigaction = unsafe { std::mem::zeroed() };
        act.sa_mask = set;
        if catch_siginfo {
            act.sa_sigaction = siginfo_handler as *const () as libc::sighandler_t;
            // SA_RESTART を付けず、読み書きを EINTR で中断させる (GNU と同じ)
            act.sa_flags = 0;
            // SAFETY: ハンドラーはアトミック変数を更新するだけ (async-signal-safe)。
            unsafe { libc::sigaction(SIGINFO, &act, std::ptr::null_mut()) };
        }
        if catch_int {
            act.sa_sigaction = interrupt_handler as *const () as libc::sighandler_t;
            act.sa_flags = libc::SA_NODEFER | libc::SA_RESETHAND;
            // SAFETY: 同上。
            unsafe { libc::sigaction(libc::SIGINT, &act, std::ptr::null_mut()) };
        }
        caught
    }

    #[cfg(not(unix))]
    pub fn install(_posixly_correct: bool) -> Caught {
        Caught
    }

    /// 未処理のシグナルがあるか (シグナルを止めずに読む。処理の要否の判定用)。
    #[inline]
    pub fn pending() -> bool {
        #[cfg(unix)]
        {
            INTERRUPT_SIGNAL.load(Ordering::Relaxed) != 0
                || INFO_SIGNAL_COUNT.load(Ordering::Relaxed) != 0
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    /// 受けたシグナルを 1 つ取り出す (GNU の `process_signals` の前半)。
    /// 戻り値は (終了のシグナルの番号 (0 なら無し), 情報のシグナルを受けたか)。
    pub fn take(caught: &Caught) -> (i32, bool) {
        #[cfg(unix)]
        {
            caught.block_while(|| {
                let interrupt = INTERRUPT_SIGNAL.load(Ordering::SeqCst);
                let infos = INFO_SIGNAL_COUNT.load(Ordering::SeqCst);
                if infos != 0 {
                    INFO_SIGNAL_COUNT.store(infos - 1, Ordering::SeqCst);
                }
                (interrupt, infos != 0)
            })
        }
        #[cfg(not(unix))]
        {
            let _ = caught;
            (0, false)
        }
    }

    /// 終了のシグナルを既定の動作で送り直す (GNU の `raise (interrupt)`)。
    pub fn raise(sig: i32) {
        #[cfg(unix)]
        // SAFETY: シグナルを送るだけ (ハンドラーは SA_RESETHAND で既定に戻っている)。
        unsafe {
            libc::raise(sig);
        }
        #[cfg(not(unix))]
        let _ = sig;
    }
}
