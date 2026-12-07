//! ファイル名の検査 (GNU coreutils 9.4 の `validate_file_name`)。
//!
//! 長さはロケールに関係なくバイト数で数える (GNU と同じ)。

use std::io;

use fsh_common::io_error_message;
use fsh_common::quote::{locale_quote_bytes, shell_quote, Style};

use crate::sys::{pathconf, Limit};

/// POSIX の `_POSIX_PATH_MAX` (終端の NUL を含む)。
const POSIX_PATH_MAX: u64 = 256;
/// POSIX の `_POSIX_NAME_MAX`。
const POSIX_NAME_MAX: u64 = 14;
/// どのファイルシステムでも有効な要素の長さの下限 (glibc には `_XOPEN_NAME_MAX` が無いので
/// GNU は `_POSIX_NAME_MAX` を使う)。
const NAME_MAX_MINIMUM: u64 = POSIX_NAME_MAX;
/// どのファイルシステムでも有効な全体の長さの下限 (同じく `_POSIX_PATH_MAX`)。
const PATH_MAX_MINIMUM: u64 = POSIX_PATH_MAX;

/// `name` を検査する。問題があれば GNU と同じエラーメッセージ (`pathchk: ` を除く) を返す。
///
/// - `basic` (`-p`): `_POSIX_PATH_MAX`・`_POSIX_NAME_MAX` と移植可能な文字集合で検査する。
///   偽なら、存在する途中のディレクトリが検索可能かを `lstat` で調べ、上限は `pathconf` で求める。
/// - `extra` (`-P`): 要素の先頭の `-` を検査する。
/// - `basic` か `extra` なら空の名前も誤りとする。
///
/// `lstat` は名前の `lstat` (成否だけ) を返す。`basic` が偽のときだけ呼ぶ。
pub fn validate(
    file: &[u8],
    basic: bool,
    extra: bool,
    utf8: bool,
    lstat: impl FnOnce() -> io::Result<()>,
) -> Result<(), String> {
    let filelen = file.len() as u64;

    if extra && has_leading_hyphen(file) {
        return Err(format!(
            "leading '-' in a component of file name {}",
            shell_quote(file, Style::Always, utf8)
        ));
    }
    if (basic || extra) && file.is_empty() {
        return Err("empty file name".to_owned());
    }

    let mut file_exists = false;
    if basic {
        if let Some(pos) = file.iter().position(|&c| !is_portable(c)) {
            let len = char_len(&file[pos..], utf8);
            return Err(format!(
                "non-portable character {} in file name {}",
                locale_quote_bytes(&file[pos..pos + len], utf8),
                shell_quote(file, Style::Always, utf8)
            ));
        }
    } else {
        // 存在しない途中のディレクトリは ENOENT になるので誤りとしない。
        // 空の名前は lstat が ENOENT でも誤りとする
        match lstat() {
            Ok(_) => file_exists = true,
            Err(e) if e.kind() == io::ErrorKind::NotFound && !file.is_empty() => {}
            Err(e) => {
                return Err(format!(
                    "{}: {}",
                    shell_quote(file, Style::IfNeeded, utf8),
                    io_error_message(&e)
                ))
            }
        }
    }

    if basic || (!file_exists && PATH_MAX_MINIMUM <= filelen) {
        let maxsize = if basic {
            POSIX_PATH_MAX
        } else {
            let dir: &[u8] = if file.first() == Some(&b'/') {
                b"/"
            } else {
                b"."
            };
            match pathconf(dir, Limit::PathMax) {
                // 上限が無い (-1 で errno が 0) 場合、GNU は maxsize が -1 になり常に誤りとするが、
                // Linux・macOS の "/" と "." では起きないため、上限なしとして扱う
                Ok(size) => size.unwrap_or(u64::MAX),
                Err(e) => {
                    return Err(format!(
                        "{}: unable to determine maximum file name length: {}",
                        String::from_utf8_lossy(dir),
                        io_error_message(&e)
                    ))
                }
            }
        };
        if maxsize <= filelen {
            return Err(format!(
                "limit {} exceeded by length {} of file name {}",
                maxsize.saturating_sub(1),
                filelen,
                shell_quote(file, Style::Always, utf8)
            ));
        }
    }

    // すべての要素がどのファイルシステムでも有効な長さなら、pathconf を省ける
    let check_component_lengths =
        basic || (!file_exists && components(file).any(|(_, len)| NAME_MAX_MINIMUM < len as u64));
    if !check_component_lengths {
        return Ok(());
    }

    // pathconf が "." や "/" で ENOENT になる環境のため、既定は NAME_MAX_MINIMUM
    let mut name_max = NAME_MAX_MINIMUM;
    // 0 でなければ、分かっている要素の上限
    let mut known_name_max = if basic { POSIX_NAME_MAX } else { 0 };
    for (start, len) in components(file) {
        if known_name_max != 0 {
            name_max = known_name_max;
        } else {
            // 要素を含むディレクトリ (要素の直前までの文字列。先頭の要素なら ".")
            let dir: &[u8] = if start == 0 { b"." } else { &file[..start] };
            match pathconf(dir, Limit::NameMax) {
                Ok(Some(n)) => name_max = n,
                // 上限が無い
                Ok(None) => name_max = u64::MAX,
                // ディレクトリが存在しない: 親の上限を使う
                Err(e) if e.kind() == io::ErrorKind::NotFound => known_name_max = name_max,
                Err(e) => {
                    return Err(format!(
                        "{}: {}",
                        shell_quote(dir, Style::IfNeeded, utf8),
                        io_error_message(&e)
                    ))
                }
            }
        }
        if name_max < len as u64 {
            return Err(format!(
                "limit {} exceeded by length {} of file name component {}",
                name_max,
                len,
                locale_quote_bytes(&file[start..start + len], utf8)
            ));
        }
    }
    Ok(())
}

