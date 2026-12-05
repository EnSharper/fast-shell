//! 出力形式 (`-t TYPE`) の解釈 (GNU coreutils 9.4 の od.c `decode_one_format`)。
//!
//! 型の大きさは GNU od を x86-64 の Linux (LP64、`long double` は 16 バイトに格納した
//! x87 の 80 ビット拡張精度) でビルドした場合に合わせ、全ターゲットで同じにしている。

use fsh_common::quote::locale_quote_bytes;

/// 出力形式の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 符号付き 10 進数 (`d`)。
    SignedDec,
    /// 符号なし 10 進数 (`u`)。
    UnsignedDec,
    /// 8 進数 (`o`)。
    Octal,
    /// 16 進数 (`x`)。
    Hex,
    /// 浮動小数点数 (`f`)。
    Float,
    /// 名前付き文字 (`a`)。
    Named,
    /// 印字可能文字またはエスケープ (`c`)。
    Char,
}

/// 1 つの出力形式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spec {
    pub kind: Kind,
    /// 入力の 1 要素のバイト数 (1, 2, 4, 8, 16)。
    pub size: usize,
    /// 1 要素の最小の幅 (前の空白を除く)。
    pub field_width: usize,
    /// 行末に印字可能文字を表示する (`z` 接尾辞)。
    pub trailer: bool,
}

/// `sizeof (long)` (LP64)。
const SIZEOF_LONG: usize = 8;
/// `sizeof (int)`。
const SIZEOF_INT: usize = 4;
/// `sizeof (long double)` (x86-64)。
pub const SIZEOF_LONG_DOUBLE: usize = 16;

const OCT_DIGITS: [usize; 9] = [0, 3, 6, 8, 11, 14, 16, 19, 22];
const SIGNED_DEC_DIGITS: [usize; 9] = [1, 4, 6, 8, 11, 13, 16, 18, 20];
const UNSIGNED_DEC_DIGITS: [usize; 9] = [0, 3, 5, 8, 10, 13, 15, 17, 20];
const HEX_DIGITS: [usize; 9] = [0, 2, 4, 6, 8, 10, 12, 14, 16];

/// `FLT_STRLEN_BOUND_L (1)` 等 (小数点は 1 バイト)。
pub const FLT_WIDTH: usize = 15;
pub const DBL_WIDTH: usize = 24;
pub const LDBL_WIDTH: usize = 29;

/// `simple_strtoi`: 先頭の数字列を `int` として読む。あふれたら `None`。
/// 戻り値は (値, 読んだ長さ)。
fn simple_strtoi(s: &[u8]) -> Option<(i32, usize)> {
    let mut sum: i32 = 0;
    let mut i = 0;
    while let Some(&c) = s.get(i) {
        if !c.is_ascii_digit() {
            break;
        }
        sum = sum.checked_mul(10)?.checked_add(i32::from(c - b'0'))?;
        i += 1;
    }
    Some((sum, i))
}

/// 整数型の大きさとして有効か (`integral_type_size[size] != NO_SIZE`)。
fn valid_int_size(size: i32) -> bool {
    matches!(size, 1 | 2 | 4 | 8)
}

/// 浮動小数点型の大きさとして有効か (`fp_type_size[size] != NO_SIZE`)。
fn valid_float_size(size: i32) -> bool {
    matches!(size, 4 | 8 | 16)
}

/// 書式文字列 `s` をすべて解釈して `specs` に追加する (`decode_format_string`)。
///
/// 不正なら GNU と同じエラーメッセージ (プログラム名を除く) を返す。それまでに解釈した
/// 形式は `specs` に追加されたまま残る (GNU と同じ。エラーなら終了するので影響しない)。
pub fn decode_format_string(s: &[u8], specs: &mut Vec<Spec>, utf8: bool) -> Result<(), Vec<u8>> {
    let mut rest = s;
    while !rest.is_empty() {
        let (spec, used) = decode_one_format(s, rest, utf8)?;
        specs.push(spec);
        rest = &rest[used..];
    }
    Ok(())
}

