//! GNU coreutils 9.4 の `src/relpath.c` と、realpath.c の `path_prefix` の移植。
//!
//! どちらも正規化済みの (`/` で始まり、`.`・`..`・連続する `/` を含まない) パスを受け取る。

/// `prefix` が `path` 自身か、その祖先のディレクトリか (realpath.c の `path_prefix`)。
///
/// `/` は `//` 以外のすべての祖先、`//` は `//` で始まるすべての祖先 (`//` は別の根として
/// 扱う環境でだけ正規化後に残る)。
pub fn path_prefix(prefix: &[u8], path: &[u8]) -> bool {
    // 先頭はどちらも '/'
    // Windows のドライブ・UNC の根 (`C:/`・`//srv/`) は `/` で終わる。その下のパスはすべて配下
    // (GNU の path_prefix は `/` で始まるパスしか想定しておらず、Windows では配下と判定しない)
    #[cfg(windows)]
    if prefix.len() > 1 && prefix.last() == Some(&b'/') {
        return path.starts_with(prefix);
    }
    let prefix = prefix.get(1..).unwrap_or_default();
    let path = path.get(1..).unwrap_or_default();
    match prefix {
        [] => return path.first() != Some(&b'/'),
        [b'/'] => return path.first() == Some(&b'/'),
        _ => {}
    }
    path.starts_with(prefix) && matches!(path.get(prefix.len()), None | Some(&b'/'))
}

/// `path1` と `path2` の共通の先頭部分 (要素の単位) の長さ (relpath.c の `path_common_prefix`)。
/// 一致しなければ 0。
fn path_common_prefix(path1: &[u8], path2: &[u8]) -> usize {
    // 先頭はどちらも '/'。`//` は別の根なので、片方だけが `//` で始まるなら一致しない
    if (path1.get(1) == Some(&b'/')) != (path2.get(1) == Some(&b'/')) {
        return 0;
    }
    let mut ret = 0;
    let mut i = 0;
    while i < path1.len() && i < path2.len() && path1[i] == path2[i] {
        if path1[i] == b'/' {
            ret = i + 1;
        }
        i += 1;
    }
    let (c1, c2) = (path1.get(i), path2.get(i));
    if (c1.is_none() && c2.is_none())
        || (c1.is_none() && c2 == Some(&b'/'))
        || (c2.is_none() && c1 == Some(&b'/'))
    {
        ret = i;
    }
    ret
}

/// `can_fname` を `can_reldir` からの相対パスにして `out` に追加する (relpath.c の `relpath`)。
///
/// 共通の先頭部分が無ければ何も追加せずに `false` を返す。
pub fn relpath(can_fname: &[u8], can_reldir: &[u8], out: &mut Vec<u8>) -> bool {
    let common = path_common_prefix(can_reldir, can_fname);
    if common == 0 {
        return false;
    }
    let mut relto_suffix = &can_reldir[common..];
    let mut fname_suffix = &can_fname[common..];
    if relto_suffix.first() == Some(&b'/') {
        relto_suffix = &relto_suffix[1..];
    }
    if fname_suffix.first() == Some(&b'/') {
        fname_suffix = &fname_suffix[1..];
    }
    if relto_suffix.is_empty() {
        out.extend_from_slice(if fname_suffix.is_empty() {
            b"."
        } else {
            fname_suffix
        });
    } else {
        // 残りの要素を `..` に置き換えて共通のディレクトリまで上がり、fname の残りを続ける
        out.extend_from_slice(b"..");
        for _ in relto_suffix.iter().filter(|&&c| c == b'/') {
            out.extend_from_slice(b"/..");
        }
        if !fname_suffix.is_empty() {
            out.push(b'/');
            out.extend_from_slice(fname_suffix);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(fname: &str, dir: &str) -> Option<String> {
        let mut out = Vec::new();
        relpath(fname.as_bytes(), dir.as_bytes(), &mut out).then(|| String::from_utf8(out).unwrap())
    }

    #[test]
    fn relative_paths() {
        let cases = [
            ("/a/b", "/a/b", "."),
            ("/a/b/c", "/a/b", "c"),
            ("/a/b", "/a/b/c", ".."),
            ("/a/b", "/a/c/d", "../../b"),
            ("/a/bc", "/a/b", "../bc"),
            ("/a/b", "/a/bc", "../b"),
            ("/", "/", "."),
            ("/a", "/", "a"),
            ("/", "/a/b", "../.."),
            ("/x/y", "/a/b", "../../x/y"),
        ];
        for (fname, dir, want) in cases {
            assert_eq!(rel(fname, dir).as_deref(), Some(want), "{fname} {dir}");
        }
        assert_eq!(rel("//a", "/a"), None);
        assert_eq!(rel("//a/b", "//a"), Some("b".to_owned()));
    }

    #[test]
    fn prefixes() {
        assert!(path_prefix(b"/", b"/"));
        assert!(path_prefix(b"/", b"/a"));
        assert!(!path_prefix(b"/", b"//a"));
        assert!(path_prefix(b"//", b"//a"));
        assert!(!path_prefix(b"//", b"/a"));
        assert!(path_prefix(b"/a", b"/a"));
        assert!(path_prefix(b"/a", b"/a/b"));
        assert!(!path_prefix(b"/a", b"/ab"));
        assert!(!path_prefix(b"/a/b", b"/a"));
    }
}
