//! プラットフォームごとの同期の処理。
//!
//! Unix では GNU coreutils 9.4 の `sync_arg` と同じシステムコール (`open`・`fcntl`・
//! `fsync`/`fdatasync`/`syncfs`・`close`) を同じ順で呼ぶ。Windows では gnulib の `fsync`
//! (`FlushFileBuffers`) を近似する (差異は README を参照)。

use std::ffi::OsStr;
use std::io;

/// `syncfs` が使えるか (GNU の `HAVE_SYNCFS`)。使えなければ `--file-system` は
/// 引数なしと同じくシステム全体を同期する。
pub const HAVE_SYNCFS: bool = cfg!(target_os = "linux");

/// ファイル引数の同期の方法 (GNU の `enum sync_mode` のうち `MODE_SYNC` 以外)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// `fsync` (既定)。
    File,
    /// `fdatasync` (`--data`)。
    Data,
    /// `syncfs` (`--file-system`。[`HAVE_SYNCFS`] のときだけ使う)。
    FileSystem,
}

/// 失敗した段階 (エラーメッセージの種類)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// `error opening %s`
    Open,
    /// `couldn't reset non-blocking mode %s`
    #[cfg_attr(
        windows,
        expect(dead_code, reason = "Windows では O_NONBLOCK を使わない")
    )]
    ResetNonblock,
    /// `error syncing %s`
    Sync,
    /// `failed to close %s`
    #[cfg_attr(
        windows,
        expect(dead_code, reason = "Windows ではハンドルを閉じる失敗を報告しない")
    )]
    Close,
}

/// 引数なしの `sync ()`: システム全体のキャッシュを書き出す。失敗は報告しない。
#[cfg(unix)]
pub fn sync_all() {
    // SAFETY: 引数の無いシステムコール
    unsafe { libc::sync() };
}

/// `name` を `mode` で同期する (GNU の `sync_arg`)。失敗するたびに `report` を呼び、
/// すべて成功すれば真を返す。
#[cfg(unix)]
pub fn sync_file(mode: Mode, name: &OsStr, report: &mut dyn FnMut(Stage, io::Error)) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let Ok(path) = CString::new(name.as_bytes()) else {
        // コマンドラインの引数は NUL を含まないので起こらない
        report(Stage::Open, io::Error::from_raw_os_error(libc::EINVAL));
        return false;
    };
    // FIFO を開くときに相手を待たないよう O_NONBLOCK で開く。読み込み用に開けなければ
    // 書き込み用で開き直す (書けるが読めないファイル)。報告するのは読み込み用の errno
    // (ディレクトリの EISDIR などを隠さないため)
    let mut fd = open_nonblock(&path, libc::O_RDONLY);
    if fd < 0 {
        let rd_err = io::Error::last_os_error();
        fd = open_nonblock(&path, libc::O_WRONLY);
        if fd < 0 {
            report(Stage::Open, rd_err);
            return false;
        }
    }

    let mut ok = true;
    // SAFETY: fd は開いている記述子
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    // SAFETY: 同上
    if flags == -1 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK) } < 0 {
        report(Stage::ResetNonblock, io::Error::last_os_error());
        ok = false;
    }

    if ok {
        let status = match mode {
            // SAFETY: fd は開いている記述子
            Mode::Data => unsafe { fdatasync(fd) },
            // SAFETY: 同上
            Mode::File => unsafe { libc::fsync(fd) },
            Mode::FileSystem => syncfs(fd),
        };
        if status < 0 {
            report(Stage::Sync, io::Error::last_os_error());
            ok = false;
        }
    }

    // SAFETY: fd は開いている記述子で、以後は使わない
    if unsafe { libc::close(fd) } < 0 {
        report(Stage::Close, io::Error::last_os_error());
        ok = false;
    }
    ok
}

/// `open (path, access | O_NONBLOCK)`。
///
/// glibc の Linux では 32 ビットの環境でも 2 GiB を超えるファイルを開けるよう `open64` を使う
/// (GNU は `_FILE_OFFSET_BITS=64` でビルドされ、`O_LARGEFILE` が付く)。
#[cfg(unix)]
fn open_nonblock(path: &std::ffi::CStr, access: libc::c_int) -> libc::c_int {
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    use libc::open;
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    use libc::open64 as open;
    // SAFETY: path は NUL で終わる文字列。O_CREAT を付けないので mode は不要
    unsafe { open(path.as_ptr(), access | libc::O_NONBLOCK) }
}

#[cfg(target_os = "linux")]
use libc::fdatasync;

// macOS の libSystem には fdatasync があるが、ヘッダ (と libc クレート) では宣言されていない。
// GNU (gnulib の fdatasync.m4) も宣言の無い fdatasync を使う
#[cfg(target_vendor = "apple")]
extern "C" {
    fn fdatasync(fd: libc::c_int) -> libc::c_int;
}

