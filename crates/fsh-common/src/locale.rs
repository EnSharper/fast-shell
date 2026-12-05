//! ロケールの判定。
//!
//! libc の `setlocale` は使わず、環境変数 `LC_ALL` → `LC_CTYPE` → `LANG` の順に
//! 最初に設定されている値を見て文字コードを判定する (POSIX の優先順位と同じ)。
//! そのため、指定されたロケールがシステムにインストールされていなくても
//! 名前が UTF-8 なら UTF-8 として扱う点が GNU coreutils と異なる。

use std::ffi::OsStr;

/// `LC_CTYPE` に相当するロケールの文字コードが UTF-8 かどうか。
pub fn ctype_is_utf8() -> bool {
    ctype_is_utf8_with(|name| std::env::var_os(name))
}

/// 環境変数の取得方法を差し替えられる [`ctype_is_utf8`] (テスト用)。
pub fn ctype_is_utf8_with<F, S>(getenv: F) -> bool
where
    F: Fn(&str) -> Option<S>,
    S: AsRef<OsStr>,
{
    for name in ["LC_ALL", "LC_CTYPE", "LANG"] {
        if let Some(value) = getenv(name) {
            let value = value.as_ref();
            if !value.is_empty() {
                return locale_name_is_utf8(value);
            }
        }
    }
    false
}

/// ロケール名 (`ja_JP.UTF-8`, `C.utf8`, `en_US.UTF-8@euro` 等) の文字コードが UTF-8 かどうか。
pub fn locale_name_is_utf8(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    let Some((_, codeset)) = name.split_once('.') else {
        return false;
    };
    let codeset = codeset.split('@').next().unwrap_or("");
    let normalized: String = codeset
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    normalized == "utf8"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<&'a str> {
        move |name| vars.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
    }

    #[test]
    fn locale_names() {
        for name in [
            "C.UTF-8",
            "C.utf8",
            "ja_JP.UTF-8",
            "en_US.utf-8@euro",
            "x.UTF_8",
        ] {
            assert!(locale_name_is_utf8(OsStr::new(name)), "{name}");
        }
        for name in [
            "C",
            "POSIX",
            "ja_JP.eucJP",
            "en_US",
            "",
            "utf8",
            "ja_JP.SJIS",
        ] {
            assert!(!locale_name_is_utf8(OsStr::new(name)), "{name}");
        }
    }

    #[test]
    fn precedence() {
        assert!(ctype_is_utf8_with(env(&[("LANG", "C.UTF-8")])));
        assert!(!ctype_is_utf8_with(env(&[
            ("LC_ALL", "C"),
            ("LANG", "C.UTF-8")
        ])));
        assert!(ctype_is_utf8_with(env(&[
            ("LC_CTYPE", "C.UTF-8"),
            ("LANG", "C")
        ])));
        // 空文字列は未設定として扱う
        assert!(ctype_is_utf8_with(env(&[
            ("LC_ALL", ""),
            ("LANG", "C.UTF-8")
        ])));
        assert!(!ctype_is_utf8_with(env(&[])));
    }
}
