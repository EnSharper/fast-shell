//! SELinux の低い層の処理 (libselinux 3.5 の一部の代わり。Unix のみ)。
//!
//! chcon・runcon (`chcon::selinux`)・id・ls・stat が同じ手順で行っていた部分だけを置く。
//! プロセスのコンテキストの読み方はコマンドごとに違う (README の「GNU との差異」に書いた近似の度合いが
//! 違う) ので、ここには置かない。
//!
//! - [`is_selinux_enabled`]・[`selinux_mnt`]: libselinux の `is_selinux_enabled` と、その初期化
//!   (`init_selinuxmnt`) が探す selinuxfs の場所。
//! - [`getfilecon_raw`]: libselinux の `getfilecon_raw`・`lgetfilecon_raw` (拡張属性
//!   `security.selinux` を読む。mcstrans による変換はしない)。
//! - [`is_selinuxfs`]・[`is_read_only`]: libselinux の `verify_selinuxmnt` の部品 (`statfs` の
//!   `f_type` と、`statvfs` の `ST_RDONLY`)。
//!
//! Linux 以外の Unix では、GNU を libselinux 無しでビルドした場合と同じく、コンテキストは
//! `ENOTSUP` で読めず、selinuxfs は無い。

use std::ffi::CStr;
use std::io;

/// 拡張属性の名前 (`XATTR_NAME_SELINUX`)。
pub const XATTR_NAME: &CStr = c"security.selinux";

/// `getxattr` の最初のバッファの大きさ (libselinux の `INITCONTEXTLEN`)。
#[cfg(target_os = "linux")]
const INITCONTEXTLEN: usize = 255;

/// selinuxfs の `f_type` (`SELINUX_MAGIC`)。
#[cfg(target_os = "linux")]
const SELINUX_MAGIC: u64 = 0xf97c_ff8c;

/// `getxattr`・`lgetxattr` (`buf` が空なら大きさを調べる)。
#[cfg(target_os = "linux")]
fn get_xattr(path: &CStr, follow: bool, buf: &mut [u8]) -> isize {
    let (p, n) = (buf.as_mut_ptr().cast(), buf.len());
    // SAFETY: path・XATTR_NAME は NUL で終わる文字列で、buf は n バイト書き込める (n が 0 なら
    // 書き込まずに大きさだけを返す)。
    unsafe {
        if follow {
            libc::getxattr(path.as_ptr(), XATTR_NAME.as_ptr(), p, n)
        } else {
            libc::lgetxattr(path.as_ptr(), XATTR_NAME.as_ptr(), p, n)
        }
    }
}

/// `path` のコンテキストを拡張属性からそのまま読む (libselinux の `getfilecon_raw`。`follow` が
/// 偽なら `lgetfilecon_raw`)。
///
/// libselinux と同じく 255 バイトで読み、足りなければ (`ERANGE`) 大きさを調べて読み直す。値は最初の
/// NUL の手前まで。空の値は `ENOTSUP` にする。
///
/// # Errors
///
/// 拡張属性を読めない場合 (付いていなければ `ENODATA`)。Linux 以外では常に `ENOTSUP`
/// (GNU を libselinux 無しでビルドした場合と同じ)。名前は `&CStr` で受け取るので、NUL を含んで
/// `CString` を作れない名前は、ここを呼ぶ前に呼び出し側がエラーにする (ls・stat は `ENOENT`)。
pub fn getfilecon_raw(path: &CStr, follow: bool) -> io::Result<Vec<u8>> {
    #[cfg(target_os = "linux")]
    {
        let mut buf = vec![0u8; INITCONTEXTLEN + 1];
        let mut ret = get_xattr(path, follow, &mut buf[..INITCONTEXTLEN]);
        if ret < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ERANGE) {
            let size = get_xattr(path, follow, &mut []);
            let size = usize::try_from(size).map_err(|_| io::Error::last_os_error())?;
            buf = vec![0u8; size + 1];
            ret = get_xattr(path, follow, &mut buf[..size]);
        }
        let len = match usize::try_from(ret) {
            Err(_) => return Err(io::Error::last_os_error()),
            // 空の値はエラーにする
            Ok(0) => return Err(io::Error::from_raw_os_error(libc::ENOTSUP)),
            Ok(len) => len,
        };
        buf.truncate(len);
        if let Some(end) = buf.iter().position(|&b| b == 0) {
            buf.truncate(end);
        }
        Ok(buf)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (path, follow);
        Err(io::Error::from_raw_os_error(libc::ENOTSUP))
    }
}

