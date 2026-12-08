//! `-p` で親ディレクトリの名前を求める処理 (GNU の `strip_trailing_slashes` と
//! `remove_parents` の区切りの扱い)。
//!
//! 区切りとドライブの接頭辞は [`fsh_common::filename`] で扱う。Unix では区切りは `/` だけ。Windows では
//! `/` と `\` を区切りとし、`C:` のようなドライブの接頭辞の直後の区切り (`C:\`) は根として残す
//! (GNU の rmdir.c の `remove_parents` は Windows 向けのビルドでも `/` しか見ない。gnulib の
//! `strip_trailing_slashes` に合わせて `\` も区切りとする)。

use fsh_common::filename::{is_slash, prefix_len, strip_trailing_slashes_len};

/// 末尾の区切りを取り除く。ただし根 (`/`・`C:\`) は残す
/// (gnulib の `strip_trailing_slashes`。`a//` → `a`、`///` → `/`)。
pub fn strip_trailing_slashes(s: &[u8]) -> &[u8] {
    &s[..strip_trailing_slashes_len(s)]
}

/// `s` の親ディレクトリの名前の長さ (`s[..n]` が親)。区切りを含まなければ `None`。
///
/// GNU の `remove_parents` と同じく、最後の区切りとその直前に続く区切りを取り除く
/// (`a//b` → `a`)。先頭の区切りは根として残す (`/a` → `/`、`/` → `/`)。
pub fn parent_end(s: &[u8]) -> Option<usize> {
    let prefix = prefix_len(s);
    let mut i = prefix + s[prefix..].iter().rposition(|&b| is_slash(b))?;
    while i > prefix && is_slash(s[i]) {
        i -= 1;
    }
    Some(i + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parent(s: &str) -> Option<&str> {
        parent_end(s.as_bytes()).map(|n| &s[..n])
    }

    fn strip(s: &str) -> &str {
        std::str::from_utf8(strip_trailing_slashes(s.as_bytes())).unwrap()
    }

    #[test]
    fn strip_slashes() {
        assert_eq!(strip(""), "");
        assert_eq!(strip("a"), "a");
        assert_eq!(strip("a//"), "a");
        assert_eq!(strip("a/b/"), "a/b");
        assert_eq!(strip("/"), "/");
        assert_eq!(strip("///"), "/");
    }

    #[test]
    fn parents() {
        assert_eq!(parent("a"), None);
        assert_eq!(parent("a/b"), Some("a"));
        assert_eq!(parent("a//b"), Some("a"));
        assert_eq!(parent("a/b/c"), Some("a/b"));
        assert_eq!(parent("/a"), Some("/"));
        assert_eq!(parent("//a"), Some("/"));
        assert_eq!(parent("/"), Some("/"));
        assert_eq!(parent("./a"), Some("."));
    }

    #[cfg(windows)]
    #[test]
    fn windows_drive() {
        assert_eq!(strip("C:\\\\"), "C:\\");
        assert_eq!(parent("C:\\a"), Some("C:\\"));
        assert_eq!(parent("C:a\\b"), Some("C:a"));
        assert_eq!(parent("C:a"), None);
        assert_eq!(parent("a\\b/c"), Some("a\\b"));
    }
}
