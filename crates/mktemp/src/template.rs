//! TEMPLATE の検査と、作る名前の雛形の組み立て (GNU mktemp.c の `main` の前半)。
//!
//! 検査の順序とメッセージは GNU と同じ:
//!
//! 1. `--suffix` があるのに TEMPLATE が `X` で終わらない (`with --suffix, template ... must end in X`)。
//! 2. 接尾辞 (`--suffix` の値、無ければ TEMPLATE の最後の `X` より後ろ) が区切りを含む
//!    (`invalid suffix ..., contains directory separator`。gnulib の `last_component` で判定する)。
//! 3. 接尾辞の直前の連続する `X` が 3 個未満 (`too few X's in template ...`)。
//! 4. `-t` では TEMPLATE が区切りを含む、`-p`・`--tmpdir` では TEMPLATE が絶対パス。

use std::ffi::OsStr;

use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;

use crate::args::Options;

/// 作る名前の雛形。末尾の `suffix_len` バイトの直前の `x_len` バイトを乱数の文字に置き換える。
#[derive(Debug, PartialEq, Eq)]
pub struct Template {
    /// ディレクトリを含めた雛形 (エラーメッセージにもこのまま使う)。
    pub name: Vec<u8>,
    pub x_len: usize,
    pub suffix_len: usize,
}

/// 区切り文字か (gnulib の `ISSLASH`。Windows では `\` も)。
fn is_slash(b: u8) -> bool {
    b == b'/' || (cfg!(windows) && b == b'\\')
}

/// gnulib の `FILE_SYSTEM_PREFIX_LEN`: Windows のドライブ名 (`C:`) の長さ。
fn prefix_len(name: &[u8]) -> usize {
    if cfg!(windows) && name.len() >= 2 && name[0].is_ascii_alphabetic() && name[1] == b':' {
        2
    } else {
        0
    }
}

/// gnulib の `IS_ABSOLUTE_FILE_NAME`。
fn is_absolute(name: &[u8]) -> bool {
    name.first().is_some_and(|&b| is_slash(b)) || prefix_len(name) != 0
}

/// gnulib の `last_component`: 最後の要素の開始位置 (先頭の区切りは読み飛ばす。
/// 末尾の区切りは要素に含める)。
pub fn last_component(name: &[u8]) -> usize {
    let mut base = prefix_len(name);
    while base < name.len() && is_slash(name[base]) {
        base += 1;
    }
    let mut last_was_slash = false;
    for (i, &b) in name.iter().enumerate().skip(base) {
        if is_slash(b) {
            last_was_slash = true;
        } else if last_was_slash {
            base = i;
            last_was_slash = false;
        }
    }
    base
}

/// gnulib の `base_len`: 末尾の区切りを除いた長さ (ただし 1 未満にはしない)。
fn base_len(name: &[u8]) -> usize {
    let mut len = name.len();
    while len > 1 && is_slash(name[len - 1]) {
        len -= 1;
    }
    // DOUBLE_SLASH_IS_DISTINCT_ROOT (Windows の `//`)
    if cfg!(windows) && len == 1 && name.len() == 2 && is_slash(name[0]) && is_slash(name[1]) {
        return 2;
    }
    let plen = prefix_len(name);
    if plen != 0 && len == plen && name.get(plen).is_some_and(|&b| is_slash(b)) {
        return plen + 1;
    }
    len
}

/// gnulib の `file_name_concat`: `dir` と `base` を区切りを 1 つ挟んでつなぐ。
pub fn file_name_concat(dir: &[u8], base: &[u8]) -> Vec<u8> {
    let dirbase = last_component(dir);
    let dirbaselen = base_len(&dir[dirbase..]);
    let dirlen = dirbase + dirbaselen;
    let base_starts_with_slash = base.first().is_some_and(|&b| is_slash(b));
    let sep = if dirbaselen != 0 {
        // dir がルートでなければ、必要なら / で区切る
        (!is_slash(dir[dirlen - 1]) && !base_starts_with_slash).then_some(b'/')
    } else if base_starts_with_slash {
        // ルートと / で始まる base は "/./foo" のように . で区切る
        Some(b'.')
    } else {
        None
    };
    let mut out = Vec::with_capacity(dirlen + 1 + base.len());
    out.extend_from_slice(&dir[..dirlen]);
    out.extend(sep);
    out.extend_from_slice(base);
    out
}

