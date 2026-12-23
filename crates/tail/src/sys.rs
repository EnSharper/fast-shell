//! OS ごとの差を吸収する処理 (ファイルの状態、非ブロッキング、プロセスの生存確認等)。

use std::fs::File;
use std::io;
use std::path::Path;
use std::time::SystemTime;

/// ファイルの種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    windows,
    expect(
        dead_code,
        reason = "Windows ではソケット・ブロックデバイス・シンボリックリンクを判別しない"
    )
)]
pub enum Kind {
    Regular,
    Directory,
    Fifo,
    Socket,
    CharDevice,
    BlockDevice,
    Symlink,
    Other,
}

impl Kind {
    /// tail で扱える種類か (GNU の `IS_TAILABLE_FILE_TYPE`)。
    pub fn is_tailable(self) -> bool {
        matches!(
            self,
            Kind::Regular | Kind::Fifo | Kind::Socket | Kind::CharDevice
        )
    }
}

/// `fstat` の結果のうち tail が使うもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stat {
    pub kind: Kind,
    /// 種類と許可を含むモード (Unix の `st_mode`。それ以外では種類から作った値)。
    pub mode: u32,
    pub size: u64,
    pub mtime: Option<SystemTime>,
    pub dev: u64,
    pub ino: u64,
    /// 入出力に適したブロックサイズ (`ST_BLKSIZE`)。
    pub blksize: u64,
}

impl Stat {
    pub fn is_regular(&self) -> bool {
        self.kind == Kind::Regular
    }
}

#[cfg(unix)]
fn stat_from_metadata(meta: &std::fs::Metadata) -> Stat {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let ft = meta.file_type();
    let kind = if ft.is_file() {
        Kind::Regular
    } else if ft.is_dir() {
        Kind::Directory
    } else if ft.is_fifo() {
        Kind::Fifo
    } else if ft.is_socket() {
        Kind::Socket
    } else if ft.is_char_device() {
        Kind::CharDevice
    } else if ft.is_block_device() {
        Kind::BlockDevice
    } else if ft.is_symlink() {
        Kind::Symlink
    } else {
        Kind::Other
    };
    // gnulib の ST_BLKSIZE と同じく、0 や極端に大きい値は 512 にする
    let blksize = match meta.blksize() {
        0 => 512,
        b if b > (usize::MAX as u64) / 8 + 1 => 512,
        b => b,
    };
    Stat {
        kind,
        mode: meta.mode(),
        size: meta.size(),
        mtime: meta.modified().ok(),
        dev: meta.dev(),
        ino: meta.ino(),
        blksize,
    }
}

/// 開いているファイルの状態を得る。
#[cfg(unix)]
pub fn fstat(file: &File) -> io::Result<Stat> {
    Ok(stat_from_metadata(&file.metadata()?))
}

/// パス名の状態を得る (シンボリックリンクはたどる)。
#[cfg(target_os = "linux")]
pub fn stat_path(path: &Path) -> io::Result<Stat> {
    Ok(stat_from_metadata(&std::fs::metadata(path)?))
}

#[cfg(windows)]
pub fn fstat(file: &File) -> io::Result<Stat> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, GetFileType, BY_HANDLE_FILE_INFORMATION, FILE_TYPE_CHAR,
        FILE_TYPE_DISK, FILE_TYPE_PIPE,
    };
    let meta = file.metadata()?;
    let handle = file.as_raw_handle();
    // SAFETY: `file` が有効なハンドルを所有しており、呼び出し中は閉じられない。
    let file_type = unsafe { GetFileType(handle) };
    let kind = if meta.is_dir() {
        Kind::Directory
    } else {
        match file_type {
            FILE_TYPE_DISK => Kind::Regular,
            FILE_TYPE_PIPE => Kind::Fifo,
            FILE_TYPE_CHAR => Kind::CharDevice,
            _ => Kind::Other,
        }
    };
    let (mut dev, mut ino) = (0, 0);
    if kind == Kind::Regular {
        // SAFETY: ゼロ初期化した構造体へのポインタを渡す。
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: 有効なハンドルと書き込み可能な構造体を渡す。
        if unsafe { GetFileInformationByHandle(handle, &mut info) } != 0 {
            let id = fsh_common::fileid::FileId::from_info(&info);
            (dev, ino) = (id.dev, id.ino);
        }
    }
    let size = if kind == Kind::Regular { meta.len() } else { 0 };
    Ok(Stat {
        kind,
        mode: kind as u32,
        size,
        mtime: meta.modified().ok(),
        dev,
        ino,
        blksize: 4096,
    })
}