/// `path` が selinuxfs か (`statfs` の `f_type` が `SELINUX_MAGIC`。libselinux の
/// `verify_selinuxmnt` と同じく `EINTR` ならやり直す)。調べられなければ偽。Linux 以外では常に偽。
pub fn is_selinuxfs(path: &CStr) -> bool {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: statfs64 は C の構造体で、すべて 0 のビット列は有効な値。
        let mut st: libc::statfs64 = unsafe { std::mem::zeroed() };
        let rc = loop {
            // SAFETY: path は NUL で終わる文字列で、st は有効な書き込み先。
            let rc = unsafe { libc::statfs64(path.as_ptr(), &mut st) };
            if rc < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            break rc;
        };
        // f_type の型はアーキテクチャによって違う (i686 では負の i32 になる)
        let magic = st.f_type as u64 & 0xffff_ffff;
        rc == 0 && magic == SELINUX_MAGIC
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        false
    }
}

/// `path` が selinuxfs なら、読み書きできるか (libselinux の `verify_selinuxmnt`)。selinuxfs でなければ
/// `None`。
#[cfg(target_os = "linux")]
fn verify_selinuxmnt(path: &CStr) -> Option<bool> {
    if !is_selinuxfs(path) {
        return None;
    }
    is_read_only(path).map(|ro| !ro)
}

/// libselinux の `init_selinuxmnt`。
///
/// `/sys/fs/selinux`、`/selinux` の順に selinuxfs を探し、どちらでもなければ `/proc/filesystems` に
/// selinuxfs があるとき (読めなければあるものとする。`selinuxfs_exists`) だけ `/proc/mounts` から
/// 探す。最初に見つかった selinuxfs が読み取り専用なら `None` (次の候補は見ない)。
#[cfg(target_os = "linux")]
fn find_selinux_mnt() -> Option<std::ffi::CString> {
    use std::ffi::CString;
    for path in [c"/sys/fs/selinux", c"/selinux"] {
        if let Some(rw) = verify_selinuxmnt(path) {
            return rw.then(|| path.to_owned());
        }
    }
    // `/proc/filesystems` を読めなければ、あるものとして探す
    let exists = std::fs::read("/proc/filesystems").map_or(true, |data| selinuxfs_listed(&data));
    if !exists {
        return None;
    }
    let mounts = std::fs::read("/proc/mounts").ok()?;
    let path = CString::new(selinuxfs_in_mounts(&mounts)?).ok()?;
    verify_selinuxmnt(&path).unwrap_or(false).then_some(path)
}

/// `/proc/filesystems` の内容に selinuxfs があるか (libselinux の `selinuxfs_exists`。行のどこかに
/// `selinuxfs` を含めばよい)。
#[cfg(any(target_os = "linux", test))]
fn selinuxfs_listed(data: &[u8]) -> bool {
    data.split(|&b| b == b'\n')
        .any(|line| line.windows(9).any(|w| w == b"selinuxfs"))
}

/// `/proc/mounts` の内容から、最初の selinuxfs のマウント先を探す (libselinux の
/// `init_selinuxmnt`)。
///
/// 各行の 1 つ目の空白の後から 2 つ目の空白の手前までがマウント先で、その後に `selinuxfs ` が続く
/// 行を探す。空白が 2 つ無い行に当たったら、libselinux と同じくそこで探すのをやめて `None`。
#[cfg(any(target_os = "linux", test))]
fn selinuxfs_in_mounts(data: &[u8]) -> Option<&[u8]> {
    for line in data.split_inclusive(|&b| b == b'\n') {
        let first = line.iter().position(|&b| b == b' ')?;
        let rest = &line[first + 1..];
        let second = rest.iter().position(|&b| b == b' ')?;
        if rest[second + 1..].starts_with(b"selinuxfs ") {
            return Some(&rest[..second]);
        }
    }
    None
}

