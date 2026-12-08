//! ファイル名の操作 (gnulib の `basename-lgpl.c`・`dirname-lgpl.c`・`filenamecat-lgpl.c` と
//! coreutils の `dot_or_dotdot` の移植)。
//!
//! 名前はバイト列で扱う。Windows では gnulib と同じく `\` も区切りとし、ドライブの接頭辞 (`C:`) を
//! 飛ばす (`FILE_SYSTEM_PREFIX_LEN`。ドライブの接頭辞の後は相対名になりうる:
//! `FILE_SYSTEM_DRIVE_PREFIX_CAN_BE_RELATIVE`)。`//` を特別なルートとして扱う
//! (`DOUBLE_SLASH_IS_DISTINCT_ROOT`) 環境は対象にしていない。

use std::borrow::Cow;

/// 名前の区切りか (gnulib の `ISSLASH`。Windows では `/` と `\`)。
#[inline]
pub const fn is_slash(c: u8) -> bool {
    c == b'/' || (cfg!(windows) && c == b'\\')
}

/// ドライブの接頭辞 (`C:`) の長さ (gnulib の `FILE_SYSTEM_PREFIX_LEN`。Windows 以外では常に 0)。
#[inline]
pub fn prefix_len(name: &[u8]) -> usize {
    if cfg!(windows) && name.len() >= 2 && name[1] == b':' && name[0].is_ascii_alphabetic() {
        2
    } else {
        0
    }
}

/// gnulib の `IS_ABSOLUTE_FILE_NAME`: カレントディレクトリに依らない名前か。
///
/// Windows ではドライブの接頭辞の後が区切りで始まるもの (`C:\x`・`\x`)。`C:x` はドライブごとの
/// カレントディレクトリからの相対名なので、絶対名ではない (gnulib の
/// `FILE_SYSTEM_DRIVE_PREFIX_CAN_BE_RELATIVE`)。
#[inline]
pub fn is_absolute(name: &[u8]) -> bool {
    name.get(prefix_len(name)).copied().is_some_and(is_slash)
}

/// Windows の名前の、ルートとして扱う接頭辞の長さ (途中のディレクトリとして作らない部分)。
///
/// gnulib の `FILE_SYSTEM_PREFIX_LEN` ([`prefix_len`]) はドライブ名 (`C:`) だけを飛ばすが、ここでは
/// UNC の `\\server\share` と、デバイスパスの `\\?\C:`・`\\.\C:`・`\\?\UNC\server\share`
/// (共有名・ドライブ名まで) も飛ばす (これらを `mkdir` しても必ず失敗するため。mkdir・install の
/// `-p`・`-D` で使う)。要素の間の区切りが重なる形 (`\\srv\\share`) はまとめて飛ばし、3 つ目も
/// 区切りの形 (`\\\s`) は UNC とみなさない。区切りは `/` と `\` の両方 (gnulib の Windows の
/// `ISSLASH`)。どのプラットフォームでも Windows の規則で計算する (呼び出し側は Windows でだけ使う)。
pub fn windows_root_prefix_len(file: &[u8]) -> usize {
    let slash = |b: u8| b == b'/' || b == b'\\';
    if file.len() >= 2 && file[0].is_ascii_alphabetic() && file[1] == b':' {
        return 2;
    }
    if !(file.len() > 2 && slash(file[0]) && slash(file[1]) && !slash(file[2])) {
        return 0;
    }
    let mut i = 2;
    let skip_component = |i: &mut usize| {
        while *i < file.len() && !slash(file[*i]) {
            *i += 1;
        }
    };
    let skip_slashes = |i: &mut usize| {
        while *i < file.len() && slash(file[*i]) {
            *i += 1;
        }
    };
    skip_component(&mut i);
    // 先頭の要素の後ろに飛ばす要素の数
    let rest = if matches!(&file[2..i], b"?" | b".") {
        // デバイスパス: `\\?\UNC\server\share` なら UNC の後ろの 2 つ、それ以外 (`\\?\C:`) は
        // 次の要素 (ドライブ名・デバイス名) だけ
        skip_slashes(&mut i);
        let start = i;
        skip_component(&mut i);
        if file[start..i].eq_ignore_ascii_case(b"UNC") {
            2
        } else {
            0
        }
    } else {
        // `\\server\share`: server の後ろの share
        1
    };
    for _ in 0..rest {
        skip_slashes(&mut i);
        skip_component(&mut i);
    }
    i
}