/// パス名がシンボリックリンクか (`lstat`)。
pub fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// ファイルを開く。`nonblocking` なら `O_NONBLOCK` を付ける (Unix のみ)。
pub fn open(path: &Path, nonblocking: bool) -> io::Result<File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    if nonblocking {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    let _ = nonblocking;
    opts.open(path)
}

/// `O_NONBLOCK` を付ける (GNU と同じく外すことはしない)。Unix 以外では何もしない。
pub fn set_nonblocking(file: &File) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let fd = file.as_raw_fd();
        // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
        let old = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if old < 0 {
            return Err(io::Error::last_os_error());
        }
        let new = old | libc::O_NONBLOCK;
        // SAFETY: 同上。
        if new != old && unsafe { libc::fcntl(fd, libc::F_SETFL, new) } == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        Ok(())
    }
}

/// エラーが「一時的に読めない」(`EAGAIN`) か。
pub fn is_eagain(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::WouldBlock
}

/// OS のエラー番号が「存在しない」(`ENOENT`) か。
pub fn is_enoent(errnum: i32) -> bool {
    #[cfg(unix)]
    {
        errnum == libc::ENOENT
    }
    #[cfg(windows)]
    {
        // ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND
        errnum == 2 || errnum == 3
    }
}

/// `EPERM` か。
pub fn is_eperm(err: &io::Error) -> bool {
    #[cfg(unix)]
    {
        err.raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        let _ = err;
        false
    }
}

/// プロセス `pid` が終了しているか (GNU の `kill (pid, 0) != 0 && errno != EPERM`)。
pub fn process_is_dead(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: シグナル 0 は存在確認だけで、何も送らない。
        let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
        r != 0 && io::Error::last_os_error().raw_os_error() != Some(libc::EPERM)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{
            CloseHandle, GetLastError, ERROR_ACCESS_DENIED, STILL_ACTIVE,
        };
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        // SAFETY: ハンドルを得るだけで、ポインタは渡さない。
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            // 権限が無い場合は生きているとみなす (EPERM と同じ)
            // SAFETY: 引数無しの API。
            return unsafe { GetLastError() } != ERROR_ACCESS_DENIED;
        }
        let mut code = 0u32;
        // SAFETY: 有効なハンドルと書き込み可能な変数を渡す。
        let ok = unsafe { GetExitCodeProcess(handle, &mut code) };
        // SAFETY: OpenProcess で得たハンドルを 1 度だけ閉じる。
        unsafe { CloseHandle(handle) };
        ok != 0 && code != STILL_ACTIVE as u32
    }
}

/// 出力先のパイプの読み手が終了しているか (GNU の `iopoll (-1, STDOUT_FILENO, false)`)。
/// Unix 以外では常に偽 (書き込み時の EPIPE で検出する)。
pub fn output_is_broken(out: &File) -> bool {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let mut pfd = libc::pollfd {
            fd: out.as_raw_fd(),
            events: libc::POLLRDBAND,
            revents: 0,
        };
        loop {
            // SAFETY: 長さ 1 の pollfd 配列を渡す。
            let r = unsafe { libc::poll(&mut pfd, 1, 0) };
            if r < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return false;
            }
            return r > 0 && pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = out;
        false
    }
}

/// ファイルがネットワーク上 (またはローカルと判定できないファイルシステム) にあるか
/// (GNU の `fremote`)。調べられなかった場合のエラーも返す (パイプの `ENOSYS` は除く)。
///
/// Linux 以外では GNU と同じく常に真 (保守的にポーリングする)。
pub fn is_remote(file: &File) -> (bool, Option<io::Error>) {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;

        // 32bit の glibc では LFS の版を使う (ブロック数・i ノード数が 32bit に収まらない
        // ファイルシステムで EOVERFLOW にならないように。GNU と同じ)
        #[cfg(not(target_env = "gnu"))]
        use libc::{fstatfs, statfs as statfs_t};
        #[cfg(target_env = "gnu")]
        use libc::{fstatfs64 as fstatfs, statfs64 as statfs_t};

        // SAFETY: ゼロ初期化した構造体へのポインタを渡す。
        let mut buf: statfs_t = unsafe { std::mem::zeroed() };
        // SAFETY: 有効な記述子と書き込み可能な構造体を渡す。
        if unsafe { fstatfs(file.as_raw_fd(), &mut buf) } != 0 {
            let err = io::Error::last_os_error();
            let report = (err.raw_os_error() != Some(libc::ENOSYS)).then_some(err);
            return (true, report);
        }
        (!LOCAL_FS_MAGICS.contains(&(buf.f_type as u32)), None)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = file;
        (true, None)
    }
}