/// selinuxfs の場所 (libselinux の `selinux_mnt`)。見つからないか読み取り専用なら `None`。
///
/// 最初の呼び出しで探し、結果を覚えておく (libselinux はライブラリの読み込み時に 1 回探す)。
/// Linux 以外では常に `None`。
pub fn selinux_mnt() -> Option<&'static CStr> {
    #[cfg(target_os = "linux")]
    {
        static MNT: std::sync::OnceLock<Option<std::ffi::CString>> = std::sync::OnceLock::new();
        MNT.get_or_init(find_selinux_mnt).as_deref()
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// SELinux が有効か (libselinux 3.5 の `is_selinux_enabled`)。
///
/// 読み書きできる selinuxfs があり ([`selinux_mnt`])、`/etc/selinux/config` があれば有効。結果は
/// 覚えておく。Linux 以外では常に偽 (GNU を libselinux 無しでビルドした場合と同じ)。
pub fn is_selinux_enabled() -> bool {
    #[cfg(target_os = "linux")]
    {
        static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ENABLED.get_or_init(|| {
            if selinux_mnt().is_none() {
                return false;
            }
            // SAFETY: 引数は NUL で終わる文字列。
            unsafe { libc::access(c"/etc/selinux/config".as_ptr(), libc::F_OK) == 0 }
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// `path` のファイルシステムが読み取り専用か (`statvfs` の `ST_RDONLY`)。調べられなければ `None`。
/// Linux 以外では常に `None`。
///
/// glibc では `statvfs64` を使う (32 ビットの `statvfs` は大きなファイルシステムで `EOVERFLOW` に
/// なるため。df と同じ)。
pub fn is_read_only(path: &CStr) -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        #[cfg(not(target_env = "gnu"))]
        use libc::{statvfs, statvfs as Statvfs};
        #[cfg(target_env = "gnu")]
        use libc::{statvfs64 as statvfs, statvfs64 as Statvfs};
        // SAFETY: statvfs は C の構造体で、すべて 0 のビット列は有効な値。
        let mut vfs: Statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: path は NUL で終わる文字列で、vfs は有効な書き込み先。
        if unsafe { statvfs(path.as_ptr(), &mut vfs) } != 0 {
            return None;
        }
        Some(vfs.f_flag & libc::ST_RDONLY != 0)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// テストで作った一時ファイル (Drop で削除する。assert が失敗しても残さない)。
    #[cfg(target_os = "linux")]
    struct TempFile(std::path::PathBuf);

    #[cfg(target_os = "linux")]
    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// 一時ファイルを新しく作る。同じ名前のもの (先に置かれたシンボリックリンクを含む) があれば
    /// 失敗し、リンク先を変えない (`O_CREAT | O_EXCL`)。
    #[cfg(target_os = "linux")]
    fn temp_file(name: &str) -> TempFile {
        let p = std::env::temp_dir().join(format!("fsh-selinux-{}-{name}", std::process::id()));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
            .unwrap();
        TempFile(p)
    }

    #[cfg(target_os = "linux")]
    fn cpath(p: &std::path::Path) -> std::ffi::CString {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap()
    }

    #[test]
    fn not_selinuxfs() {
        assert!(!is_selinuxfs(c"/"));
        assert!(!is_selinuxfs(c"/nonexistent-fsh-selinux"));
        assert_eq!(is_read_only(c"/nonexistent-fsh-selinux"), None);
        if cfg!(target_os = "linux") {
            assert!(is_read_only(c"/").is_some());
        }
    }

    #[test]
    fn filesystems_listing() {
        assert!(selinuxfs_listed(
            b"nodev\tsysfs\nnodev\tselinuxfs\n\text4\n"
        ));
        assert!(selinuxfs_listed(b"nodev\tselinuxfs"));
        assert!(!selinuxfs_listed(b"nodev\tsysfs\n\text4\nnodev\tselinux\n"));
        assert!(!selinuxfs_listed(b""));
    }

    #[test]
    fn mounts_parsing() {
        // ほかの FS の行は飛ばし、最初の selinuxfs のマウント先を返す
        let mounts = b"sysfs /sys sysfs rw,nosuid 0 0\n\
            proc /proc proc rw 0 0\n\
            selinuxfs /mnt/sel selinuxfs rw,relatime 0 0\n\
            selinuxfs /other selinuxfs rw 0 0\n";
        assert_eq!(selinuxfs_in_mounts(mounts), Some(&b"/mnt/sel"[..]));
        // 種類が selinuxfs で始まるだけの名前や、デバイス名だけが selinuxfs の行は違う
        let mounts = b"none /a selinuxfs2 rw 0 0\nselinuxfs /b tmpfs rw 0 0\n";
        assert_eq!(selinuxfs_in_mounts(mounts), None);
        // 最後の行に改行が無くてもよい
        assert_eq!(
            selinuxfs_in_mounts(b"x /sys/fs/selinux selinuxfs rw 0 0"),
            Some(&b"/sys/fs/selinux"[..])
        );
        // 空白が 2 つ無い行に当たったら、そこで探すのをやめる (libselinux と同じ)
        assert_eq!(
            selinuxfs_in_mounts(b"broken\nx /sel selinuxfs rw 0 0\n"),
            None
        );
        assert_eq!(
            selinuxfs_in_mounts(b"one-space only\nx /sel selinuxfs rw 0 0\n"),
            None
        );
        assert_eq!(selinuxfs_in_mounts(b""), None);
    }

    #[test]
    fn missing_and_unsupported() {
        let e = getfilecon_raw(c"/nonexistent-fsh-selinux", true).unwrap_err();
        if cfg!(target_os = "linux") {
            assert_eq!(e.raw_os_error(), Some(libc::ENOENT));
        } else {
            assert_eq!(e.raw_os_error(), Some(libc::ENOTSUP));
        }
    }

    /// 自作の一時ファイルに `security.selinux` を書いて読む (書けないファイルシステム・権限なら
    /// 飛ばす)。長い値は `ERANGE` から読み直し、NUL の手前までにし、空の値は `ENOTSUP`。
    #[cfg(target_os = "linux")]
    #[test]
    fn reads_xattr() {
        let tmp = temp_file("xattr");
        let c = cpath(&tmp.0);
        let set = |v: &[u8]| {
            // シンボリックリンクを辿らずに書く (作った後で差し替えられても、リンク先を変えない)
            // SAFETY: c・XATTR_NAME は NUL で終わる文字列で、v は v.len() バイト読める。
            let rc = unsafe {
                libc::lsetxattr(
                    c.as_ptr(),
                    XATTR_NAME.as_ptr(),
                    v.as_ptr().cast(),
                    v.len(),
                    0,
                )
            };
            rc == 0
        };
        if set(b"u:r:t:s0\0") {
            assert_eq!(getfilecon_raw(&c, true).unwrap(), b"u:r:t:s0");
            assert_eq!(getfilecon_raw(&c, false).unwrap(), b"u:r:t:s0");
            let long = vec![b'x'; 1000];
            if set(&long) {
                assert_eq!(getfilecon_raw(&c, true).unwrap(), long);
            }
            if set(b"") {
                let e = getfilecon_raw(&c, true).unwrap_err();
                assert_eq!(e.raw_os_error(), Some(libc::ENOTSUP));
            }
        } else {
            match getfilecon_raw(&c, true) {
                Ok(v) => assert!(!v.contains(&0)),
                Err(e) => assert!(e.raw_os_error().is_some()),
            }
        }
    }
}
