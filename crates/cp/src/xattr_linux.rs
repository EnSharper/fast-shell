//! 拡張属性と ACL のコピー (Linux。libattr の `attr_copy_fd`・`attr_copy_file` と、gnulib の
//! `qcopy_acl`・`qset_acl` の xattr を使う版に当たる)。
//!
//! どの属性をコピーするかは libattr と同じく `/etc/xattr.conf` の指定に従う (`permissions` の
//! 属性は ACL として扱い、`skip` の属性はコピーしない)。ファイルが無ければ libattr の既定の
//! 一覧を使う。

use std::ffi::{c_char, c_int, CStr, CString};
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::sync::OnceLock;

use crate::sys;

/// `/etc/xattr.conf` の動作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Permissions,
    Skip,
}

/// libattr の既定の一覧 (`/etc/xattr.conf` が無い場合)。
const DEFAULT_CONF: &str = "\
system.nfs4_acl permissions
system.nfs4acl permissions
system.posix_acl_access permissions
system.posix_acl_default permissions
trusted.SGI_ACL_DEFAULT skip
trusted.SGI_ACL_FILE skip
trusted.SGI_CAP_FILE skip
trusted.SGI_DMI_* skip
trusted.SGI_MAC_FILE skip
xfsroot.* skip
user.Beagle.* skip
security.evm skip
afs.* skip
";

fn parse_conf(text: &[u8]) -> Vec<(Vec<u8>, Action)> {
    let mut v = Vec::new();
    for line in text.split(|&b| b == b'\n') {
        let line = match line.iter().position(|&b| b == b'#') {
            Some(i) => &line[..i],
            None => line,
        };
        let mut words = line
            .split(|b| b.is_ascii_whitespace())
            .filter(|w| !w.is_empty());
        let (Some(pat), Some(action)) = (words.next(), words.next()) else {
            continue;
        };
        let action = match action {
            b"permissions" => Action::Permissions,
            b"skip" => Action::Skip,
            _ => continue,
        };
        v.push((pat.to_vec(), action));
    }
    v
}

fn conf() -> &'static [(Vec<u8>, Action)] {
    static CONF: OnceLock<Vec<(Vec<u8>, Action)>> = OnceLock::new();
    CONF.get_or_init(|| match std::fs::read("/etc/xattr.conf") {
        Ok(t) => parse_conf(&t),
        Err(_) => parse_conf(DEFAULT_CONF.as_bytes()),
    })
}

/// `fnmatch (pattern, name, 0)` (`*`・`?` だけを扱う)。
fn fnmatch(pat: &[u8], name: &[u8]) -> bool {
    match pat.split_first() {
        None => name.is_empty(),
        Some((b'*', rest)) => (0..=name.len()).any(|i| fnmatch(rest, &name[i..])),
        Some((b'?', rest)) => !name.is_empty() && fnmatch(rest, &name[1..]),
        Some((c, rest)) => name.first() == Some(c) && fnmatch(rest, &name[1..]),
    }
}

/// libattr の `attr_copy_action`。
fn action(name: &[u8]) -> Option<Action> {
    conf()
        .iter()
        .find(|(p, _)| fnmatch(p, name))
        .map(|&(_, a)| a)
}

/// 属性のコピーの対象。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    /// ACL と `skip` 以外 (libattr の `attr_copy_check_permissions`。cp の `--preserve=xattr`)。
    NonPermissions,
    /// ACL だけ (gnulib の `is_attr_permissions`)。
    Permissions,
}

impl Filter {
    fn wants(self, name: &[u8]) -> bool {
        match self {
            Filter::NonPermissions => action(name).is_none(),
            Filter::Permissions => action(name) == Some(Action::Permissions),
        }
    }
}

/// 属性を操作する相手 (開いた記述子か、シンボリックリンクを辿らない名前)。
#[derive(Clone, Copy)]
pub enum Target<'a> {
    Fd(&'a File),
    Name(&'a CStr),
}

impl Target<'_> {
    fn list(self, buf: &mut [u8]) -> isize {
        let (p, n) = (buf.as_mut_ptr().cast::<c_char>(), buf.len());
        // SAFETY: buf は n バイトの書き込み可能な領域 (n が 0 なら大きさを問い合わせるだけ)。
        unsafe {
            match self {
                Target::Fd(f) => libc::flistxattr(f.as_raw_fd(), p, n),
                Target::Name(c) => libc::llistxattr(c.as_ptr(), p, n),
            }
        }
    }

    fn get(self, name: &CStr, buf: &mut [u8]) -> isize {
        let (p, n) = (buf.as_mut_ptr().cast(), buf.len());
        // SAFETY: name は NUL で終わる文字列、buf は n バイトの書き込み可能な領域。
        unsafe {
            match self {
                Target::Fd(f) => libc::fgetxattr(f.as_raw_fd(), name.as_ptr(), p, n),
                Target::Name(c) => libc::lgetxattr(c.as_ptr(), name.as_ptr(), p, n),
            }
        }
    }

    fn set(self, name: &CStr, value: &[u8]) -> c_int {
        let (p, n) = (value.as_ptr().cast(), value.len());
        // SAFETY: name は NUL で終わる文字列、value は n バイトの読み込み可能な領域。
        unsafe {
            match self {
                Target::Fd(f) => libc::fsetxattr(f.as_raw_fd(), name.as_ptr(), p, n, 0),
                Target::Name(c) => libc::lsetxattr(c.as_ptr(), name.as_ptr(), p, n, 0),
            }
        }
    }

    fn remove(self, name: &CStr) -> c_int {
        // SAFETY: name は NUL で終わる文字列。
        unsafe {
            match self {
                Target::Fd(f) => libc::fremovexattr(f.as_raw_fd(), name.as_ptr()),
                Target::Name(c) => libc::lremovexattr(c.as_ptr(), name.as_ptr()),
            }
        }
    }
}

