//! 数値の引数の解釈 (GNU printf の `vstrtoimax`・`vstrtoumax`・`vstrtold`)。
//!
//! 解釈に伴う警告は [`Warning`] として返し、表示は呼び出し側が行う (標準出力を先に書き出す
//! 必要があるため)。

use fsh_common::ctype::is_space;
use fsh_common::f80::{self, F80};
use fsh_common::mbchar::decode_complete;
use fsh_common::xstrtol::strtoumax;

/// 数値の解釈で出す警告。
#[derive(Debug, PartialEq, Eq)]
pub enum Warning<'a> {
    /// `'c` の後ろに余分な文字がある (終了コードは変えない)。値は余分な部分。
    TrailingChars(&'a [u8]),
    /// `ERANGE` (`Numerical result out of range`)。
    Range,
    /// 数値が無い (`expected a numeric value`)。
    NotNumeric,
    /// 途中までしか数値でない (`value not completely converted`)。
    Partial,
}

impl Warning<'_> {
    /// 終了コードを 1 にするか。
    pub fn is_error(&self) -> bool {
        !matches!(self, Warning::TrailingChars(_))
    }
}

/// `'c` / `"c` の文字定数なら、その文字コードと余分な部分を返す。
///
/// GNU と同じく、マルチバイトのロケールで引用符の後ろに 2 バイト以上あれば `mbrtowc` で
/// 1 文字を読み (UTF-8 として不正なら先頭のバイトの値)、それ以外は先頭のバイトの値。
fn char_constant(s: &[u8], utf8: bool) -> Option<(u32, &[u8])> {
    if !matches!(s.first(), Some(b'"' | b'\'')) || s.len() < 2 {
        return None;
    }
    let mut value = u32::from(s[1]);
    let mut len = 1;
    if utf8 && s.len() > 2 {
        if let Some((c, n)) = decode_complete(&s[1..]) {
            value = c;
            len = n;
        }
    }
    Some((value, &s[1 + len..]))
}

/// 文字定数の警告 (`POSIXLY_CORRECT` では出さない)。
fn trailing_warning(rest: &[u8], posixly_correct: bool) -> Option<Warning<'_>> {
    (!rest.is_empty() && !posixly_correct).then_some(Warning::TrailingChars(rest))
}

/// `verify_numeric` の判定 (`errno` が `ERANGE` か、`end` が末尾でないか)。
fn verify(s: &[u8], end: usize, range: bool) -> Option<Warning<'static>> {
    if range {
        Some(Warning::Range)
    } else if end != s.len() {
        Some(if end == 0 {
            Warning::NotNumeric
        } else {
            Warning::Partial
        })
    } else {
        None
    }
}

/// `vstrtoimax`。
pub fn to_imax(s: &[u8], utf8: bool, posixly_correct: bool) -> (i64, Option<Warning<'_>>) {
    if let Some((v, rest)) = char_constant(s, utf8) {
        return (i64::from(v), trailing_warning(rest, posixly_correct));
    }
    let r = strtoumax(s, 0);
    if r.end == 0 {
        return (0, verify(s, 0, false));
    }
    let negative = s.iter().find(|&&c| !is_space(c)) == Some(&b'-');
    let (value, range) = if r.overflow {
        (if negative { i64::MIN } else { i64::MAX }, true)
    } else if negative {
        let magnitude = r.value.wrapping_neg();
        if magnitude > 1 << 63 {
            (i64::MIN, true)
        } else {
            // 2 の補数で -magnitude (magnitude == 2^63 なら i64::MIN)
            (r.value as i64, false)
        }
    } else {
        match i64::try_from(r.value) {
            Ok(v) => (v, false),
            Err(_) => (i64::MAX, true),
        }
    };
    (value, verify(s, r.end, range))
}

/// `vstrtoumax`。
pub fn to_umax(s: &[u8], utf8: bool, posixly_correct: bool) -> (u64, Option<Warning<'_>>) {
    if let Some((v, rest)) = char_constant(s, utf8) {
        return (u64::from(v), trailing_warning(rest, posixly_correct));
    }
    let r = strtoumax(s, 0);
    (r.value, verify(s, r.end, r.overflow))
}

