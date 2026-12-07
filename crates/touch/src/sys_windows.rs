//! Windows でのファイル操作 (Unix の動作を近似する。差異は README を参照)。
//!
//! 時刻は std の `File::set_times` (`SetFileTime`) で変える。分解能は 100 ナノ秒。
//! 扱える時刻は、`-t`・`-d` の暦の日時と古い形式が 1970〜3000 年 (UCRT の `_mktime64`。date と同じ)、
//! `-d @秒数` と `-r` が 1601 年以降。

use std::ffi::OsStr;
use std::fs::{File, FileTimes, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::Time;
use fsh_common::datetime::Timespec;

/// `FILE_WRITE_ATTRIBUTES` (時刻を変えるのに必要なアクセス権)。
const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
/// `FILE_FLAG_BACKUP_SEMANTICS` (ディレクトリを開くのに必要)。
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
/// `FILE_FLAG_OPEN_REPARSE_POINT` (シンボリックリンク自体を開く)。
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
/// `ERROR_INVALID_HANDLE`。
const ERROR_INVALID_HANDLE: i32 = 6;

/// 書き込み用に開いた (または作った) ファイル。
pub struct Opened(File);

/// 書き込み用に開く。無ければ作る。
pub fn open(name: &OsStr) -> io::Result<Opened> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(name)
        .map(Opened)
}

/// 開いたファイルを閉じる (エラーは報告しない)。
pub fn close(opened: Opened) -> io::Result<()> {
    drop(opened);
    Ok(())
}

fn to_system_time(t: Timespec) -> io::Result<SystemTime> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
    let nsec = Duration::from_nanos(u64::try_from(t.nsec).map_err(|_| invalid())?);
    let base = if t.sec >= 0 {
        UNIX_EPOCH.checked_add(Duration::from_secs(t.sec.unsigned_abs()))
    } else {
        UNIX_EPOCH.checked_sub(Duration::from_secs(t.sec.unsigned_abs()))
    };
    base.and_then(|b| b.checked_add(nsec)).ok_or_else(invalid)
}

fn file_times(times: Option<[Time; 2]>) -> io::Result<FileTimes> {
    let now = SystemTime::now();
    let [a, m] = times.unwrap_or([Time::Now, Time::Now]);
    let mut ft = FileTimes::new();
    match a {
        Time::Now => ft = ft.set_accessed(now),
        Time::Omit => {}
        Time::At(t) => ft = ft.set_accessed(to_system_time(t)?),
    }
    match m {
        Time::Now => ft = ft.set_modified(now),
        Time::Omit => {}
        Time::At(t) => ft = ft.set_modified(to_system_time(t)?),
    }
    Ok(ft)
}

/// 開いたファイルの時刻を変える。
pub fn set_times_opened(opened: &Opened, times: Option<[Time; 2]>) -> io::Result<()> {
    opened.0.set_times(file_times(times)?)
}

/// 標準出力のファイルの時刻を変える (`-`)。
pub fn set_times_stdout(times: Option<[Time; 2]>) -> io::Result<()> {
    let ft = file_times(times)?;
    fsh_common::stdout_file()?.set_times(ft)
}

/// 名前で指定したファイルの時刻を変える (`-h` ならシンボリックリンク自体)。
pub fn set_times_path(
    name: &OsStr,
    times: Option<[Time; 2]>,
    no_dereference: bool,
) -> io::Result<()> {
    let ft = file_times(times)?;
    let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
    if no_dereference {
        flags |= FILE_FLAG_OPEN_REPARSE_POINT;
    }
    OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(flags)
        .open(name)?
        .set_times(ft)
}

/// 開けなかった理由がディレクトリだからか。
pub fn open_error_is_dir(_e: &io::Error, name: &OsStr) -> bool {
    std::fs::metadata(name).is_ok_and(|m| m.is_dir())
}

/// `-c` で無いファイルを黙って飛ばすか。
pub fn is_enoent(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound
}

/// 標準出力が無いか。
pub fn is_ebadf(e: &io::Error) -> bool {
    e.raw_os_error() == Some(ERROR_INVALID_HANDLE)
}

/// `-r` のファイルのアクセス時刻と更新時刻 (`-h` ならシンボリックリンク自体)。
pub fn reference_times(name: &OsStr, no_dereference: bool) -> io::Result<[Timespec; 2]> {
    let meta = if no_dereference {
        std::fs::symlink_metadata(name)?
    } else {
        std::fs::metadata(name)?
    };
    Ok([
        Timespec::from_system_time(meta.accessed()?),
        Timespec::from_system_time(meta.modified()?),
    ])
}