/// gnulib の `last_component` の位置: ドライブの接頭辞と先頭の区切りを飛ばした後の、最後の要素の
/// 先頭 (末尾の区切りは要素に含める)。要素が無ければ `name.len()`。
pub fn last_component_offset(name: &[u8]) -> usize {
    let prefix = prefix_len(name);
    let mut base = name[prefix..]
        .iter()
        .position(|&c| !is_slash(c))
        .map_or(name.len(), |i| prefix + i);
    let mut last_was_slash = false;
    for (i, &c) in name.iter().enumerate().skip(base) {
        if is_slash(c) {
            last_was_slash = true;
        } else if last_was_slash {
            base = i;
            last_was_slash = false;
        }
    }
    base
}

/// gnulib の `last_component` (最後の要素。末尾の区切りを含む)。
pub fn last_component(name: &[u8]) -> &[u8] {
    &name[last_component_offset(name)..]
}

/// gnulib の `base_len`: 末尾の区切りを除いた長さ (ただし 1 文字は残す。Windows の `C:\` は
/// 接頭辞と区切りを残す)。
pub fn base_len(name: &[u8]) -> usize {
    let prefix = prefix_len(name);
    let mut len = name.len();
    while len > 1 && is_slash(name[len - 1]) {
        len -= 1;
    }
    if cfg!(windows)
        && prefix != 0
        && len == prefix
        && name.get(prefix).copied().is_some_and(is_slash)
    {
        return prefix + 1;
    }
    len
}

/// gnulib の `dir_len`: 最後の要素と、その前の余分な区切りを除いた長さ (先頭のルートの区切りと
/// ドライブの接頭辞は残す)。
pub fn dir_len(file: &[u8]) -> usize {
    let prefix = prefix_len(file);
    let keep = prefix
        + if prefix != 0 {
            usize::from(file.get(prefix).copied().is_some_and(is_slash))
        } else {
            usize::from(file.first().copied().is_some_and(is_slash))
        };
    let mut len = last_component_offset(file);
    while keep < len && is_slash(file[len - 1]) {
        len -= 1;
    }
    len
}

/// gnulib の `mdir_name` (`dir_name`): 親ディレクトリの名前。[`dir_len`] までで、何も残らなければ
/// `.` (Windows の `C:x` は `C:.`)。
pub fn dir_name(file: &[u8]) -> Cow<'_, [u8]> {
    let len = dir_len(file);
    let append_dot = len == 0
        || (cfg!(windows)
            && len == prefix_len(file)
            && file.get(2).copied().is_some_and(|c| !is_slash(c)));
    if !append_dot {
        Cow::Borrowed(&file[..len])
    } else if len == 0 {
        Cow::Borrowed(b".")
    } else {
        let mut d = file[..len].to_vec();
        d.push(b'.');
        Cow::Owned(d)
    }
}

/// gnulib の `file_name_concat (dir, base, &base_in_result)` を `out` に作る (`out` は先に空にする)。
/// 結果の中の `base` の位置を返す。
///
/// `dir` の末尾の区切り (ルート以外) は除き、必要なら `/` を挟む。`dir` がルート (最後の要素が空)
/// で `base` が区切りで始まるなら `.` を挟む (`/` と `/foo` から `/./foo`)。
pub fn file_name_concat_into(dir: &[u8], base: &[u8], out: &mut Vec<u8>) -> usize {
    let dirbase = last_component_offset(dir);
    let dirbaselen = base_len(&dir[dirbase..]);
    let dirlen = dirbase + dirbaselen;
    let base_slash = base.first().copied().is_some_and(is_slash);
    let sep: &[u8] = if dirbaselen != 0 {
        if !is_slash(dir[dirlen - 1]) && !base_slash {
            b"/"
        } else {
            b""
        }
    } else if base_slash {
        b"."
    } else {
        b""
    };
    out.clear();
    out.reserve(dirlen + sep.len() + base.len());
    out.extend_from_slice(&dir[..dirlen]);
    out.extend_from_slice(sep);
    let pos = out.len();
    out.extend_from_slice(base);
    pos
}

/// gnulib の `file_name_concat (dir, base, NULL)`。
pub fn file_name_concat(dir: &[u8], base: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    file_name_concat_into(dir, base, &mut out);
    out
}

