//! UTF-8 のロケールでの文字の区切り (glibc の `mbrtowc`・`mbrtoc32`)。
//!
//! glibc の UTF-8 は、Unicode の範囲 (U+10FFFF まで) を超える並びも、古い形式の 5・6 バイトを
//! 含めて U+7FFFFFFF まで 1 文字とする。冗長な表現 (`\xC0\x80` 等) とサロゲート (U+D800〜U+DFFF) は
//! 不正とする。`std::str::from_utf8` は U+10FFFF を超える並びを不正とするので、文字数や表示幅を
//! GNU に合わせる処理では使わない。
//!
//! U+10FFFF を超える文字は `char` にできないため、値は `u32` で返す。glibc (C.UTF-8) では、これらの
//! 文字はどの文字の種類 (`iswalpha`・`iswprint`・`iswcntrl` 等) にも当たらず、`wcwidth` は -1、
//! `towupper`・`towlower` は同じ値を返す。

/// [`decode`] の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decoded {
    /// 文字の値と長さ (バイト)。
    Char(u32, usize),
    /// 不正な並び (`(size_t) -1`。GNU の多くの処理は先頭の 1 バイトだけを読み飛ばす)。
    Invalid,
    /// 末尾で途切れている (`(size_t) -2`)。glibc と同じく、途切れるまでの全部が継続バイトなら、
    /// 続きがあっても冗長な表現やサロゲートにしかならない並び (`\xE0\x80` 等) もこれになる。
    Incomplete,
}

/// `s` の先頭の 1 文字を読む (初期状態からの `mbrtowc (&wc, s, s.len(), &mbstate)`)。
///
/// NUL は長さ 1 の文字とする (`mbrtowc` は 0 を返す)。
///
/// # Panics
///
/// `s` が空の場合。
#[inline]
pub fn decode(s: &[u8]) -> Decoded {
    let lead = s[0];
    let (len, min, init) = match lead {
        0x00..=0x7f => return Decoded::Char(u32::from(lead), 1),
        0xc2..=0xdf => (2, 0x80, lead & 0x1f),
        0xe0..=0xef => (3, 0x800, lead & 0x0f),
        0xf0..=0xf7 => (4, 0x1_0000, lead & 0x07),
        0xf8..=0xfb => (5, 0x20_0000, lead & 0x03),
        0xfc..=0xfd => (6, 0x400_0000, lead & 0x01),
        _ => return Decoded::Invalid,
    };
    let mut value = u32::from(init);
    for k in 1..len {
        match s.get(k) {
            Some(&b) if b & 0xc0 == 0x80 => value = (value << 6) | u32::from(b & 0x3f),
            Some(_) => return Decoded::Invalid,
            None => return Decoded::Incomplete,
        }
    }
    if value < min || (0xd800..=0xdfff).contains(&value) {
        return Decoded::Invalid;
    }
    Decoded::Char(value, len)
}

/// `s` の先頭の 1 文字の値と長さ。不正か、末尾で途切れていれば `None`。
///
/// gnulib の `mbuiter` 等のように、終端の NUL を含めて `mbrtoc32` に渡す処理では、途切れた並びも
/// 不正になる (この関数と同じ)。
///
/// # Panics
///
/// `s` が空の場合。
#[inline]
pub fn decode_complete(s: &[u8]) -> Option<(u32, usize)> {
    match decode(s) {
        Decoded::Char(c, len) => Some((c, len)),
        Decoded::Invalid | Decoded::Incomplete => None,
    }
}

/// `s` の先頭の文字のバイト数。不正か、末尾で途切れていれば 1。
///
/// # Panics
///
/// `s` が空の場合。
#[inline]
pub fn char_len(s: &[u8]) -> usize {
    decode_complete(s).map_or(1, |(_, len)| len)
}

/// 制御文字か (glibc の `iswcntrl`)。C0・C1 の制御文字と、行・段落の区切り (U+2028・U+2029)。
#[inline]
pub fn is_cntrl(c: u32) -> bool {
    matches!(c, 0..=0x1f | 0x7f..=0x9f | 0x2028 | 0x2029)
}