/// gnulib の `fdatasync` の代替 (`fsync` を呼ぶ)。
///
/// # Safety
///
/// `fd` は開いている記述子であること。
#[cfg(all(unix, not(any(target_os = "linux", target_vendor = "apple"))))]
unsafe fn fdatasync(fd: libc::c_int) -> libc::c_int {
    // SAFETY: 呼び出し側が保証する
    unsafe { libc::fsync(fd) }
}

/// `syncfs (fd)`。
#[cfg(target_os = "linux")]
fn syncfs(fd: libc::c_int) -> libc::c_int {
    // SAFETY: fd は開いている記述子
    unsafe { libc::syncfs(fd) }
}

/// `syncfs` の無い環境では `--file-system` を引数なしの同期として扱うため呼ばれない。
#[cfg(all(unix, not(target_os = "linux")))]
fn syncfs(_fd: libc::c_int) -> libc::c_int {
    unreachable!("HAVE_SYNCFS が偽の環境では Mode::FileSystem を使わない")
}

/// 引数なしの同期 (Windows)。`sync ()` に当たる API が無いため、固定ドライブと
/// リムーバブルドライブのボリュームを開いて `FlushFileBuffers` する
/// (管理者権限が無ければ開けない。`sync ()` と同じく失敗は報告しない)。
///
/// 媒体の入っていないリムーバブルドライブでエラーのダイアログを出さないよう、その間は
/// `SEM_FAILCRITICALERRORS` を付ける (終わったら元のモードに戻す)。
#[cfg(windows)]
pub fn sync_all() {
    use windows_sys::Win32::Foundation::{
        CloseHandle, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FlushFileBuffers, GetDriveTypeW, GetLogicalDrives, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Diagnostics::Debug::{SetErrorMode, SEM_FAILCRITICALERRORS};
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;

    // SAFETY: プロセスのエラーモードを変えるだけ。元のモードの他のビットは残す
    let old_mode = unsafe {
        let old = SetErrorMode(SEM_FAILCRITICALERRORS);
        SetErrorMode(old | SEM_FAILCRITICALERRORS);
        old
    };
    // SAFETY: 引数の無い関数
    let drives = unsafe { GetLogicalDrives() };
    for i in 0..26u16 {
        if drives & (1 << i) == 0 {
            continue;
        }
        let letter = u16::from(b'A') + i;
        let root = [letter, u16::from(b':'), u16::from(b'\\'), 0];
        // SAFETY: root は NUL で終わる UTF-16 の文字列
        let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
        if kind != DRIVE_FIXED && kind != DRIVE_REMOVABLE {
            continue;
        }
        let volume = [
            u16::from(b'\\'),
            u16::from(b'\\'),
            u16::from(b'.'),
            u16::from(b'\\'),
            letter,
            u16::from(b':'),
            0,
        ];
        // SAFETY: volume は NUL で終わる UTF-16 の文字列。他のポインタ引数は省略 (null)
        let handle = unsafe {
            CreateFileW(
                volume.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            continue;
        }
        // SAFETY: handle は開いたボリュームのハンドルで、閉じた後は使わない
        unsafe {
            FlushFileBuffers(handle);
            CloseHandle(handle);
        }
    }
    // SAFETY: 元のエラーモードに戻すだけ
    unsafe { SetErrorMode(old_mode) };
}

/// `name` を同期する (Windows)。`mode` によらず `FlushFileBuffers` を使う
/// (gnulib の `fsync`・`fdatasync` と同じ)。
///
/// GNU (gnulib) は読み込み用に開いて `FlushFileBuffers` が `ERROR_ACCESS_DENIED` で失敗すると
/// 成功とみなすため、実際には何も書き出さない。ここでは書き出せるよう、まず読み書き用に開き、
/// 開けなければ読み込み用、書き込み用の順に試す。ディレクトリも開けるよう
/// `FILE_FLAG_BACKUP_SEMANTICS` を付ける (std は付けない)。
#[cfg(windows)]
pub fn sync_file(_mode: Mode, name: &OsStr, report: &mut dyn FnMut(Stage, io::Error)) -> bool {
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

    let open = |read: bool, write: bool| {
        OpenOptions::new()
            .read(read)
            .write(write)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(name)
    };
    let file = match open(true, true) {
        Ok(f) => f,
        Err(_) => match open(true, false) {
            Ok(f) => f,
            Err(rd_err) => match open(false, true) {
                Ok(f) => f,
                Err(_) => {
                    report(Stage::Open, rd_err);
                    return false;
                }
            },
        },
    };
    match file.sync_all() {
        Ok(()) => true,
        // 読み込み専用のハンドルは書き出せないが、gnulib と同じく成功とみなす
        Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => true,
        Err(e) => {
            report(Stage::Sync, e);
            false
        }
    }
}