/// TEMPLATE を省略したときの雛形。
pub const DEFAULT_TEMPLATE: &[u8] = b"tmp.XXXXXXXXXX";

/// `TMPDIR` も `-p` も無いときのディレクトリ。
pub fn default_dir() -> Vec<u8> {
    #[cfg(windows)]
    {
        osstr::to_bytes(std::env::temp_dir().as_os_str()).into_owned()
    }
    #[cfg(not(windows))]
    {
        b"/tmp".to_vec()
    }
}

/// 空でない値だけを返す (GNU の `env && *env`)。
fn non_empty(s: Option<&OsStr>) -> Option<&OsStr> {
    s.filter(|s| !s.is_empty())
}

/// オプションと環境変数 `TMPDIR` の値から雛形を組み立てる。エラーならメッセージを返す。
///
/// `utf8` はエラーメッセージの引用符を決める。
pub fn build(opts: &Options, tmpdir_env: Option<&OsStr>, utf8: bool) -> Result<Template, String> {
    let q = |s: &[u8]| locale_quote_bytes(s, utf8);
    let template = opts.template.as_deref().map(osstr::to_bytes);
    let template: &[u8] = template.as_deref().unwrap_or(DEFAULT_TEMPLATE);
    let use_dest_dir = opts.use_dest_dir || opts.template.is_none();

    let (mut name, suffix_len) = match &opts.suffix {
        Some(suffix) => {
            if template.last() != Some(&b'X') {
                return Err(format!(
                    "with --suffix, template {} must end in X",
                    q(template)
                ));
            }
            let suffix = osstr::to_bytes(suffix);
            let mut name = template.to_vec();
            name.extend_from_slice(&suffix);
            (name, suffix.len())
        }
        None => {
            let start = template
                .iter()
                .rposition(|&b| b == b'X')
                .map_or(template.len(), |i| i + 1);
            (template.to_vec(), template.len() - start)
        }
    };
    let suffix_start = name.len() - suffix_len;
    let suffix = &name[suffix_start..];
    if !suffix.is_empty() && last_component(suffix) != 0 {
        return Err(format!(
            "invalid suffix {}, contains directory separator",
            q(suffix)
        ));
    }
    let x_len = name[..suffix_start]
        .iter()
        .rev()
        .take_while(|&&b| b == b'X')
        .count();
    if x_len < 3 {
        return Err(format!("too few X's in template {}", q(&name)));
    }

    if use_dest_dir {
        let dir_arg = non_empty(opts.tmpdir.as_deref());
        let env = non_empty(tmpdir_env);
        let dir = if opts.deprecated_t {
            if last_component(&name) != 0 {
                return Err(format!(
                    "invalid template, {}, contains directory separator",
                    q(&name)
                ));
            }
            env.or(dir_arg)
        } else {
            if is_absolute(&name) {
                return Err(format!(
                    "invalid template, {}; with --tmpdir, it may not be absolute",
                    q(&name)
                ));
            }
            dir_arg.or(env)
        };
        let dir = dir.map_or_else(default_dir, |d| osstr::to_bytes(d).into_owned());
        name = file_name_concat(&dir, &name);
    }
    Ok(Template {
        name,
        x_len,
        suffix_len,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn components() {
        assert_eq!(last_component(b"a/b"), 2);
        assert_eq!(last_component(b"/b"), 1);
        assert_eq!(last_component(b"b/"), 0);
        assert_eq!(last_component(b"/"), 1);
        assert_eq!(last_component(b"a//b//"), 3);
        assert_eq!(last_component(b""), 0);
    }

    #[test]
    fn concat() {
        assert_eq!(file_name_concat(b"/tmp", b"a"), b"/tmp/a");
        assert_eq!(file_name_concat(b"/tmp/", b"a"), b"/tmp/a");
        assert_eq!(file_name_concat(b"/tmp//", b"a"), b"/tmp/a");
        assert_eq!(file_name_concat(b".", b"a/b"), b"./a/b");
        assert_eq!(file_name_concat(b"/", b"a"), b"/a");
        assert_eq!(file_name_concat(b"//", b"a"), b"//a");
        assert_eq!(file_name_concat(b"d", b"/a"), b"d/a");
        if !cfg!(windows) {
            assert_eq!(file_name_concat(b"/", b"/a"), b"/./a");
            assert_eq!(file_name_concat(b"", b"a"), b"a");
        }
    }

    fn build_with(
        template: Option<&str>,
        suffix: Option<&str>,
        f: impl FnOnce(&mut Options),
    ) -> Result<Template, String> {
        let mut opts = Options {
            template: template.map(OsString::from),
            suffix: suffix.map(OsString::from),
            ..Options::default()
        };
        f(&mut opts);
        build(&opts, Some(OsStr::new("/t")), false)
    }

    #[test]
    fn templates() {
        let t = build_with(Some("aXXXXb"), None, |_| {}).unwrap();
        assert_eq!(
            (t.name.as_slice(), t.x_len, t.suffix_len),
            (&b"aXXXXb"[..], 4, 1)
        );
        let t = build_with(Some("aXXXXaaXXXXa"), None, |_| {}).unwrap();
        assert_eq!((t.x_len, t.suffix_len), (4, 1));
        let t = build_with(Some("aXXX"), Some("X"), |_| {}).unwrap();
        assert_eq!(
            (t.name.as_slice(), t.x_len, t.suffix_len),
            (&b"aXXXX"[..], 3, 1)
        );
        let t = build_with(None, Some(".txt"), |_| {}).unwrap();
        assert_eq!(t.name, b"/t/tmp.XXXXXXXXXX.txt");
        // -t は TMPDIR を -p より優先する
        let t = build_with(Some("aXXX"), None, |o| {
            o.use_dest_dir = true;
            o.deprecated_t = true;
            o.tmpdir = Some("p".into());
        })
        .unwrap();
        assert_eq!(t.name, b"/t/aXXX");
        let t = build_with(Some("a/XXX"), None, |o| {
            o.use_dest_dir = true;
            o.tmpdir = Some("p".into());
        })
        .unwrap();
        assert_eq!(t.name, b"p/a/XXX");
    }

    #[test]
    fn errors() {
        let e = |t, s| build_with(t, s, |_| {}).unwrap_err();
        assert_eq!(
            e(Some("aXXXXb"), Some("")),
            "with --suffix, template 'aXXXXb' must end in X"
        );
        assert_eq!(
            e(Some(""), Some("x")),
            "with --suffix, template '' must end in X"
        );
        assert_eq!(
            e(Some("aXXXX"), Some("/b")),
            "invalid suffix '/b', contains directory separator"
        );
        assert_eq!(
            e(Some("aXXXX/b"), None),
            "invalid suffix '/b', contains directory separator"
        );
        assert_eq!(e(Some("aXXb"), None), "too few X's in template 'aXXb'");
        assert_eq!(e(Some(""), None), "too few X's in template ''");
        // 末尾の区切りは要素の一部なので、接尾辞 "b/" は許される
        assert!(build_with(Some("aXXX"), Some("b/"), |_| {}).is_ok());
        let t = build_with(Some("a/bXXX"), None, |o| {
            o.use_dest_dir = true;
            o.deprecated_t = true;
        });
        assert_eq!(
            t.unwrap_err(),
            "invalid template, 'a/bXXX', contains directory separator"
        );
        let t = build_with(Some("/bXXX"), None, |o| o.use_dest_dir = true);
        assert_eq!(
            t.unwrap_err(),
            "invalid template, '/bXXX'; with --tmpdir, it may not be absolute"
        );
    }
}