/// いずれかの要素が `-` で始まるか。
fn has_leading_hyphen(file: &[u8]) -> bool {
    file.iter()
        .enumerate()
        .any(|(i, &c)| c == b'-' && (i == 0 || file[i - 1] == b'/'))
}

/// POSIX の移植可能なファイル名の文字 (と区切りの `/`)。
fn is_portable(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'/' | b'.' | b'_' | b'-')
}

/// 先頭の文字のバイト数 (`mbrlen`。不正・不完全な列なら 1)。`s` は空でない。
///
/// UTF-8 では glibc の UTF-8 の変換と同じく、U+10FFFF を超える 4〜6 バイトの列
/// (U+7FFFFFFF まで) も 1 文字とする。オーバーロングとサロゲートは不正。
fn char_len(s: &[u8], utf8: bool) -> usize {
    if !utf8 {
        return 1;
    }
    let (len, min_second) = match s[0] {
        0xc2..=0xdf => (2, 0x80),
        0xe0 => (3, 0xa0),
        0xe1..=0xef => (3, 0x80),
        0xf0 => (4, 0x90),
        0xf1..=0xf7 => (4, 0x80),
        0xf8 => (5, 0x88),
        0xf9..=0xfb => (5, 0x80),
        0xfc => (6, 0x84),
        0xfd => (6, 0x80),
        _ => return 1,
    };
    let Some(tail) = s.get(1..len) else {
        return 1;
    };
    // サロゲート (U+D800..U+DFFF) は ED A0..BF
    let max_second = if s[0] == 0xed { 0x9f } else { 0xbf };
    if !(min_second..=max_second).contains(&tail[0])
        || !tail[1..].iter().all(|&b| (0x80..=0xbf).contains(&b))
    {
        return 1;
    }
    len
}

/// 空でない各要素の (開始位置, バイト数)。
fn components(file: &[u8]) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut pos = 0;
    std::iter::from_fn(move || {
        while pos < file.len() && file[pos] == b'/' {
            pos += 1;
        }
        if pos == file.len() {
            return None;
        }
        let start = pos;
        while pos < file.len() && file[pos] != b'/' {
            pos += 1;
        }
        Some((start, pos - start))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(name: &str, basic: bool, extra: bool) -> Result<(), String> {
        validate(name.as_bytes(), basic, extra, false, || {
            std::fs::symlink_metadata(name).map(|_| ())
        })
    }

    #[test]
    fn component_split() {
        let v: Vec<_> = components(b"//ab///c/").collect();
        assert_eq!(v, [(2, 2), (7, 1)]);
        assert_eq!(components(b"///").count(), 0);
    }

    #[test]
    fn char_lengths() {
        assert_eq!(char_len(" x".as_bytes(), true), 1);
        assert_eq!(char_len("éx".as_bytes(), true), 2);
        assert_eq!(char_len("€".as_bytes(), true), 3);
        assert_eq!(char_len(b"\xe2\x82", true), 1);
        assert_eq!(char_len(b"\xff\x82", true), 1);
        assert_eq!(char_len("é".as_bytes(), false), 1);
        // glibc の mbrlen と同じ (U+10FFFF を超える列も 1 文字)
        let cases: &[(&[u8], usize)] = &[
            (b"\xf4\x8f\xbf\xbf", 4),
            (b"\xf4\x90\x80\x80", 4),
            (b"\xf7\xbf\xbf\xbf", 4),
            (b"\xf8\x88\x80\x80\x80", 5),
            (b"\xfc\x84\x80\x80\x80\x80", 6),
            (b"\xfd\xbf\xbf\xbf\xbf\xbf", 6),
            (b"\xee\x80\x80", 3),
            (b"\xc2\x80", 2),
            (b"\xed\xa0\x80", 1),
            (b"\xe0\x9f\xbf", 1),
            (b"\xf0\x8f\xbf\xbf", 1),
            (b"\xf8\x87\xbf\xbf\xbf", 1),
            (b"\xfc\x83\xbf\xbf\xbf\xbf", 1),
            (b"\xfe\x80", 1),
            (b"\xc1\xbf", 1),
        ];
        for &(s, want) in cases {
            assert_eq!(char_len(s, true), want, "{s:?}");
        }
    }

    #[test]
    fn portability() {
        assert_eq!(check("a/b-c.d_E9", true, true), Ok(()));
        assert_eq!(
            check("a/-b", false, true),
            Err("leading '-' in a component of file name 'a/-b'".into())
        );
        assert_eq!(check("a-b", false, true), Ok(()));
        assert_eq!(check("", true, false), Err("empty file name".into()));
        assert_eq!(
            check("a b", true, false),
            Err("non-portable character ' ' in file name 'a b'".into())
        );
        assert_eq!(
            check("abcdefghijklmno", true, false),
            Err("limit 14 exceeded by length 15 of file name component 'abcdefghijklmno'".into())
        );
        let long = "a/".repeat(128);
        assert_eq!(
            check(&long, true, false),
            Err(format!(
                "limit 255 exceeded by length 256 of file name '{long}'"
            ))
        );
    }
}
