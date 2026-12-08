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

use fsh_common::filename::{file_name_concat, is_absolute, last_component_offset};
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
    if !suffix.is_empty() && last_component_offset(suffix) != 0 {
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
            if last_component_offset(&name) != 0 {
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
        // Windows では gnulib と同じく `\` も区切りとし、ドライブ名の後が区切りなら絶対パス
        let t = build_with(Some("C:\\bXXX"), None, |o| o.use_dest_dir = true);
        assert_eq!(t.is_err(), cfg!(windows));
        let t = build_with(Some("\\bXXX"), None, |o| o.use_dest_dir = true);
        assert_eq!(t.is_err(), cfg!(windows));
        // `C:bXXX` はドライブごとのカレントディレクトリからの相対名 (絶対パスではない)
        assert!(build_with(Some("C:bXXX"), None, |o| o.use_dest_dir = true).is_ok());
        let t = build_with(Some("C:bXXX"), None, |o| {
            o.use_dest_dir = true;
            o.deprecated_t = true;
        });
        assert_eq!(t.is_err(), cfg!(windows));
        let t = build_with(Some("aXXX"), Some("\\b"), |_| {});
        assert_eq!(t.is_err(), cfg!(windows));
    }
}
