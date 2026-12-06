//! バイト集合・文字クラス・UTF-8 の判定。

/// 256 ビットのバイト集合。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct ByteSet([u64; 4]);

impl ByteSet {
    pub(super) fn insert(&mut self, b: u8) {
        self.0[usize::from(b >> 6)] |= 1 << (b & 63);
    }

    #[inline]
    pub(super) fn contains(&self, b: u8) -> bool {
        self.0[usize::from(b >> 6)] & (1 << (b & 63)) != 0
    }

    pub(super) fn all() -> Self {
        ByteSet([u64::MAX; 4])
    }

    pub(super) fn union(&mut self, other: &ByteSet) {
        for (a, b) in self.0.iter_mut().zip(other.0) {
            *a |= b;
        }
    }

    pub(super) fn negate(&mut self) {
        for a in &mut self.0 {
            *a = !*a;
        }
    }

    /// ASCII (0x00〜0x7f) の部分だけにする。
    pub(super) fn ascii_only(mut self) -> Self {
        self.0[2] = 0;
        self.0[3] = 0;
        self
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = u8> + '_ {
        (0..=255u8).filter(|&b| self.contains(b))
    }
}

/// 文字の述語 (`\w` `\s` と角括弧式の文字クラス)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pred {
    Word,
    Space,
    Alnum,
    Alpha,
    Blank,
    Cntrl,
    Digit,
    Graph,
    Lower,
    Print,
    Punct,
    Upper,
    XDigit,
}

impl Pred {
    /// 角括弧式の文字クラスの名前 (glibc の `build_charclass` が受け付けるもの)。
    pub(super) fn from_class_name(name: &[u8]) -> Option<Pred> {
        Some(match name {
            b"alnum" => Pred::Alnum,
            b"alpha" => Pred::Alpha,
            b"blank" => Pred::Blank,
            b"cntrl" => Pred::Cntrl,
            b"digit" => Pred::Digit,
            b"graph" => Pred::Graph,
            b"lower" => Pred::Lower,
            b"print" => Pred::Print,
            b"punct" => Pred::Punct,
            b"space" => Pred::Space,
            b"upper" => Pred::Upper,
            b"xdigit" => Pred::XDigit,
            _ => return None,
        })
    }

    /// 1 バイトの文字 (C ロケールの `isalpha` 等。0x80 以上はどのクラスにも属さない)。
    pub(super) fn matches_byte(self, b: u8) -> bool {
        match self {
            Pred::Word => is_ascii_word(b),
            Pred::Space => is_ascii_space(b),
            Pred::Alnum => b.is_ascii_alphanumeric(),
            Pred::Alpha => b.is_ascii_alphabetic(),
            Pred::Blank => b == b' ' || b == b'\t',
            Pred::Cntrl => b.is_ascii_control(),
            Pred::Digit => b.is_ascii_digit(),
            Pred::Graph => b.is_ascii_graphic(),
            Pred::Lower => b.is_ascii_lowercase(),
            Pred::Print => b.is_ascii_graphic() || b == b' ',
            Pred::Punct => b.is_ascii_punctuation(),
            Pred::Upper => b.is_ascii_uppercase(),
            Pred::XDigit => b.is_ascii_hexdigit(),
        }
    }

    /// 非 ASCII の文字の分類 (glibc の C.UTF-8 の `iswalpha` 等を Unicode の性質で近似する)。
    pub(super) fn matches_char(self, c: char) -> bool {
        match self {
            Pred::Word => is_word_char(c),
            Pred::Space => is_space_char(c),
            Pred::Alnum | Pred::Alpha => is_alpha_char(c),
            Pred::Blank => is_space_char(c) && !matches!(c, '\n'..='\r' | '\u{2028}' | '\u{2029}'),
            Pred::Cntrl => is_cntrl_char(c),
            Pred::Digit | Pred::XDigit => false,
            Pred::Graph => !is_cntrl_char(c) && !is_space_char(c),
            Pred::Lower => c.is_lowercase() || is_titlecase(c),
            Pred::Print => !is_cntrl_char(c),
            Pred::Punct => !is_cntrl_char(c) && !is_space_char(c) && !is_alpha_char(c),
            Pred::Upper => c.is_uppercase() || is_titlecase(c),
        }
    }
}