/// coreutils の `dot_or_dotdot`: `.`・`..` (の後に区切りが続くものを含む) か。
pub fn dot_or_dotdot(name: &[u8]) -> bool {
    if name.first() != Some(&b'.') {
        return false;
    }
    let sep = name.get(1 + usize::from(name.get(1) == Some(&b'.')));
    sep.is_none_or(|&b| is_slash(b))
}

/// coreutils の `strip_trailing_slashes` が残す長さ (最後の要素の末尾の区切りを除く。
/// gnulib と同じく、最後の要素が空 (ルート) なら名前を変えない)。
pub fn strip_trailing_slashes_len(name: &[u8]) -> usize {
    let base = last_component_offset(name);
    if base == name.len() {
        // 最後の要素が無い (`/` など): gnulib は `base_len (base)` が 0 なので base を `name` にして
        // `base_len (name)` まで残す
        return base_len(name);
    }
    base + base_len(&name[base..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_names() {
        assert!(is_absolute(b"/a"));
        assert!(is_absolute(b"/"));
        assert!(!is_absolute(b"a/b"));
        assert!(!is_absolute(b""));
        assert_eq!(is_absolute(b"\\a"), cfg!(windows));
        assert_eq!(is_absolute(b"C:\\a"), cfg!(windows));
        assert_eq!(is_absolute(b"C:/a"), cfg!(windows));
        // ドライブごとのカレントディレクトリからの相対名
        assert!(!is_absolute(b"C:a"));
        assert!(!is_absolute(b"C:"));
    }

    #[test]
    fn windows_root_prefix() {
        let f = windows_root_prefix_len;
        assert_eq!(f(b"C:\\a"), 2);
        assert_eq!(f(b"a\\b"), 0);
        assert_eq!(f(b"\\a"), 0);
        assert_eq!(f(b"\\\\server\\share\\a\\b"), 14);
        assert_eq!(f(b"//server/share"), 14);
        assert_eq!(f(b"\\\\srv\\share\\x"), 11);
        // 要素の間の区切りが重なる形
        assert_eq!(f(b"\\\\srv\\\\share\\x"), 12);
        // 3 つ目も区切りなら UNC ではない
        assert_eq!(f(b"\\\\\\s\\x"), 0);
        assert_eq!(f(b"\\\\?\\C:\\a"), 6);
        assert_eq!(f(b"\\\\.\\C:\\a"), 6);
        assert_eq!(f(b"\\\\?\\UNC\\srv\\sh\\a"), 14);
        assert_eq!(f(b"\\\\?\\unc\\srv\\sh"), 14);
        assert_eq!(f(b"//?/UNC/srv/sh/a/b"), 14);
        // UNC で始まる別の名前は共有名を飛ばさない
        assert_eq!(f(b"\\\\?\\UNCX\\a\\b"), 8);
        assert_eq!(f(b"\\\\?"), 3);
        assert_eq!(f(b"\\\\?\\"), 4);
        assert_eq!(f(b"\\\\?\\UNC"), 7);
        assert_eq!(f(b"\\\\?\\UNC\\srv"), 11);
        assert_eq!(f(b"\\\\.\\UNC\\s\\sh\\x"), 12);
    }

    #[test]
    fn last_component_like_gnulib() {
        assert_eq!(last_component(b"a/b"), b"b");
        assert_eq!(last_component(b"a/b/"), b"b/");
        assert_eq!(last_component(b"/"), b"");
        assert_eq!(last_component(b"//a//"), b"a//");
        assert_eq!(last_component(b"."), b".");
        assert_eq!(last_component(b""), b"");
        assert_eq!(last_component_offset(b"d/f"), 2);
        assert_eq!(last_component_offset(b"x/y/z"), 4);
        assert_eq!(last_component_offset(b"/a"), 1);
        assert_eq!(last_component_offset(b"a/b/"), 2);
        assert_eq!(last_component_offset(b"///"), 3);
    }

    #[test]
    fn dir_len_like_gnulib() {
        assert_eq!(dir_len(b"a"), 0);
        assert_eq!(dir_len(b"x/y/z"), 3);
        assert_eq!(dir_len(b"x//y"), 1);
        assert_eq!(dir_len(b"/a"), 1);
        assert_eq!(dir_len(b"//a"), 1);
        assert_eq!(dir_len(b"/"), 1);
        assert_eq!(dir_len(b"a/b//"), 1);
        assert_eq!(dir_len(b""), 0);
        // Windows のドライブ名と `\`
        let w = |unix: usize, windows: usize| if cfg!(windows) { windows } else { unix };
        assert_eq!(dir_len(b"C:\\a\\b"), w(0, 4));
        assert_eq!(dir_len(b"C:\\a"), w(0, 3));
        assert_eq!(dir_len(b"C:a"), w(0, 2));
        assert_eq!(dir_len(b"a\\b"), w(0, 1));
    }

    #[test]
    fn base_len_like_gnulib() {
        assert_eq!(base_len(b"a//"), 1);
        assert_eq!(base_len(b"/"), 1);
        assert_eq!(base_len(b"//"), 1);
        assert_eq!(base_len(b""), 0);
        assert_eq!(base_len(b"ab"), 2);
    }

    #[test]
    fn dir_name_like_gnulib() {
        assert_eq!(&*dir_name(b"a/b"), b"a");
        assert_eq!(&*dir_name(b"a//b//"), b"a");
        assert_eq!(&*dir_name(b"b"), b".");
        assert_eq!(&*dir_name(b""), b".");
        assert_eq!(&*dir_name(b"/"), b"/");
        assert_eq!(&*dir_name(b"//b"), b"/");
        assert_eq!(&*dir_name(b"/a/b"), b"/a");
    }

    #[test]
    fn concat_like_gnulib() {
        assert_eq!(file_name_concat(b"a", b".."), b"a/..");
        assert_eq!(file_name_concat(b"a/", b".."), b"a/..");
        assert_eq!(file_name_concat(b"x/a", b".."), b"x/a/..");
        assert_eq!(file_name_concat(b"/", b".."), b"/..");
        assert_eq!(file_name_concat(b"//", b".."), b"//..");
        assert_eq!(file_name_concat(b"/a", b".."), b"/a/..");
        assert_eq!(file_name_concat(b"/", b"/foo"), b"/./foo");
        assert_eq!(file_name_concat(b"d", b"/foo"), b"d/foo");
        assert_eq!(file_name_concat(b"", b"f"), b"f");
        let mut out = b"junk".to_vec();
        assert_eq!(file_name_concat_into(b"dir//", b"f", &mut out), 4);
        assert_eq!(out, b"dir/f");
    }

    #[test]
    fn dot_or_dotdot_like_coreutils() {
        for yes in [&b"."[..], b"..", b"./", b"../", b".//"] {
            assert!(dot_or_dotdot(yes), "{yes:?}");
        }
        for no in [&b""[..], b".a", b"..a", b"...", b"a", b"/"] {
            assert!(!dot_or_dotdot(no), "{no:?}");
        }
    }

    #[test]
    fn strip_trailing_slashes() {
        assert_eq!(strip_trailing_slashes_len(b"a/b//"), 3);
        assert_eq!(strip_trailing_slashes_len(b"a"), 1);
        assert_eq!(strip_trailing_slashes_len(b"///"), 1);
        assert_eq!(strip_trailing_slashes_len(b""), 0);
    }

    /// Windows では `\` も区切りで、ドライブの接頭辞 (`C:`) を飛ばす。
    #[cfg(windows)]
    #[test]
    fn windows_separators_and_drive_prefix() {
        assert_eq!(last_component(b"a\\b"), b"b");
        assert_eq!(last_component(b"a\\b\\"), b"b\\");
        assert_eq!(last_component(b"C:.."), b"..");
        assert_eq!(last_component(b"C:\\"), b"");
        assert_eq!(last_component(b"C:x"), b"x");
        assert_eq!(base_len(b"C:\\"), 3);
        assert_eq!(&*dir_name(b"C:x"), b"C:.");
        assert_eq!(&*dir_name(b"C:\\x"), b"C:\\");
        assert_eq!(&*dir_name(b"C:\\a\\x"), b"C:\\a");
        assert_eq!(&*dir_name(b"a\\x"), b"a");
        assert!(dot_or_dotdot(b"..\\"));
        // 足す区切りは常に `/`
        assert_eq!(file_name_concat(b"a\\", b".."), b"a/..");
        assert_eq!(file_name_concat(b"x\\a\\\\", b".."), b"x\\a/..");
        assert_eq!(file_name_concat(b"x\\a", b".."), b"x\\a/..");
    }
}
