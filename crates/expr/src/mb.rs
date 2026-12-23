//! UTF-8 ロケールでの文字の区切り (GNU の `mbuiter` / `mbslen` が glibc の `mbrtoc32` で
//! 区切るのと同じ)。
//!
//! 文字の規則は [`fsh_common::mbchar`]。不正なバイトは 1 バイトで 1 文字と数える。gnulib の反復子は
//! `mbrtoc32` に終端の NUL を含めて渡すので、末尾で途切れた並びも不完全な 1 文字ではなく、不正な
//! バイトの列になる。

use fsh_common::mbchar::char_len;

/// 文字ごとのバイト列を返す反復子。
pub fn chars(s: &[u8]) -> Chars<'_> {
    Chars { rest: s }
}

pub struct Chars<'a> {
    rest: &'a [u8],
}

impl<'a> Iterator for Chars<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        if self.rest.is_empty() {
            return None;
        }
        let (c, rest) = self.rest.split_at(char_len(self.rest));
        self.rest = rest;
        Some(c)
    }
}

/// 文字数 (GNU の `mbslen`)。
pub fn count(s: &[u8]) -> usize {
    if s.is_ascii() {
        return s.len();
    }
    chars(s).count()
}

/// 先頭の `ofs` バイトの中で始まる文字の数 (GNU expr の `mbs_offset_to_chars`)。
pub fn offset_to_chars(s: &[u8], ofs: usize) -> usize {
    let mut pos = 0;
    let mut n = 0;
    for c in chars(s) {
        if pos >= ofs {
            break;
        }
        pos += c.len();
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths() {
        for (s, want) in [
            (&b"abc"[..], 3),
            (b"\xce\xb1bc", 3),
            (b"\xed\xa0\x80", 3),
            (b"\xf4\x90\x80\x80", 1),
            (b"\xf8\x88\x80\x80\x80", 1),
            (b"\xfc\x84\x80\x80\x80\x80", 1),
            (b"\xc0\x80", 2),
            (b"\xe0\x80\x80", 3),
            (b"\xe2\x9d", 2),
            (b"\xf0\x9f\x98", 3),
            (b"\xff\xfe", 2),
        ] {
            assert_eq!(count(s), want, "{s:?}");
        }
        assert_eq!(offset_to_chars(b"\xe2\x9d\xa7xyz", 4), 2);
        assert_eq!(offset_to_chars(b"\xe2\x9d\xa7xyz", 1), 1);
        assert_eq!(offset_to_chars(b"abc", 0), 0);
    }
}
