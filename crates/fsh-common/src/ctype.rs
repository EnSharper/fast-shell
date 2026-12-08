//! C ロケールの文字の分類 (`<ctype.h>` / gnulib の `c-ctype.h`)。

/// C ロケールの `isspace` (`c_isspace`): 空白・`\t`・`\n`・`\v`・`\f`・`\r`。
#[inline]
pub const fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// C ロケールの `isblank` (`c_isblank`): 空白とタブだけ (改行は含まない。改行も区切りにするなら
/// [`field_sep`])。
#[inline]
pub const fn is_blank(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

/// coreutils の `field_sep` (system.h): `isblank` と改行。sort・join・uniq がフィールドを区切る
/// 空白 (C・C.UTF-8 ロケールの 1 バイト)。
#[inline]
pub const fn field_sep(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n')
}

/// 16 進数の 1 桁の値 (ptx の `HEXTOBIN`・printf の `hextobin` などと同じ。`0-9`・`a-f`・`A-F` 以外は `None`)。
#[inline]
pub const fn hex_value(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_bytes() {
        let spaces: Vec<u8> = (0..=255u8).filter(|&c| is_space(c)).collect();
        assert_eq!(spaces, b"\t\n\x0b\x0c\r ");
    }

    #[test]
    fn blank_bytes() {
        let blanks: Vec<u8> = (0..=255u8).filter(|&c| is_blank(c)).collect();
        assert_eq!(blanks, b"\t ");
        let seps: Vec<u8> = (0..=255u8).filter(|&c| field_sep(c)).collect();
        assert_eq!(seps, b"\t\n ");
    }

    #[test]
    fn hex_digits() {
        for c in 0..=255u8 {
            let expected = char::from(c).to_digit(16).map(|d| d as u8);
            assert_eq!(hex_value(c), expected, "{c}");
        }
    }
}
