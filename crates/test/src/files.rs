//! ファイルの検査 (単項演算子の `-e -f -d ...`、二項演算子の `-nt -ot -ef`、`-t`)。
//!
//! Unix では GNU と同じシステムコールで判定する (`stat`・`lstat`、`-r -w -x` は glibc の Linux では
//! GNU と同じ `euidaccess`、それ以外の Unix では `faccessat (AT_FDCWD, file, mode, AT_EACCESS)`)。
//! Windows では近い意味の判定で代える (README の「GNU との差異」を参照)。

use std::ffi::OsStr;
use std::fs::{self, Metadata};
use std::time::SystemTime;

/// 単項演算子によるファイルの検査の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Test {
    /// `-e`
    Exists,
    /// `-r`
    Readable,
    /// `-w`
    Writable,
    /// `-x`
    Executable,
    /// `-N`
    ModifiedSinceRead,
    /// `-O`
    OwnedByEuid,
    /// `-G`
    OwnedByEgid,
    /// `-f`
    Regular,
    /// `-d`
    Directory,
    /// `-s`
    NonEmpty,
    /// `-S`
    Socket,
    /// `-c`
    CharDevice,
    /// `-b`
    BlockDevice,
    /// `-p`
    Fifo,
    /// `-h`・`-L` (シンボリックリンクをたどらない)
    Symlink,
    /// `-u`
    SetUid,
    /// `-g`
    SetGid,
    /// `-k`
    Sticky,
}

/// `path` に `test` の検査を行う。
pub fn check(test: Test, path: &OsStr) -> bool {
    match test {
        Test::Symlink => fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()),
        Test::Readable => sys::access(path, sys::Access::Read),
        Test::Writable => sys::access(path, sys::Access::Write),
        Test::Executable => sys::access(path, sys::Access::Execute),
        _ => fs::metadata(path).is_ok_and(|m| check_metadata(test, &m)),
    }
}

/// `stat` の結果で決まる検査。
fn check_metadata(test: Test, m: &Metadata) -> bool {
    match test {
        Test::Exists => true,
        Test::Regular => m.is_file(),
        Test::Directory => m.is_dir(),
        Test::NonEmpty => m.len() > 0,
        // 最終変更の時刻が最終アクセスの時刻より後か
        Test::ModifiedSinceRead => match (m.modified(), m.accessed()) {
            (Ok(mtime), Ok(atime)) => mtime > atime,
            _ => false,
        },
        _ => sys::check_metadata(test, m),
    }
}

/// 最終変更の時刻 (`stat` が失敗したら `None`)。`-nt`・`-ot` に使う。
pub fn mtime(path: &OsStr) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

