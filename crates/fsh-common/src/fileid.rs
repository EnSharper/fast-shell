//! ファイルの識別子 (GNU の `SAME_INODE` の比較に使う、デバイス番号と i ノード番号の組)。
//!
//! - Unix: `st_dev` と `st_ino`。
//! - Windows: `GetFileInformationByHandle` のボリュームのシリアル番号 (`dwVolumeSerialNumber`) と
//!   ファイルのインデックス (`nFileIndexHigh`・`nFileIndexLow`)。
//!
//! パスから識別子を取る処理は、開き方 (Windows のアクセス権やディレクトリを開けるか) がコマンドごとに
//! 違うため置かない。開いたファイルから [`file_id`] で取る。

use std::fs::File;

/// ファイルの識別子 (Unix のデバイス番号と i ノード番号に当たる)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileId {
    /// デバイス番号 (Windows はボリュームのシリアル番号)。
    pub dev: u64,
    /// i ノード番号 (Windows はファイルのインデックス)。
    pub ino: u64,
}

impl FileId {
    /// メタデータの `st_dev`・`st_ino`。
    #[cfg(unix)]
    #[must_use]
    pub fn from_metadata(meta: &std::fs::Metadata) -> FileId {
        use std::os::unix::fs::MetadataExt;
        FileId {
            dev: meta.dev(),
            ino: meta.ino(),
        }
    }

    /// `GetFileInformationByHandle` の結果のボリュームのシリアル番号とファイルのインデックス。
    #[cfg(windows)]
    #[must_use]
    pub fn from_info(
        info: &windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION,
    ) -> FileId {
        FileId {
            dev: u64::from(info.dwVolumeSerialNumber),
            ino: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        }
    }
}

/// 開いているファイルの識別子。取得できなければ `None`。
#[cfg(unix)]
pub fn file_id(file: &File) -> Option<FileId> {
    Some(FileId::from_metadata(&file.metadata().ok()?))
}

/// 開いているファイルの識別子 (ボリュームのシリアル番号とファイルのインデックス)。取得できなければ
/// `None`。
#[cfg(windows)]
pub fn file_id(file: &File) -> Option<FileId> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `file` が有効なハンドルを所有しており、`info` は書き込み可能な構造体。
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    (ok != 0).then(|| FileId::from_info(&info))
}

/// 識別子を取れないプラットフォームでは常に `None`。
#[cfg(not(any(unix, windows)))]
pub fn file_id(_file: &File) -> Option<FileId> {
    None
}

/// 標準エラーの出力先の識別子。取得できなければ `None`。
///
/// 複製して閉じると、書き込みの失敗を最初の `close` で 1 度だけ返すファイルシステム (NFS など) で、標準出力と
/// 同じファイルに書いたときのエラーが失われるので、fd 2 をそのまま調べる。
#[cfg(unix)]
pub fn stderr_id() -> Option<FileId> {
    use std::os::fd::FromRawFd;
    // SAFETY: fd 2 を借りて `fstat` するだけで、`ManuallyDrop` により閉じない。閉じていれば `EBADF` になる。
    let file = std::mem::ManuallyDrop::new(unsafe { File::from_raw_fd(2) });
    file_id(&file)
}

/// 標準エラーの出力先の識別子。取得できなければ `None`。
#[cfg(windows)]
#[expect(
    clippy::disallowed_methods,
    reason = "標準エラーのハンドルを借りて複製するだけで、`std::io` 経由では書き込まない"
)]
pub fn stderr_id() -> Option<FileId> {
    use std::os::windows::io::AsHandle;
    let handle = std::io::stderr().as_handle().try_clone_to_owned();
    file_id(&File::from(handle.ok()?))
}

/// 識別子を取れないプラットフォームでは常に `None`。
#[cfg(not(any(unix, windows)))]
pub fn stderr_id() -> Option<FileId> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_file_same_id() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let a = File::open(&path).unwrap();
        let b = File::open(&path).unwrap();
        let id = file_id(&a);
        assert!(id.is_some());
        assert_eq!(id, file_id(&b));
        let other = File::open(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs"))
            .unwrap();
        assert_ne!(id, file_id(&other));
        #[cfg(unix)]
        assert_eq!(id, Some(FileId::from_metadata(&path.metadata().unwrap())));
    }
}
