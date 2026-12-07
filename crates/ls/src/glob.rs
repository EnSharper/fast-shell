//! `--hide`・`--ignore`・`-B` と、`TERM` の照合に使う `fnmatch`。
//!
//! - glibc の Linux では GNU の ls と同じく glibc の `fnmatch` を呼ぶ (ロケールの照合順序・
//!   文字の種類・等価クラスも GNU と同じになる)。
//! - それ以外 (macOS・Windows 等) では glibc 2.39 の `fnmatch` の移植 ([`fsh_common::fnmatch`]。
//!   照合順序・文字の種類は C・C.UTF-8 のロケールのもの) を使う。GNU の ls は glibc 以外では
//!   gnulib の `fnmatch` (glibc と同じ実装) を使うので、OS の `fnmatch` より GNU に近い。

#[cfg(all(target_os = "linux", target_env = "gnu"))]
use std::ffi::CString;

/// 前もって用意した `fnmatch` のパターン。
#[derive(Debug)]
pub struct Glob {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    pattern: Option<CString>,
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    flags: libc::c_int,
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    pattern: fsh_common::fnmatch::Pattern,
}

impl Glob {
    /// `fnmatch (pattern, NAME, period ? FNM_PERIOD : 0)` のパターン。`utf8` はロケールが UTF-8 か、
    /// `posix` は `POSIXLY_CORRECT` が設定されているか (glibc の `fnmatch` を呼ぶ場合は glibc が
    /// ロケールと環境変数から決めるので使わない)。
    #[cfg_attr(
        all(target_os = "linux", target_env = "gnu"),
        expect(unused_variables, reason = "glibc がロケールと環境変数から決める")
    )]
    pub fn new(pattern: &[u8], period: bool, utf8: bool, posix: bool) -> Self {
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        {
            Glob {
                pattern: CString::new(pattern).ok(),
                flags: if period { libc::FNM_PERIOD } else { 0 },
            }
        }
        #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
        {
            use fsh_common::fnmatch::{Pattern, FNM_PERIOD};
            let flags = if period { FNM_PERIOD } else { 0 };
            Glob {
                pattern: Pattern::new(pattern, flags, utf8, posix),
            }
        }
    }

    /// `fnmatch (pattern, name, flags) == 0`。
    pub fn matches(&self, name: &[u8]) -> bool {
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        {
            let (Some(p), Ok(n)) = (&self.pattern, CString::new(name)) else {
                return false;
            };
            // SAFETY: p・n は NUL で終わる有効な文字列。
            unsafe { libc::fnmatch(p.as_ptr(), n.as_ptr(), self.flags) == 0 }
        }
        #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
        {
            self.pattern.matches(name)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(p: &[u8], s: &[u8], period: bool) -> bool {
        Glob::new(p, period, false, false).matches(s)
    }

    #[test]
    fn globbing() {
        assert!(m(b"*.txt", b"a.txt", true));
        assert!(!m(b"*.txt", b".a.txt", true));
        assert!(m(b"*.txt", b".a.txt", false));
        assert!(m(b".*~", b".a~", true));
        assert!(m(b"[a-c]?", b"bx", false));
        assert!(!m(b"[!a-c]?", b"bx", false));
        assert!(m(b"con[0-9]*x[0-9]*", b"con80x25", false));
        assert!(m(b"\\*", b"*", false));
        assert!(m(b"a*b*c", b"axxbyyc", false));
        assert!(!m(b"a*b*c", b"axxbyy", false));
        assert!(m(b"*", b"", false));
        let long = vec![b'a'; 200];
        let mut pat = b"*a".repeat(30);
        pat.push(b'b');
        assert!(!m(&pat, &long, false));
    }
}