/// 2 つのファイルが同じファイル (デバイスと i ノード番号が等しい) か。`-ef` に使う。
pub fn same_file(a: &OsStr, b: &OsStr) -> bool {
    match (sys::file_id(a), sys::file_id(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// fd が端末か。`-t` に使う。
pub fn isatty(fd: i32) -> bool {
    sys::isatty(fd)
}

#[cfg(unix)]
mod sys {
    use std::ffi::{CString, OsStr};
    use std::fs::{self, Metadata};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{FileTypeExt, MetadataExt};

    use super::Test;

    #[derive(Clone, Copy)]
    pub enum Access {
        Read,
        Write,
        Execute,
    }

    /// 実効ユーザー ID・グループ ID で `path` にアクセスできるか (GNU の `euidaccess`)。
    pub fn access(path: &OsStr, mode: Access) -> bool {
        let Ok(path) = CString::new(path.as_bytes()) else {
            return false;
        };
        let mode = match mode {
            Access::Read => libc::R_OK,
            Access::Write => libc::W_OK,
            Access::Execute => libc::X_OK,
        };
        // glibc の euidaccess は、実 ID と実効 ID が等しければ access (faccessat) を呼ぶだけで、
        // faccessat2 を使わない。faccessat2 を seccomp で拒む環境 (古い Docker の既定のプロファイル等) でも
        // GNU と同じ結果になるよう、glibc では GNU と同じく euidaccess を呼ぶ
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        // SAFETY: `path` は NUL で終わる有効な文字列で、呼び出しの間生きている。
        let ret = unsafe { libc::euidaccess(path.as_ptr(), mode) };
        #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
        // SAFETY: 同上。
        let ret = unsafe { libc::faccessat(libc::AT_FDCWD, path.as_ptr(), mode, libc::AT_EACCESS) };
        ret == 0
    }

    pub fn check_metadata(test: Test, m: &Metadata) -> bool {
        let file_type = m.file_type();
        match test {
            Test::Socket => file_type.is_socket(),
            Test::CharDevice => file_type.is_char_device(),
            Test::BlockDevice => file_type.is_block_device(),
            Test::Fifo => file_type.is_fifo(),
            Test::SetUid => m.mode() & 0o4000 != 0,
            Test::SetGid => m.mode() & 0o2000 != 0,
            Test::Sticky => m.mode() & 0o1000 != 0,
            // SAFETY: geteuid・getegid は常に成功し、副作用も無い。
            Test::OwnedByEuid => m.uid() == unsafe { libc::geteuid() },
            // SAFETY: 同上。
            Test::OwnedByEgid => m.gid() == unsafe { libc::getegid() },
            _ => unreachable!("呼び出し側で扱う検査"),
        }
    }

    pub fn file_id(path: &OsStr) -> Option<(u64, u64)> {
        let m = fs::metadata(path).ok()?;
        Some((m.dev(), m.ino()))
    }

    pub fn isatty(fd: i32) -> bool {
        // SAFETY: isatty は任意の整数を受け付け、開いていない fd では 0 を返すだけ。
        unsafe { libc::isatty(fd) == 1 }
    }
}

#[cfg(windows)]
mod sys {
    use std::ffi::OsStr;
    use std::fs::{File, Metadata, OpenOptions};
    use std::io::IsTerminal;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;

    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
    };

    use super::Test;

    #[derive(Clone, Copy)]
    pub enum Access {
        Read,
        Write,
        Execute,
    }

    /// アクセスできるかの近似。読み込みは存在すれば真、書き込みは読み取り専用の属性が
    /// 無ければ真 (ディレクトリの読み取り専用の属性は Windows が無視するので常に真)、
    /// 実行はディレクトリか、拡張子が `PATHEXT` にあれば真。
    pub fn access(path: &OsStr, mode: Access) -> bool {
        let Ok(m) = std::fs::metadata(path) else {
            return false;
        };
        match mode {
            Access::Read => true,
            Access::Write => m.is_dir() || !m.permissions().readonly(),
            Access::Execute => m.is_dir() || has_executable_extension(Path::new(path)),
        }
    }

    /// 拡張子が `PATHEXT` (無ければ cmd.exe の既定値) に含まれるか。
    fn has_executable_extension(path: &Path) -> bool {
        let Some(ext) = path.extension() else {
            return false;
        };
        let ext = ext.to_string_lossy();
        let pathext = std::env::var("PATHEXT")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD;.VBS;.VBE;.JS;.JSE;.WSF;.WSH;.MSC".to_owned());
        pathext
            .split(';')
            .filter_map(|e| e.strip_prefix('.'))
            .any(|e| e.eq_ignore_ascii_case(&ext))
    }

    /// Windows には無い種類のファイル・属性は偽。所有者は自分とみなす。
    pub fn check_metadata(test: Test, _m: &Metadata) -> bool {
        match test {
            Test::OwnedByEuid | Test::OwnedByEgid => true,
            Test::Socket
            | Test::CharDevice
            | Test::BlockDevice
            | Test::Fifo
            | Test::SetUid
            | Test::SetGid
            | Test::Sticky => false,
            _ => unreachable!("呼び出し側で扱う検査"),
        }
    }

    /// ボリュームのシリアル番号とファイルのインデックス (Unix のデバイスと i ノード番号に当たる)。
    pub fn file_id(path: &OsStr) -> Option<(u64, u64)> {
        // ディレクトリも開けるよう FILE_FLAG_BACKUP_SEMANTICS を付け、属性だけを読む (アクセス権 0)
        let file: File = OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .ok()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: `file` が有効なハンドルを所有しており、`info` は書き込み可能な構造体。
        let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
        if ok == 0 {
            return None;
        }
        let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        Some((u64::from(info.dwVolumeSerialNumber), index))
    }

    /// 標準入出力 (fd 0〜2) だけを調べる。それ以外の fd は偽。
    #[expect(
        clippy::disallowed_methods,
        reason = "端末かどうかを調べるだけで、`std::io` 経由では読み書きしない"
    )]
    pub fn isatty(fd: i32) -> bool {
        match fd {
            0 => std::io::stdin().is_terminal(),
            1 => std::io::stdout().is_terminal(),
            2 => std::io::stderr().is_terminal(),
            _ => false,
        }
    }
}

#[cfg(not(any(unix, windows)))]
mod sys {
    use std::ffi::OsStr;
    use std::fs::Metadata;

    use super::Test;

    #[derive(Clone, Copy)]
    pub enum Access {
        Read,
        Write,
        Execute,
    }

    pub fn access(path: &OsStr, _mode: Access) -> bool {
        std::fs::metadata(path).is_ok()
    }

    pub fn check_metadata(_test: Test, _m: &Metadata) -> bool {
        false
    }

    pub fn file_id(_path: &OsStr) -> Option<(u64, u64)> {
        None
    }

    pub fn isatty(_fd: i32) -> bool {
        false
    }
}
