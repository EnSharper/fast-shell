//! 文字列の表示幅と桁揃え (gnulib の `mbswidth.c` と `mbsalign.c`)。
//!
//! | gnulib | このモジュール |
//! |---|---|
//! | `mbswidth (s, 0)` | [`mbswidth`] |
//! | `ambsalign (s, &width, align, flags)` | [`ambsalign`] (戻り値が書き戻された `*width`。失敗 (`NULL`) は `None`) |
//! | `mbsalign (s, dest, size, &width, align, flags)` の戻り値 (必要なバイト数) | [`ambsalign`] の前後の `out` の長さの差 |
//! | `MBS_ALIGN_LEFT` 等 / `MBA_NO_RIGHT_PAD` 等 | [`Align`] / [`NO_RIGHT_PAD`] 等の定数 |
//!
//! ロケールは UTF-8 かそれ以外 (C ロケールと同じ 1 バイト 1 文字) かだけを区別し、呼び出し側が
//! `utf8` で渡す ([`crate::locale::ctype_is_utf8`] で判定する)。文字の幅 (`wcwidth`) は `unicode-width` で求める。

use unicode_width::UnicodeWidthChar;

use crate::mbchar::{decode, decode_complete, is_cntrl, is_print, Decoded};

/// `s` の表示幅。
///
/// UTF-8 ロケールでは文字ごとの幅 (`wcwidth`) を足す。不正なバイトと、末尾の途中で切れた文字は
/// 1 桁。表示できない文字は、制御文字なら 0 桁、それ以外は 1 桁 (文字の区切りと種類は
/// [`crate::mbchar`])。それ以外のロケールでは、表示可能な ASCII と 0x80 以上のバイトを 1 桁、
/// 制御文字を 0 桁と数える (C ロケールの `isprint`・`iscntrl`)。
///
/// `s` は NUL を含まない前提 (gnulib は C 文字列として扱い、NUL より後を見ない)。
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
            Decoded::Char(cp, len) => {
                let w = match char::from_u32(cp) {
                    _ if is_cntrl(cp) => 0,
                    Some(ch) if is_print(cp) => char_width(ch) as i32,
                    // 表示できないが、制御文字でもない (非文字と U+10FFFF を超える文字)
                    _ => 1,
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

/// 桁揃えの向き (`mbs_align_t`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    /// `MBS_ALIGN_LEFT`。
    Left,
    /// `MBS_ALIGN_RIGHT`。
    Right,
    /// `MBS_ALIGN_CENTER` (余りの 1 桁は左に入れる)。
    Center,
}

/// 不正な文字列 (UTF-8 として不正) を、失敗にせず 1 バイト 1 桁として揃える
/// (`MBA_UNIBYTE_FALLBACK`)。
pub const UNIBYTE_FALLBACK: u32 = 0x0001;
/// ロケールによらず 1 バイト 1 桁として揃える (`MBA_UNIBYTE_ONLY`)。
pub const UNIBYTE_ONLY: u32 = 0x0002;
/// 左を空白で埋めない (`MBA_NO_LEFT_PAD`)。
pub const NO_LEFT_PAD: u32 = 0x0004;
/// 右を空白で埋めない (`MBA_NO_RIGHT_PAD`。表の最後の列など)。
pub const NO_RIGHT_PAD: u32 = 0x0008;

/// gnulib の `ambsalign (cell, &width, align, flags)`: `cell` を `width` 桁に揃えて `out` の
/// 末尾に追加し、使った桁数 (埋めた空白を除く。gnulib が `*width` に書き戻す値) を返す。
///
/// `flags` は [`UNIBYTE_FALLBACK`]・[`UNIBYTE_ONLY`]・[`NO_LEFT_PAD`]・[`NO_RIGHT_PAD`] の
/// 組み合わせ。UTF-8 ロケール (`utf8` が真で [`UNIBYTE_ONLY`] が無い) では、表示できない文字を
/// U+FFFD に置き換え、幅を超える分を文字の境界で切り詰める。それ以外ではバイト数を幅とし、
/// 超える分をバイト単位で切り詰める。
///
/// 書いたバイト数は `out` の長さの差で分かる (gnulib の `mbsalign` の戻り値。ls の
/// `abmon_init` はこれが `ABFORMAT_SIZE` 未満かを見る)。
///
/// `cell` は NUL を含まない前提 (gnulib は C 文字列として扱い、NUL より後を見ない)。
///
/// # Errors
///
/// UTF-8 ロケールで `cell` が UTF-8 として不正 (gnulib の `mbstowcs` が失敗する) で、
/// [`UNIBYTE_FALLBACK`] が無い場合は、何も書かずに `None` を返す (gnulib は `NULL` を返す。
/// df はその場合に揃えずにそのまま出す)。
pub fn ambsalign(
    out: &mut Vec<u8>,
    cell: &[u8],
    width: usize,
    align: Align,
    flags: u32,
    utf8: bool,
) -> Option<usize> {
    let mut converted = Vec::new();
    let wide = if utf8 && flags & UNIBYTE_ONLY == 0 {
        match to_printable(cell) {
            None if flags & UNIBYTE_FALLBACK == 0 => return None,
            wide => wide,
        }
    } else {
        None
    };
    let (text, n_cols): (&[u8], usize) = match wide {
        Some((chars, conversion)) => {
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
        }
        // `mbsalign_unibyte`
        None if cell.len() > width => (&cell[..width], width),
        None => (cell, cell.len()),
    };
    let n_spaces = width.saturating_sub(n_cols);
    let (start, end) = match align {
        Align::Left => (0, n_spaces),
        Align::Right => (n_spaces, 0),
        Align::Center => (n_spaces / 2 + n_spaces % 2, n_spaces / 2),
    };
    let start = if flags & NO_LEFT_PAD != 0 { 0 } else { start };
    let end = if flags & NO_RIGHT_PAD != 0 { 0 } else { end };
    out.resize(out.len() + start, b' ');
    out.extend_from_slice(text);
    out.resize(out.len() + end, b' ');
    Some(n_cols)
}

/// `s` を文字の並びにし (`mbstowcs`)、表示できない文字を U+FFFD に置き換える
/// (`wc_ensure_printable`)。置き換えたかも返す。UTF-8 として不正なら `None`。
fn to_printable(s: &[u8]) -> Option<(Vec<char>, bool)> {
    let mut chars = Vec::with_capacity(s.len());
    let mut conversion = false;
    let mut rest = s;
    while !rest.is_empty() {
        let (cp, len) = decode_complete(rest)?;
        match char::from_u32(cp).filter(|_| is_print(cp)) {
            Some(c) => chars.push(c),
            None => {
                chars.push('\u{fffd}');
                conversion = true;
            }
        }
        rest = &rest[len..];
    }
    Some((chars, conversion))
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
        // U+10FFFF を超える 1 文字は 1 桁、サロゲートは 1 バイト 1 桁
        assert_eq!(mbswidth(b"a\xf4\x90\x80\x80b", true), 3);
        assert_eq!(mbswidth(b"\xfd\xbf\xbf\xbf\xbf\xbf", true), 1);
        assert_eq!(mbswidth(b"\xed\xa0\x80", true), 3);
        assert_eq!(mbswidth(b"a\xe0\x80", true), 2);
        // 行・段落の区切りは制御文字 (0 桁)、非文字は表示できない文字 (1 桁)
        assert_eq!(mbswidth("a\u{2028}\u{2029}b".as_bytes(), true), 2);
        assert_eq!(mbswidth("\u{ffff}\u{fdd0}".as_bytes(), true), 2);
    }

    fn aligned(cell: &[u8], width: usize, a: Align, flags: u32, utf8: bool) -> Vec<u8> {
        let mut out = b"|".to_vec();
        let cols = ambsalign(&mut out, cell, width, a, flags, utf8);
        if cols.is_none() {
            assert_eq!(out, b"|", "失敗したら何も書かない");
        }
        out.remove(0);
        out
    }

    fn cols(cell: &[u8], width: usize, flags: u32, utf8: bool) -> Option<usize> {
        ambsalign(&mut Vec::new(), cell, width, Align::Left, flags, utf8)
    }

    #[test]
    fn alignment() {
        assert_eq!(aligned(b"ab", 4, Align::Left, 0, false), b"ab  ");
        assert_eq!(aligned(b"ab", 4, Align::Left, NO_RIGHT_PAD, false), b"ab");
        assert_eq!(
            aligned(b"ab", 4, Align::Right, NO_RIGHT_PAD, false),
            b"  ab"
        );
        assert_eq!(aligned(b"ab", 4, Align::Right, NO_LEFT_PAD, false), b"ab");
        assert_eq!(aligned(b"ab", 5, Align::Center, 0, false), b"  ab ");
        assert_eq!(aligned(b"ab", 5, Align::Center, NO_LEFT_PAD, false), b"ab ");
        assert_eq!(
            aligned("日本".as_bytes(), 5, Align::Right, 0, true),
            " 日本".as_bytes()
        );
        assert_eq!(
            aligned("日本".as_bytes(), 6, Align::Right, 0, false),
            "日本".as_bytes()
        );
        assert_eq!(
            aligned("日本".as_bytes(), 6, Align::Right, UNIBYTE_ONLY, true),
            "日本".as_bytes()
        );
        // 幅を超える分を切り詰める (UTF-8 では文字の境界、それ以外ではバイト単位)
        assert_eq!(
            aligned("日本".as_bytes(), 3, Align::Left, 0, true),
            "日 ".as_bytes()
        );
        assert_eq!(aligned(b"abcdef", 3, Align::Right, 0, false), b"abc");
        // 不正な UTF-8 は失敗する (UNIBYTE_FALLBACK ならバイト単位で揃える)
        assert_eq!(aligned(b"a\xff", 5, Align::Right, 0, true), b"");
        assert_eq!(
            aligned(b"a\xff", 5, Align::Right, UNIBYTE_FALLBACK, true),
            b"   a\xff"
        );
        assert_eq!(
            aligned(b"a\xffbc", 3, Align::Left, UNIBYTE_FALLBACK, true),
            b"a\xffb"
        );
        // 表示できない文字は U+FFFD にして、幅を超える分を切り詰める
        assert_eq!(
            aligned("a\u{85}b".as_bytes(), 2, Align::Left, 0, true),
            "a\u{fffd}".as_bytes()
        );
        // U+10FFFF を超える文字も同じ (不正ではないので揃える)
        assert_eq!(
            aligned(b"a\xf4\x90\x80\x80b", 5, Align::Right, 0, true),
            "  a\u{fffd}b".as_bytes()
        );
    }

    #[test]
    fn used_columns() {
        // gnulib が `*width` に書き戻す値 (埋めた空白を除く桁数)
        assert_eq!(cols(b"ab", 4, 0, false), Some(2));
        assert_eq!(cols(b"abcdef", 4, 0, false), Some(4));
        assert_eq!(cols("日本".as_bytes(), 10, 0, true), Some(4));
        assert_eq!(cols("日本".as_bytes(), 3, 0, true), Some(2));
        assert_eq!(cols("日本".as_bytes(), 10, 0, false), Some(6));
        assert_eq!(cols(b"", 3, 0, true), Some(0));
        assert_eq!(cols(b"\xff", 3, 0, true), None);
        assert_eq!(cols(b"\xff", 3, UNIBYTE_FALLBACK, true), Some(1));
        // ls の `abmon_init` と同じ使い方: 月名の幅の最大に揃うまで繰り返す
        let months = ["1月", "10月", "Jan"];
        let mut required = 12;
        loop {
            let cur = required;
            required = 0;
            for m in months {
                let w = cols(m.as_bytes(), cur, 0, true).unwrap();
                required = required.max(w);
            }
            if cur <= required {
                break;
            }
        }
        assert_eq!(required, 4);
    }
}
