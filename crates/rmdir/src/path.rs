//! `-p` で親ディレクトリの名前を求める処理 (GNU の `strip_trailing_slashes` と
//! `remove_parents` の区切りの扱い)。
//!
//! Unix では区切りは `/` だけ。Windows では `/` と `\` を区切りとし、`C:` のようなドライブの
//! 接頭辞の直後の区切り (`C:\`) は根として残す (GNU の rmdir.c は `/` しか見ない。近似)。

/// `b` がディレクトリの区切りか。
fn is_sep(b: u8) -> bool {
    b == b'/' || (cfg!(windows) && b == b'\\')
}

/// 名前の先頭の、区切りより前にある接頭辞 (Windows のドライブ名 `C:`) の長さ。
fn prefix_len(s: &[u8]) -> usize {
    if cfg!(windows) && s.len() >= 2 && s[1] == b':' && s[0].is_ascii_alphabetic() {
        2
    } else {
        0
    }
}

/// 末尾の区切りを取り除く。ただし根 (`/`・`C:\`) は残す
/// (gnulib の `strip_trailing_slashes`。`a//` → `a`、`///` → `/`)。
pub fn strip_trailing_slashes(s: &[u8]) -> &[u8] {
    let min = prefix_len(s) + 1;
    let mut len = s.len();
    while len > min && is_sep(s[len - 1]) {
        len -= 1;
    }
    &s[..len]
}

/// `s` の親ディレクトリの名前の長さ (`s[..n]` が親)。区切りを含まなければ `None`。
///
/// GNU の `remove_parents` と同じく、最後の区切りとその直前に続く区切りを取り除く
/// (`a//b` → `a`)。先頭の区切りは根として残す (`/a` → `/`、`/` → `/`)。
pub fn parent_end(s: &[u8]) -> Option<usize> {
    let prefix = prefix_len(s);
    let mut i = prefix + s[prefix..].iter().rposition(|&b| is_sep(b))?;
    while i > prefix && is_sep(s[i]) {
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
