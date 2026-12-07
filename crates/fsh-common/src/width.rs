//! 文字列の表示幅と桁揃え (gnulib の `mbswidth.c` と `mbsalign.c`)。
//!
//! | gnulib | このモジュール |
//! |---|---|
//! | `mbswidth (s, 0)` | [`mbswidth`] |
//! | `ambsalign (s, &width, align, flags)` (`MBS_ALIGN_LEFT`・`MBS_ALIGN_RIGHT`、`flags` は 0 か `MBA_NO_RIGHT_PAD`) | [`ambsalign`] |
//!
//! ロケールは UTF-8 かそれ以外 (C ロケールと同じ 1 バイト 1 文字) かだけを区別し、呼び出し側が
//! `utf8` で渡す ([`crate::locale::ctype_is_utf8`] で判定する)。文字の幅 (`wcwidth`) は `unicode-width` で求める。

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

/// 桁揃えの向き (`mbs_align_t`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    /// `MBS_ALIGN_LEFT`。
    Left,
    /// `MBS_ALIGN_RIGHT`。
    Right,
}

/// gnulib の `ambsalign (cell, &width, align, flags)` で桁を揃えた結果を `out` に書く
/// (失敗したら GNU と同じく揃えずにそのまま書く)。
///
/// `no_right_pad` は `MBA_NO_RIGHT_PAD` (最後の列)。UTF-8 ロケールでは、表示できない文字を
/// U+FFFD に置き換え、幅を超える分を切り詰める。不正な UTF-8 を含むと揃えずにそのまま書く
/// (`mbstowcs` が失敗する)。それ以外のロケールではバイト数を幅とし、超える分を切り詰める。
pub fn ambsalign(
    out: &mut Vec<u8>,
    cell: &[u8],
    width: usize,
    align: Align,
    no_right_pad: bool,
    utf8: bool,
) {
    let mut converted = Vec::new();
    let (text, n_cols): (&[u8], usize) = if utf8 {
        let Ok(s) = std::str::from_utf8(cell) else {
            out.extend_from_slice(cell);
            return;
        };
        let mut conversion = false;
        let chars: Vec<char> = s
            .chars()
            .map(|c| {
                if is_printable(c) {
                    c
                } else {
                    conversion = true;
                    '\u{fffd}'
                }
            })
            .collect();
        let n_cols: usize = chars.iter().map(|&c| char_width(c)).sum();
        if conversion || n_cols > width {
            // `wc_truncate`
            let mut cells = 0;
            let mut buf = [0; 4];
            for &c in &chars {
                let w = char_width(c);
                if cells + w > width {
                    break;
                }
                cells += w;
                converted.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
            (&converted, cells)
        } else {
            (cell, n_cols)
        }
    } else if cell.len() > width {
        (&cell[..width], width)
    } else {
        (cell, cell.len())
    };
    let n_spaces = width.saturating_sub(n_cols);
    let (start, end) = match align {
        Align::Left => (0, n_spaces),
        Align::Right => (n_spaces, 0),
    };
    let end = if no_right_pad { 0 } else { end };
    out.resize(out.len() + start, b' ');
    out.extend_from_slice(text);
    out.resize(out.len() + end, b' ');
}

/// `iswprint` の近似 (制御文字以外を表示可能とみなす)。
fn is_printable(c: char) -> bool {
    !c.is_control()
}

/// 表示可能な文字の幅 (`wcwidth`)。
fn char_width(c: char) -> usize {
    c.width().unwrap_or(1)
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

    fn aligned(cell: &[u8], width: usize, a: Align, last: bool, utf8: bool) -> Vec<u8> {
        let mut out = Vec::new();
        ambsalign(&mut out, cell, width, a, last, utf8);
        out
    }

    #[test]
    fn alignment() {
        assert_eq!(aligned(b"ab", 4, Align::Left, false, false), b"ab  ");
        assert_eq!(aligned(b"ab", 4, Align::Left, true, false), b"ab");
        assert_eq!(aligned(b"ab", 4, Align::Right, true, false), b"  ab");
        assert_eq!(
            aligned("日本".as_bytes(), 5, Align::Right, false, true),
            " 日本".as_bytes()
        );
        assert_eq!(
            aligned("日本".as_bytes(), 6, Align::Right, false, false),
            "日本".as_bytes()
        );
        // 不正な UTF-8 は揃えない
        assert_eq!(aligned(b"a\xff", 5, Align::Right, false, true), b"a\xff");
        // 表示できない文字は U+FFFD にして、幅を超える分を切り詰める
        assert_eq!(
            aligned("a\u{85}b".as_bytes(), 2, Align::Left, false, true),
            "a\u{fffd}".as_bytes()
        );
    }
}