/// glibc の `iswcntrl` (Cc と行・段落の区切り)。
fn is_cntrl_char(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

/// タイトルケースの文字 (glibc は大文字かつ小文字とする)。
fn is_titlecase(c: char) -> bool {
    !c.is_uppercase()
        && !c.is_lowercase()
        && c.to_lowercase().ne(std::iter::once(c))
        && c.to_uppercase().ne(std::iter::once(c))
}

/// glibc の C.UTF-8 の `iswalpha` (英字と、ASCII 以外の 10 進数字。上付き数字・分数・
/// 丸数字等 (No) は含まない)。
fn is_alpha_char(c: char) -> bool {
    if c.is_alphabetic() {
        return true;
    }
    c.is_numeric()
        && !c.is_ascii()
        && !matches!(
            u32::from(c),
            0xb2 | 0xb3
                | 0xb9
                | 0xbc..=0xbe
                | 0x9f4..=0x9f9
                | 0xbf0..=0xbf2
                | 0xf2a..=0xf33
                | 0x1369..=0x137c
                | 0x2070..=0x209f
                | 0x2150..=0x218f
                | 0x2460..=0x24ff
                | 0x2776..=0x2793
                | 0x2cfd
                | 0x3192..=0x3195
                | 0x3220..=0x3229
                | 0x3248..=0x324f
                | 0x3251..=0x325f
                | 0x3280..=0x3289
                | 0x32b1..=0x32bf
                | 0x10107..=0x10133
        )
}

/// glibc の `iswalnum (c) || c == '_'`。
pub(super) fn is_word_char(c: char) -> bool {
    c == '_' || c.is_ascii_alphanumeric() || (!c.is_ascii() && is_alpha_char(c))
}

/// glibc の C.UTF-8 の `iswspace` (改行しない空白 U+00A0 等は含まない)。
fn is_space_char(c: char) -> bool {
    matches!(
        c,
        '\t'..='\r'
            | ' '
            | '\u{1680}'
            | '\u{2000}'..='\u{2006}'
            | '\u{2008}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

#[inline]
pub(super) fn is_ascii_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_ascii_space(b: u8) -> bool {
    matches!(b, b'\t'..=b'\r' | b' ')
}

/// 文字単位の角括弧式 (UTF-8 の文字単位の方式)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Class {
    /// ASCII の文字の集合 (否定を適用済み)。
    pub(super) ascii: ByteSet,
    /// 非 ASCII の文字の範囲。
    pub(super) ranges: Vec<(u32, u32)>,
    pub(super) preds: Vec<Pred>,
    pub(super) negate: bool,
}

impl Class {
    pub(super) fn matches(&self, c: char) -> bool {
        if c.is_ascii() {
            return self.ascii.contains(c as u8);
        }
        let cp = u32::from(c);
        let hit = self.ranges.iter().any(|&(lo, hi)| lo <= cp && cp <= hi)
            || self.preds.iter().any(|&p| p.matches_char(c));
        hit != self.negate
    }
}

/// glibc の `OP_UTF8_PERIOD` の判定。一致したときの長さを返す。`dot` は `.` が一致する
/// ASCII の文字 (構文により改行または NUL を除く)。
pub(super) fn utf8_period(hay: &[u8], pos: usize, dot: &ByteSet) -> Option<usize> {
    let c = hay[pos];
    if c < 0x80 {
        return dot.contains(c).then_some(1);
    }
    if c < 0xc2 || pos + 2 > hay.len() {
        return None;
    }
    let d = hay[pos + 1];
    let len = match c {
        0xc2..=0xdf => return (0x80..=0xbf).contains(&d).then_some(2),
        0xe0..=0xef if c == 0xe0 && d < 0xa0 => return None,
        0xe0..=0xef => 3,
        0xf0..=0xf7 if c == 0xf0 && d < 0x90 => return None,
        0xf0..=0xf7 => 4,
        0xf8..=0xfb if c == 0xf8 && d < 0x88 => return None,
        0xf8..=0xfb => 5,
        0xfc..=0xfd if c == 0xfc && d < 0x84 => return None,
        0xfc..=0xfd => 6,
        _ => return None,
    };
    if pos + len > hay.len() {
        return None;
    }
    hay[pos + 1..pos + len]
        .iter()
        .all(|b| (0x80..=0xbf).contains(b))
        .then_some(len)
}

/// 位置 `pos` の文字を UTF-8 として解釈する。不正なバイトなら `None`。
#[inline]
pub(super) fn decode(hay: &[u8], pos: usize) -> Option<(char, usize)> {
    let b = hay[pos];
    let len = match b {
        0x00..=0x7f => return Some((char::from(b), 1)),
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return None,
    };
    let bytes = hay.get(pos..pos + len)?;
    let s = std::str::from_utf8(bytes).ok()?;
    s.chars().next().map(|c| (c, len))
}

/// 位置 `pos` の直前で終わる文字。不正なバイトなら `None`。
pub(super) fn decode_before(hay: &[u8], pos: usize) -> Option<char> {
    for len in 1..=4.min(pos) {
        let start = pos - len;
        if let Some((c, n)) = decode(hay, start) {
            if n == len {
                return Some(c);
            }
        }
        if hay[start] & 0xc0 != 0x80 {
            break;
        }
    }
    None
}

/// 位置 `pos` が文字の途中 (正しい UTF-8 の文字の 2 バイト目以降) でないか。
/// `pos == hay.len()` (末尾) は境界とみなす。
pub(super) fn is_char_boundary(hay: &[u8], pos: usize) -> bool {
    let Some(&b) = hay.get(pos) else {
        return true;
    };
    if b & 0xc0 != 0x80 {
        return true;
    }
    for back in 1..=3.min(pos) {
        let start = pos - back;
        if hay[start] & 0xc0 != 0x80 {
            return !decode(hay, start).is_some_and(|(_, n)| n > back);
        }
    }
    true
}
