//! 文字列の表示幅 (gnulib の `mbswidth (s, 0)`)。ヘッダーの日付とファイル名の幅に使う。

use unicode_width::UnicodeWidthChar;

/// `s` の表示幅。
///
/// UTF-8 ロケールでは文字ごとの幅 (`wcwidth`) を足す。不正なバイトは 1 桁、末尾の
/// 途中で切れた文字は 1 桁、制御文字は 0 桁。それ以外のロケールでは、表示可能な ASCII と
/// 0x80 以上のバイトを 1 桁、制御文字を 0 桁と数える (C ロケールの `isprint`・`iscntrl`)。
pub fn mbswidth(s: &[u8], utf8: bool) -> i32 {
    let mut width: i32 = 0;
    if !utf8 {
        for &c in s {
            if !(c < 0x20 || c == 0x7f) {
                width = width.saturating_add(1);
            }
        }
        return width;
    }
    let mut rest = s;
    while let Some(&c) = rest.first() {
        if (0x20..0x7f).contains(&c) {
            width = width.saturating_add(1);
            rest = &rest[1..];
            continue;
        }
        match decode(rest) {
            Decoded::Char(ch, len) => {
                let w = if ch.is_control() {
                    0
                } else {
                    ch.width().unwrap_or(1) as i32
                };
                width = width.saturating_add(w);
                rest = &rest[len..];
            }
            Decoded::Invalid => {
                width = width.saturating_add(1);
                rest = &rest[1..];
            }
            Decoded::Incomplete => {
                width = width.saturating_add(1);
                break;
            }
        }
    }
    width
}

enum Decoded {
    Char(char, usize),
    Invalid,
    Incomplete,
}

/// 先頭の UTF-8 の 1 文字を読む (`mbrtoc32` と同じ区別)。
fn decode(s: &[u8]) -> Decoded {
    let len = match s[0] {
        0x00..=0x7f => 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return Decoded::Invalid,
    };
    let avail = s.len().min(len);
    match std::str::from_utf8(&s[..avail]) {
        Ok(t) if avail == len => Decoded::Char(t.chars().next().unwrap_or('\0'), len),
        Ok(_) => Decoded::Incomplete,
        Err(e) if e.error_len().is_none() => Decoded::Incomplete,
        Err(_) => Decoded::Invalid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths() {
        assert_eq!(mbswidth(b"abc", true), 3);
        assert_eq!(mbswidth("日本語".as_bytes(), true), 6);
        assert_eq!(mbswidth("日本語".as_bytes(), false), 9);
        assert_eq!(mbswidth(b"a\tb", true), 2);
        assert_eq!(mbswidth(b"a\xffb", true), 3);
        assert_eq!(mbswidth(b"a\xe6\x97", true), 2);
        assert_eq!(mbswidth("e\u{301}".as_bytes(), true), 1);
    }
}
