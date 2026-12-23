//! 雛形の名前での一時ファイル・ディレクトリの作成 (gnulib の `gen_tempname_len`)。
//!
//! 雛形の `X` を乱数の文字に置き換えて作成を試みる。乱数と、名前が既にあったときのやり直しは
//! [`fsh_common::tempname`] による。

use std::ffi::OsString;
use std::io;
use std::path::Path;

use fsh_common::{osstr, tempname};

/// 作るものの種類 (gnulib の `GT_FILE`・`GT_DIR`・`GT_NOCREATE`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    NoCreate,
}

/// `name` の末尾の `suffix_len` バイトの直前の `x_len` バイトを乱数の文字に置き換えながら、
/// `kind` のものを作る。成功したら作った名前を返す。
///
/// 名前を使い切ったら `EEXIST` のエラーを返す (gnulib と同じ)。
pub fn generate(name: &[u8], x_len: usize, suffix_len: usize, kind: Kind) -> io::Result<OsString> {
    let mut buf = name.to_vec();
    let start = buf.len() - suffix_len - x_len;
    tempname::with_random_name(x_len, |x| {
        buf[start..start + x_len].copy_from_slice(x.as_bytes());
        let path = osstr::from_bytes(&buf);
        try_create(Path::new(&path), kind)?;
        Ok(path)
    })
}

/// `path` に `kind` のものを作る。名前が既にあれば `EEXIST`。
fn try_create(path: &Path, kind: Kind) -> io::Result<()> {
    match kind {
        // gnulib の `try_file`: モード 0600 で作って閉じる
        Kind::File => close(tempname::create_new(path, false)?),
        Kind::Dir => create_dir(path).map_err(|e| tempname::normalize_exists(path, e)),
        Kind::NoCreate => check_absent(path),
    }
}

/// gnulib の `try_dir`: モード 0700 で作る。
fn create_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir(path)
    }
}

/// gnulib の `try_nocreate`: `lstat` して、無ければ (`ENOENT`) 成功、あれば既にある扱い。
fn check_absent(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Err(tempname::exists_error()),
        Err(e) if is_not_found(&e) => Ok(()),
        #[cfg(unix)]
        Err(e) if e.raw_os_error() == Some(libc::EOVERFLOW) => Err(tempname::exists_error()),
        Err(e) => Err(e),
    }
}

/// `ENOENT` か (Windows ではパスの途中が無い場合を含む)。
fn is_not_found(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        e.raw_os_error() == Some(libc::ENOENT)
    }
    #[cfg(not(unix))]
    {
        e.kind() == io::ErrorKind::NotFound
    }
}

/// ファイルを閉じ、`close` のエラーを返す。
#[cfg(unix)]
fn close(file: std::fs::File) -> io::Result<()> {
    use std::os::fd::IntoRawFd;
    let fd = file.into_raw_fd();
    // SAFETY: `into_raw_fd` で所有権を受け取った記述子を一度だけ閉じる。
    if unsafe { libc::close(fd) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Windows ではハンドルを閉じるときのエラーを報告しない。
#[cfg(not(unix))]
fn close(file: std::fs::File) -> io::Result<()> {
    drop(file);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_and_retries() {
        let dir = std::env::temp_dir().join(format!("mktemp-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let mut tmpl = osstr::to_bytes(dir.as_os_str()).into_owned();
        tmpl.extend_from_slice(b"/aXXXb");
        let a = generate(&tmpl, 3, 1, Kind::File).unwrap();
        let b = generate(&tmpl, 3, 1, Kind::Dir).unwrap();
        assert!(Path::new(&a).is_file());
        assert!(Path::new(&b).is_dir());
        let c = generate(&tmpl, 3, 1, Kind::NoCreate).unwrap();
        assert!(!Path::new(&c).exists());
        let c = osstr::to_bytes(&c).into_owned();
        assert_eq!(c.len(), tmpl.len());
        assert!(c.ends_with(b"b"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
