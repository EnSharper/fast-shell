//! シークできない入力 (パイプ・端末) の扱い。
//!
//! GNU tac はシークできない入力を一時ファイル (`$TMPDIR` か `/tmp` の `cutmpXXXXXX`) に
//! 書き出してから逆順に処理する。本実装はまずメモリに読み、[`MEM_LIMIT`] を超えたら
//! 一時ファイルに書き出す。

use std::fs::{File, OpenOptions};
use std::io::{self, Cursor, Read, Write};
use std::path::{Path, PathBuf};

use fsh_common::safeio::safe_read;

/// メモリに読む上限。これを超えたら一時ファイルに書き出す。
pub const MEM_LIMIT: usize = 64 * 1024 * 1024;

/// 一度に読む量。
const CHUNK: usize = 1024 * 1024;

/// 読み込んだ入力。
pub enum Spilled {
    Memory(Cursor<Vec<u8>>),
    /// 一時ファイル (位置は末尾)。表示用の名前を持つ。
    Temp(File, PathBuf),
}

/// コピーの失敗。
pub enum CopyError {
    /// 入力の読み込みエラー。
    Read(io::Error),
    /// 一時ファイルを作れなかった (テンプレートの名前とエラー)。
    Create(PathBuf, io::Error),
    /// 一時ファイルへの書き込みエラー。
    Write(PathBuf, io::Error),
}

/// `input` を最後まで読む。`mem_limit` バイトを超えたら一時ファイルに書き出す。
pub fn copy_to_temp<R: Read>(input: &mut R, mem_limit: usize) -> Result<(Spilled, u64), CopyError> {
    let mut data = Vec::new();
    loop {
        if data.len() >= mem_limit {
            return spill(input, data);
        }
        let len = data.len();
        data.resize(len + CHUNK, 0);
        match safe_read(input, &mut data[len..]) {
            Ok(n) => {
                data.truncate(len + n);
                if n == 0 {
                    break;
                }
            }
            Err(e) => return Err(CopyError::Read(e)),
        }
    }
    let total = data.len() as u64;
    let mut cursor = Cursor::new(data);
    // GNU と同じく、位置を末尾に置いて渡す
    cursor.set_position(total);
    Ok((Spilled::Memory(cursor), total))
}

/// メモリに読んだ `data` と残りの入力を一時ファイルに書き出す。
fn spill<R: Read>(input: &mut R, data: Vec<u8>) -> Result<(Spilled, u64), CopyError> {
    let (mut file, path) = create_temp()?;
    let mut total = data.len() as u64;
    file.write_all(&data)
        .map_err(|e| CopyError::Write(path.clone(), e))?;
    drop(data);
    let mut buf = vec![0; CHUNK];
    loop {
        let n = safe_read(input, &mut buf).map_err(CopyError::Read)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| CopyError::Write(path.clone(), e))?;
        total += n as u64;
    }
    Ok((Spilled::Temp(file, path), total))
}

/// 一時ファイルを置くディレクトリ (glibc の `path_search` と同じく `$TMPDIR` が
/// ディレクトリならそれ、そうでなければ `/tmp`)。
fn temp_dir() -> PathBuf {
    #[cfg(unix)]
    {
        if let Some(dir) = std::env::var_os("TMPDIR") {
            let dir = PathBuf::from(dir);
            if !dir.as_os_str().is_empty() && dir.is_dir() {
                return dir;
            }
        }
        PathBuf::from("/tmp")
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir()
    }
}

/// 一時ファイルを作る。Unix では作成直後に削除し、Windows では閉じると削除されるようにする。
fn create_temp() -> Result<(File, PathBuf), CopyError> {
    let dir = temp_dir();
    let pid = std::process::id();
    let mut last_err = None;
    for attempt in 0..100u32 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let path = dir.join(format!("cutmp{pid:x}{nanos:x}{attempt}"));
        match open_new(&path) {
            Ok(file) => {
                #[cfg(unix)]
                let _ = std::fs::remove_file(&path);
                return Ok((file, path));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last_err = Some(e),
            Err(e) => {
                last_err = Some(e);
                break;
            }
        }
    }
    let err = last_err.unwrap_or_else(|| io::Error::from(io::ErrorKind::AlreadyExists));
    Err(CopyError::Create(dir.join("cutmpXXXXXX"), err))
}

fn open_new(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_DELETE_ON_CLOSE。削除を許す共有モード (読み・書き・削除)
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
        opts.custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .share_mode(0x1 | 0x2 | 0x4);
    }
    opts.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_file_is_created_and_usable() {
        let (mut file, path) = match create_temp() {
            Ok(x) => x,
            Err(_) => panic!("一時ファイルを作れない"),
        };
        assert!(path.to_string_lossy().contains("cutmp"));
        file.write_all(b"abc").unwrap();
        use std::io::Seek;
        file.rewind().unwrap();
        let mut s = String::new();
        file.read_to_string(&mut s).unwrap();
        assert_eq!(s, "abc");
    }

    fn contents(spilled: Spilled) -> Vec<u8> {
        use std::io::Seek;
        let mut out = Vec::new();
        match spilled {
            Spilled::Memory(c) => out = c.into_inner(),
            Spilled::Temp(mut f, _) => {
                // 位置は末尾にある
                let end = f.stream_position().unwrap();
                f.rewind().unwrap();
                f.read_to_end(&mut out).unwrap();
                assert_eq!(end, out.len() as u64);
            }
        }
        out
    }

    #[test]
    fn copy_in_memory_and_spill_to_temp() {
        let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        // 上限以下ならメモリに読む
        let (spilled, n) = match copy_to_temp(&mut Cursor::new(&data), MEM_LIMIT) {
            Ok(x) => x,
            Err(_) => panic!("読めない"),
        };
        assert!(matches!(spilled, Spilled::Memory(_)));
        assert_eq!(n, data.len() as u64);
        assert_eq!(contents(spilled), data);
        // 上限を超えたら一時ファイルに書き出す
        let (spilled, n) = match copy_to_temp(&mut Cursor::new(&data), 1) {
            Ok(x) => x,
            Err(_) => panic!("読めない"),
        };
        assert!(matches!(spilled, Spilled::Temp(..)));
        assert_eq!(n, data.len() as u64);
        assert_eq!(contents(spilled), data);
    }
}