/// `vstrtold` (C ロケールの `strtold`、x86 の 80 ビット)。
pub fn to_long_double(s: &[u8], utf8: bool, posixly_correct: bool) -> (F80, Option<Warning<'_>>) {
    if let Some((v, rest)) = char_constant(s, utf8) {
        return (
            F80::from_u64(u64::from(v)),
            trailing_warning(rest, posixly_correct),
        );
    }
    let r = f80::strtold(s);
    (r.value, verify(s, r.len, r.range_error))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn imax(s: &str) -> (i64, Option<Warning<'_>>) {
        to_imax(s.as_bytes(), false, false)
    }

    #[test]
    fn signed() {
        assert_eq!(imax("12"), (12, None));
        assert_eq!(imax(" -0x1f"), (-31, None));
        assert_eq!(imax("010"), (8, None));
        assert_eq!(imax("0b101"), (5, None));
        assert_eq!(imax(""), (0, None));
        assert_eq!(imax("x"), (0, Some(Warning::NotNumeric)));
        assert_eq!(imax(" "), (0, Some(Warning::NotNumeric)));
        assert_eq!(imax("08"), (0, Some(Warning::Partial)));
        assert_eq!(imax("12 "), (12, Some(Warning::Partial)));
        assert_eq!(imax("9223372036854775807"), (i64::MAX, None));
        assert_eq!(
            imax("9223372036854775808"),
            (i64::MAX, Some(Warning::Range))
        );
        assert_eq!(imax("-9223372036854775808"), (i64::MIN, None));
        assert_eq!(
            imax("-9223372036854775809"),
            (i64::MIN, Some(Warning::Range))
        );
        assert_eq!(
            imax("-99999999999999999999"),
            (i64::MIN, Some(Warning::Range))
        );
        assert_eq!(imax("-0"), (0, None));
    }

    #[test]
    fn unsigned() {
        assert_eq!(to_umax(b"-1", false, false), (u64::MAX, None));
        assert_eq!(
            to_umax(b"18446744073709551616", false, false),
            (u64::MAX, Some(Warning::Range))
        );
    }

    #[test]
    fn char_constants() {
        assert_eq!(imax("'a"), (97, None));
        assert_eq!(imax("\"ab"), (97, Some(Warning::TrailingChars(b"b"))));
        assert_eq!(to_imax(b"'ab", false, true), (97, None));
        assert_eq!(imax("'"), (0, Some(Warning::NotNumeric)));
        let e = "'\u{e9}x".as_bytes();
        assert_eq!(
            to_imax(e, true, false),
            (0xe9, Some(Warning::TrailingChars(b"x")))
        );
        assert_eq!(
            to_imax(e, false, false),
            (0xc3, Some(Warning::TrailingChars(&e[2..])))
        );
        // glibc は 4〜6 バイトの古い形式も読み、サロゲート・最短でない符号化は拒否する
        for (bytes, v) in [
            (&b"'\xf4\x90\x80\x80"[..], 0x11_0000),
            (b"'\xf7\xbf\xbf\xbf", 0x1f_ffff),
            (b"'\xf8\x88\x80\x80\x80", 0x20_0000),
            (b"'\xfc\x84\x80\x80\x80\x80", 0x400_0000),
            (b"'\xfd\xbf\xbf\xbf\xbf\xbf", 0x7fff_ffff),
        ] {
            assert_eq!(to_imax(bytes, true, false), (v, None));
        }
        for bytes in [
            &b"'\xed\xa0\x80"[..],
            b"'\xc0\x80",
            b"'\xe0\x80\x80",
            b"'\xf8\x80\x80\x80\x80",
        ] {
            assert_eq!(to_imax(bytes, true, false).0, i64::from(bytes[1]));
        }
        // 不正な UTF-8 は先頭のバイト
        assert_eq!(
            to_imax(b"'\xff\xfe", true, false),
            (0xff, Some(Warning::TrailingChars(b"\xfe")))
        );
    }
}