/// 1 つの形式を解釈する。戻り値は (形式, 読んだ長さ)。
fn decode_one_format(s_orig: &[u8], s: &[u8], utf8: bool) -> Result<(Spec, usize), Vec<u8>> {
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let invalid = || {
        let mut msg = b"invalid type string ".to_vec();
        msg.extend_from_slice(locale_quote_bytes(s_orig, utf8).as_bytes());
        msg
    };
    let no_size = |size: i32, what: &str| {
        let mut msg = invalid();
        msg.extend_from_slice(
            format!(";\nthis system doesn't provide a {size}-byte {what} type").as_bytes(),
        );
        msg
    };

    let mut i = 1;
    let c = at(0);
    let (kind, size, field_width) = match c {
        b'd' | b'o' | b'u' | b'x' => {
            let size = match at(1) {
                b'C' => {
                    i += 1;
                    1
                }
                b'S' => {
                    i += 1;
                    2
                }
                b'I' => {
                    i += 1;
                    SIZEOF_INT
                }
                b'L' => {
                    i += 1;
                    SIZEOF_LONG
                }
                _ => {
                    let (size, len) = simple_strtoi(&s[1..]).ok_or_else(invalid)?;
                    if len == 0 {
                        SIZEOF_INT
                    } else {
                        if !valid_int_size(size) {
                            return Err(no_size(size, "integral"));
                        }
                        i += len;
                        size as usize
                    }
                }
            };
            let (kind, width) = match c {
                b'd' => (Kind::SignedDec, SIGNED_DEC_DIGITS[size]),
                b'o' => (Kind::Octal, OCT_DIGITS[size]),
                b'u' => (Kind::UnsignedDec, UNSIGNED_DEC_DIGITS[size]),
                _ => (Kind::Hex, HEX_DIGITS[size]),
            };
            (kind, size, width)
        }
        b'f' => {
            let size = match at(1) {
                b'F' => {
                    i += 1;
                    4
                }
                b'D' => {
                    i += 1;
                    8
                }
                b'L' => {
                    i += 1;
                    SIZEOF_LONG_DOUBLE
                }
                _ => {
                    let (size, len) = simple_strtoi(&s[1..]).ok_or_else(invalid)?;
                    if len == 0 {
                        8
                    } else {
                        if !valid_float_size(size) {
                            return Err(no_size(size, "floating point"));
                        }
                        i += len;
                        size as usize
                    }
                }
            };
            let width = match size {
                4 => FLT_WIDTH,
                8 => DBL_WIDTH,
                _ => LDBL_WIDTH,
            };
            (Kind::Float, size, width)
        }
        b'a' => (Kind::Named, 1, 3),
        b'c' => (Kind::Char, 1, 3),
        _ => {
            let mut msg = b"invalid character '".to_vec();
            msg.push(c);
            msg.extend_from_slice(b"' in type string ");
            msg.extend_from_slice(locale_quote_bytes(s_orig, utf8).as_bytes());
            return Err(msg);
        }
    };
    let trailer = at(i) == b'z';
    if trailer {
        i += 1;
    }
    Ok((
        Spec {
            kind,
            size,
            field_width,
            trailer,
        },
        i,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(s: &str) -> Result<Vec<Spec>, String> {
        let mut specs = Vec::new();
        decode_format_string(s.as_bytes(), &mut specs, false)
            .map(|()| specs)
            .map_err(|e| String::from_utf8(e).unwrap())
    }

    fn one(kind: Kind, size: usize, field_width: usize, trailer: bool) -> Spec {
        Spec {
            kind,
            size,
            field_width,
            trailer,
        }
    }

    #[test]
    fn integer_types() {
        assert_eq!(decode("x1z").unwrap(), [one(Kind::Hex, 1, 2, true)]);
        assert_eq!(decode("oS").unwrap(), [one(Kind::Octal, 2, 6, false)]);
        assert_eq!(decode("d").unwrap(), [one(Kind::SignedDec, 4, 11, false)]);
        assert_eq!(
            decode("uL").unwrap(),
            [one(Kind::UnsignedDec, 8, 20, false)]
        );
        assert_eq!(
            decode("d1u2").unwrap(),
            [
                one(Kind::SignedDec, 1, 4, false),
                one(Kind::UnsignedDec, 2, 5, false)
            ]
        );
    }

    #[test]
    fn float_and_char_types() {
        assert_eq!(decode("f").unwrap(), [one(Kind::Float, 8, 24, false)]);
        assert_eq!(decode("fF").unwrap(), [one(Kind::Float, 4, 15, false)]);
        assert_eq!(decode("f16").unwrap(), [one(Kind::Float, 16, 29, false)]);
        assert_eq!(
            decode("acz").unwrap(),
            [one(Kind::Named, 1, 3, false), one(Kind::Char, 1, 3, true)]
        );
    }

    #[test]
    fn errors() {
        assert_eq!(
            decode("d3").unwrap_err(),
            "invalid type string 'd3';\nthis system doesn't provide a 3-byte integral type"
        );
        assert_eq!(
            decode("f2").unwrap_err(),
            "invalid type string 'f2';\nthis system doesn't provide a 2-byte floating point type"
        );
        assert_eq!(
            decode("d99999999999").unwrap_err(),
            "invalid type string 'd99999999999'"
        );
        assert_eq!(
            decode("x1q").unwrap_err(),
            "invalid character 'q' in type string 'x1q'"
        );
        assert!(decode("").unwrap().is_empty());
    }
}