/// 表示できる文字か (glibc の `iswprint`。`wcwidth` が 0 以上になることと同じ)。
///
/// 制御文字 ([`is_cntrl`])・非文字 (U+FDD0〜U+FDEF と、U+FFFF など各面の末尾の 2 つ)・U+10FFFF を超える
/// 文字は表示できない。未割り当ての文字は、glibc では表示できないが、割り当ての表を持たずに表示できると
/// する (割り当ては Unicode の版で変わる)。サロゲートは [`decode`] が返さないので区別しない。
#[inline]
pub fn is_print(c: u32) -> bool {
    !(is_cntrl(c) || matches!(c, 0xfdd0..=0xfdef) || c & 0xfffe == 0xfffe || c > 0x10_ffff)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// glibc 2.39 の C.UTF-8 の `mbrtowc` で確かめた結果。
    #[test]
    fn same_as_glibc() {
        use Decoded::{Char, Incomplete, Invalid};
        let cases: &[(&[u8], Decoded)] = &[
            (b"\0", Char(0, 1)),
            (b"ab", Char(0x61, 1)),
            (b"\xc2\x80", Char(0x80, 2)),
            (b"\xce\xb1x", Char(0x3b1, 2)),
            (b"\xe0\xa0\x80", Char(0x800, 3)),
            (b"\xee\x80\x80", Char(0xe000, 3)),
            (b"\xef\xbf\xbf", Char(0xffff, 3)),
            (b"\xf0\x90\x80\x80", Char(0x1_0000, 4)),
            (b"\xf4\x8f\xbf\xbf", Char(0x10_ffff, 4)),
            // Unicode の範囲を超える文字
            (b"\xf4\x90\x80\x80", Char(0x11_0000, 4)),
            (b"\xf7\xbf\xbf\xbf", Char(0x1f_ffff, 4)),
            (b"\xf8\x88\x80\x80\x80", Char(0x20_0000, 5)),
            (b"\xfb\xbf\xbf\xbf\xbf", Char(0x3ff_ffff, 5)),
            (b"\xfc\x84\x80\x80\x80\x80", Char(0x400_0000, 6)),
            (b"\xfd\xbf\xbf\xbf\xbf\xbf", Char(0x7fff_ffff, 6)),
            // サロゲート
            (b"\xed\xa0\x80", Invalid),
            (b"\xed\xbf\xbf", Invalid),
            // 冗長な表現
            (b"\xc0\x80", Invalid),
            (b"\xc1\xbf", Invalid),
            (b"\xe0\x9f\xbf", Invalid),
            (b"\xf0\x8f\xbf\xbf", Invalid),
            (b"\xf8\x87\xbf\xbf\xbf", Invalid),
            (b"\xfc\x83\xbf\xbf\xbf\xbf", Invalid),
            // 先頭にならないバイトと、継続バイトでないバイト
            (b"\x80", Invalid),
            (b"\xfe", Invalid),
            (b"\xff", Invalid),
            (b"\xe2\x82x", Invalid),
            (b"\xe0\x80x", Invalid),
            // 末尾で途切れた並び
            (b"\xc3", Incomplete),
            (b"\xe2\x82", Incomplete),
            (b"\xe0\x80", Incomplete),
            (b"\xed\xa0", Incomplete),
            (b"\xf0\x80", Incomplete),
            (b"\xf4\x90\x80", Incomplete),
            (b"\xf8\x80", Incomplete),
            (b"\xfc\x84\x80\x80\x80", Incomplete),
        ];
        for &(s, want) in cases {
            assert_eq!(decode(s), want, "{s:x?}");
        }
        assert_eq!(char_len(b"\xf4\x90\x80\x80"), 4);
        assert_eq!(char_len(b"\xf4\x90\x80"), 1);
        assert_eq!(char_len(b"\xff"), 1);
    }

    /// glibc 2.39 の C.UTF-8 の `iswcntrl`・`iswprint` で確かめた結果。
    #[test]
    fn classes() {
        // (文字, 制御文字か, 表示できるか)
        for (c, cntrl, print) in [
            (0, true, false),
            (0x1f, true, false),
            (0x20, false, true),
            (0x7e, false, true),
            (0x7f, true, false),
            (0x9f, true, false),
            (0xa0, false, true),
            (0xad, false, true),
            (0x200b, false, true),
            (0x2027, false, true),
            (0x2028, true, false),
            (0x2029, true, false),
            (0x202a, false, true),
            (0xe000, false, true),
            (0xfdcf, false, true),
            (0xfdd0, false, false),
            (0xfdef, false, false),
            (0xfdf0, false, true),
            (0xfeff, false, true),
            (0xfffd, false, true),
            (0xfffe, false, false),
            (0xffff, false, false),
            (0x1_fffe, false, false),
            (0x10_fffd, false, true),
            (0x10_ffff, false, false),
            (0x11_0000, false, false),
            (0x7fff_ffff, false, false),
        ] {
            assert_eq!((is_cntrl(c), is_print(c)), (cntrl, print), "{c:x}");
        }
    }

    /// Unicode の範囲では `char` の符号化と同じ。
    #[test]
    fn round_trip() {
        let mut buf = [0; 4];
        for c in (0..0x3000)
            .chain(0xd700..0x1_0100)
            .chain(0x10_ff00..=0x10_ffff)
        {
            if let Some(ch) = char::from_u32(c) {
                let s = ch.encode_utf8(&mut buf).as_bytes();
                assert_eq!(decode(s), Decoded::Char(c, s.len()), "{c:x}");
            }
        }
    }
}