pub use crate::copy::AttrError;

fn list(t: Target<'_>) -> io::Result<Vec<u8>> {
    loop {
        let size = t.list(&mut []);
        if size < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0u8; size as usize];
        let n = t.list(&mut buf);
        if n < 0 {
            let e = io::Error::last_os_error();
            // 問い合わせの後に増えた
            if sys::errno(&e) == libc::ERANGE {
                continue;
            }
            return Err(e);
        }
        buf.truncate(n as usize);
        return Ok(buf);
    }
}

fn get(t: Target<'_>, name: &CStr) -> io::Result<Vec<u8>> {
    loop {
        let size = t.get(name, &mut []);
        if size < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0u8; size as usize];
        let n = t.get(name, &mut buf);
        if n < 0 {
            let e = io::Error::last_os_error();
            if sys::errno(&e) == libc::ERANGE {
                continue;
            }
            return Err(e);
        }
        buf.truncate(n as usize);
        return Ok(buf);
    }
}

/// libattr の `attr_copy_fd`・`attr_copy_file`: `src` の属性のうち `filter` に合うものを `dst` に
/// 設定する。エラーはそのたびに `report` に渡し、1 つでもあれば偽を返す (続けられるエラーでは
/// 続ける)。
pub fn copy(
    src: Target<'_>,
    dst: Target<'_>,
    filter: Filter,
    report: &mut dyn FnMut(AttrError),
) -> bool {
    let names = match list(src) {
        Ok(n) => n,
        Err(e) => {
            let code = sys::errno(&e);
            if code != libc::ENOSYS && code != libc::ENOTSUP {
                report(AttrError::List(e));
                return false;
            }
            return true;
        }
    };
    let mut ok = true;
    let mut setxattr_enotsup = 0;
    for name in names.split(|&b| b == 0) {
        if name.is_empty() || !filter.wants(name) {
            continue;
        }
        let Ok(cname) = CString::new(name) else {
            continue;
        };
        let value = match get(src, &cname) {
            Ok(v) => v,
            Err(e) => {
                report(AttrError::Get(name.to_vec(), e));
                ok = false;
                continue;
            }
        };
        if dst.set(&cname, &value) != 0 {
            let e = io::Error::last_os_error();
            let code = sys::errno(&e);
            if code == libc::ENOTSUP {
                setxattr_enotsup += 1;
            } else if code == libc::ENOSYS {
                report(AttrError::SetAll(e));
                ok = false;
                break;
            } else {
                report(AttrError::Set(name.to_vec(), e));
                ok = false;
            }
        }
    }
    if setxattr_enotsup != 0 {
        report(AttrError::SetAll(sys::from_errno(libc::ENOTSUP)));
        ok = false;
    }
    ok
}

/// gnulib の `qset_acl` の ACL の部分: 拡張された ACL を外す (モードだけの ACL にする)。
/// ACL に対応していなければ何もしない。
pub fn remove_access_acl(t: Target<'_>) -> io::Result<()> {
    let name = c"system.posix_acl_access";
    if t.remove(name) == 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    let code = sys::errno(&e);
    if code == libc::ENODATA || code == libc::ENOTSUP || code == libc::ENOSYS {
        Ok(())
    } else {
        Err(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching() {
        assert!(fnmatch(b"xfsroot.*", b"xfsroot.a"));
        assert!(!fnmatch(b"xfsroot.*", b"xfsroot"));
        assert!(fnmatch(b"a?c", b"abc"));
        let c = parse_conf(DEFAULT_CONF.as_bytes());
        assert_eq!(c.len(), 13);
        assert!(Filter::Permissions.wants(b"system.posix_acl_access"));
        assert!(!Filter::NonPermissions.wants(b"system.posix_acl_access"));
        assert!(Filter::NonPermissions.wants(b"user.foo"));
    }
}
