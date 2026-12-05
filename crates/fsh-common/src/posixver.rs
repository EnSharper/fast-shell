//! 準拠する POSIX のバージョン (gnulib の `posix2_version` 相当)。
//!
//! 環境変数 `_POSIX2_VERSION` で、`tail +5` / `sort +1` のような旧形式の引数を
//! 受け付けるかどうかを切り替える。

use std::ffi::OsStr;

use crate::osstr;

/// `_POSIX2_VERSION` が無いときの値 (glibc の `_POSIX2_VERSION`。POSIX.1-2008)。
///
/// gnulib はシステムの `<unistd.h>` の値を使うため、macOS (200112) など glibc 以外の
/// システムの GNU 版とは既定値が異なる。fast-shell はどのシステムでも glibc に合わせる。
pub const DEFAULT_POSIX2_VERSION: i32 = 200809;

/// 環境変数 `_POSIX2_VERSION` から POSIX のバージョンを得る。
pub fn posix2_version() -> i32 {
    posix2_version_from(std::env::var_os("_POSIX2_VERSION").as_deref())
}

/// [`posix2_version`] の環境変数の値を引数で与える版。
///
/// 未設定・空・`strtol` で全体を変換できない値なら [`DEFAULT_POSIX2_VERSION`]。
/// 範囲外の値は `i32` の範囲に飽和させる (gnulib と同じ)。
pub fn posix2_version_from(value: Option<&OsStr>) -> i32 {
    let value = value.map(osstr::to_bytes);
    match value
        .as_deref()
        .filter(|s| !s.is_empty())
        .and_then(strtol_whole)
    {
        Some(v) => v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        None => DEFAULT_POSIX2_VERSION,
    }
}

/// `strtol (s, &e, 10)` で `*e == '\0'` となる場合の値 (あふれは飽和させる)。
fn strtol_whole(s: &[u8]) -> Option<i64> {
    // C 文字列と同じく NUL 以降は無視する
    let s = &s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())];
    let mut i = 0;
    while i < s.len() && matches!(s[i], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        i += 1;
    }
    let negative = match s.get(i) {
        Some(b'-') => {
            i += 1;
            true
        }
        Some(b'+') => {
            i += 1;
            false
        }
        _ => false,
    };
    let digits = &s[i..];
    if digits.is_empty() {
        // 数字が無ければ変換されず e は先頭を指す (空白だけの値も不正)
        return None;
    }
    let mut v: i64 = 0;
    for &c in digits {
        if !c.is_ascii_digit() {
            return None;
        }
        let d = i64::from(c - b'0');
        v = v
            .saturating_mul(10)
            .saturating_add(if negative { -d } else { d });
    }
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ver(s: &str) -> i32 {
        posix2_version_from(Some(OsStr::new(s)))
    }

    #[test]
    fn default_when_unset_or_invalid() {
        assert_eq!(posix2_version_from(None), 200809);
        assert_eq!(ver(""), 200809);
        assert_eq!(ver("2001x"), 200809);
        assert_eq!(ver("200112 "), 200809);
        assert_eq!(ver(" "), 200809);
        assert_eq!(ver("-"), 200809);
        assert_eq!(ver("0x10"), 200809);
    }

    #[test]
    fn parsed_values() {
        assert_eq!(ver("199209"), 199209);
        assert_eq!(ver(" 200112"), 200112);
        assert_eq!(ver("\t+200112"), 200112);
        assert_eq!(ver("-5"), -5);
        assert_eq!(ver("0"), 0);
        assert_eq!(ver("99999999999999999999999"), i32::MAX);
        assert_eq!(ver("-99999999999999999999999"), i32::MIN);
        assert_eq!(ver("2147483648"), i32::MAX);
    }
}