/// ローカルと判定するファイルシステムの種類 (`statfs` の `f_type`)。
/// coreutils 9.4 の `fs-is-local.h` で「ローカル」とされているもの。
#[cfg(target_os = "linux")]
const LOCAL_FS_MAGICS: [u32; 104] = [
    0x5A3C69F0, 0xADF5, 0xADFF, 0x9041934, 0x187, 0x13661366, 0x42465331, 0x62646576, 0x1BADFACE,
    0x6C6F6F70, 0xCAFE4A11, 0x42494E4D, 0x9123683E, 0x73727279, 0x27E0EB, 0x63677270, 0x12FF7B7,
    0x62656570, 0x28CD3D45, 0x453DCD28, 0x64646178, 0x64626720, 0x1373, 0x454D444D, 0x1CD1,
    0x444D4142, 0xF15F, 0xDE5E81E4, 0x414A53, 0xE0F5E1E2, 0x2011BAB0, 0x45584653, 0x5DF5, 0x137D,
    0xEF53, 0xEF51, 0xF2F52010, 0x4006, 0xBAD1DEA, 0x4244, 0x482B, 0x4858, 0xC0FFEE, 0xF995E849,
    0x958458F6, 0x11307854, 0x2BAD1DEA, 0x9660, 0x4004, 0x4000, 0x7C0, 0x72B6, 0x3153464A,
    0xC97E8168, 0x5346314D, 0x137F, 0x138F, 0x2468, 0x2478, 0x4D5A, 0x19800202, 0x4D44, 0x3434,
    0x6E736673, 0x5346544E, 0x9FA1, 0xC7571590, 0x9FA0, 0x6165676C, 0x2F, 0x68191122, 0x858458F6,
    0x7655821, 0x52654973, 0x7275, 0x67596969, 0x5DCA2DF5, 0x5345434D, 0x73636673, 0xF97CFF8C,
    0x43415D53, 0x534F434B, 0x73717368, 0x62656572, 0x12FF7B6, 0x12FF7B5, 0x1021994, 0x74726163,
    0x24051905, 0x15013346, 0x11954, 0x54190100, 0x9FA2, 0x1021997, 0x565A4653, 0x53464846,
    0xABBA1974, 0x12FF7B4, 0x58465342, 0x12FD16D, 0x33, 0x2FC12FC1, 0x5A4F4653, 0x58295829,
];

/// 入力のパイプの容量を広げる (書き手との切り替えを減らす)。失敗しても無視する。
pub fn grow_pipe(file: &File) {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        const PIPE_SIZE: libc::c_int = 1 << 20;
        let fd = file.as_raw_fd();
        // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
        unsafe {
            let current = libc::fcntl(fd, libc::F_GETPIPE_SZ);
            if (0..PIPE_SIZE).contains(&current) {
                libc::fcntl(fd, libc::F_SETPIPE_SZ, PIPE_SIZE);
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = file;
}

/// 位置を指定して読む (ファイル位置は変わらない、Windows では変わる)。
/// 割り込みは読み直す。
pub fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    loop {
        #[cfg(unix)]
        let r = std::os::unix::fs::FileExt::read_at(file, buf, offset);
        #[cfg(windows)]
        let r = std::os::windows::fs::FileExt::seek_read(file, buf, offset);
        match r {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            r => return r,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tailable_kinds() {
        assert!(Kind::Regular.is_tailable());
        assert!(Kind::Fifo.is_tailable());
        assert!(!Kind::Directory.is_tailable());
        assert!(!Kind::BlockDevice.is_tailable());
    }

    #[test]
    fn own_process_is_alive() {
        assert!(!process_is_dead(std::process::id()));
    }

    #[test]
    fn fstat_regular_file() {
        let path = std::env::temp_dir().join(format!("fsh-tail-sys-{}", std::process::id()));
        std::fs::write(&path, b"12345").unwrap();
        let f = File::open(&path).unwrap();
        let st = fstat(&f).unwrap();
        assert!(st.is_regular());
        assert_eq!(st.size, 5);
        let mut buf = [0u8; 3];
        assert_eq!(read_at(&f, &mut buf, 2).unwrap(), 3);
        assert_eq!(&buf, b"345");
        drop(f);
        let _ = std::fs::remove_file(&path);
    }
}
