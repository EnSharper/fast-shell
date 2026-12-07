//! UTF-8 ロケールでの文字の区切り (GNU の `mbuiter` / `mbslen` が glibc の `mbrtoc32` で
//! 区切るのと同じ)。
//!
//! glibc の UTF-8 は 6 バイトまでの並び (U+7FFFFFFF まで) を 1 文字とし、冗長な表現
//! (`\xC0\x80` 等) とサロゲート (U+D800〜U+DFFF) は不正とする。不正なバイトは 1 バイトで
//! 1 文字と数える。gnulib の反復子は `mbrtoc32` に終端の NUL を含めて渡すので、末尾で
//! 途切れた並びも不完全な 1 文字ではなく、不正なバイトの列になる。

/// `s` の先頭の文字のバイト数 (`s` は空でないこと)。
pub fn char_len(s: &[u8]) -> usize {
    let b0 = s[0];
    let (len, min, init) = match b0 {
        0x00..=0x7f => return 1,
        0xc2..=0xdf => (2, 0x80, u32::from(b0 & 0x1f)),
        0xe0..=0xef => (3, 0x800, u32::from(b0 & 0x0f)),
        0xf0..=0xf7 => (4, 0x1_0000, u32::from(b0 & 0x07)),
        0xf8..=0xfb => (5, 0x20_0000, u32::from(b0 & 0x03)),
        0xfc..=0xfd => (6, 0x400_0000, u32::from(b0 & 0x01)),
        _ => return 1,
    };
    if s.len() < len {
        return 1;
    }
    let mut v = init;
    for &b in &s[1..len] {
        if b & 0xc0 != 0x80 {
            return 1;
        }
        v = (v << 6) | u32::from(b & 0x3f);
    }
    if v < min || (0xd800..=0xdfff).contains(&v) {
        return 1;
    }
    len
}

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
