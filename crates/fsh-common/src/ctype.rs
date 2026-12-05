//! C ロケールの文字の分類 (`<ctype.h>` / gnulib の `c-ctype.h`)。

/// C ロケールの `isspace` (`c_isspace`): 空白・`\t`・`\n`・`\v`・`\f`・`\r`。
#[inline]
pub fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_bytes() {
        let spaces: Vec<u8> = (0..=255u8).filter(|&c| is_space(c)).collect();
        assert_eq!(spaces, b"\t\n\x0b\x0c\r ");
    }
}
