//! 並べ替えのキー (GNU sort の `struct keyfield`) と、行の中のキーの位置の計算。
//!
//! 文字の分類は C ロケールの規則で行う (glibc の C.UTF-8 も 0x80 以上のバイトの分類は
//! C と同じ)。

// フィールドを区切る空白 (GNU の `blanks` 表) は `field_sep` (`isblank` と改行)
use fsh_common::ctype::field_sep;

/// `-d` / `-i` で無視する文字の種類 (GNU の `key->ignore`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ignore {
    None,
    /// `-d`: 英数字と空白以外を無視する (`nondictionary`)。
    NonDictionary,
    /// `-i`: 表示できない文字を無視する (`nonprinting`)。
    NonPrinting,
}

/// 並べ替えのキー。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    /// 開始フィールド (0 始まり)。`usize::MAX` なら行の先頭から。
    pub sword: usize,
    /// 開始フィールドの中で読み飛ばす文字数。
    pub schar: usize,
    /// 終了フィールド (0 始まり)。`usize::MAX` なら行末まで。
    pub eword: usize,
    /// 終了フィールドの中の文字数 (0 ならフィールドの終わりまで)。
    pub echar: usize,
    pub ignore: Ignore,
    /// `-f`: 小文字を大文字に変換して比べる。
    pub translate: bool,
    /// 開始位置を求めるときに先頭の空白を読み飛ばす。
    pub skipsblanks: bool,
    /// 終了位置を求めるときに先頭の空白を読み飛ばす。
    pub skipeblanks: bool,
    pub numeric: bool,
    pub general_numeric: bool,
    pub human_numeric: bool,
    pub month: bool,
    pub random: bool,
    pub version: bool,
    pub reverse: bool,
    /// 旧形式 (`+POS1 -POS2`) で指定された。
    pub traditional_used: bool,
}

/// `-b` がどちらの位置の空白を読み飛ばすか (GNU の `enum blanktype`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlankType {
    Start,
    End,
    Both,
}

impl Key {
    /// GNU の `key_init`。
    pub const fn new() -> Key {
        Key {
            sword: 0,
            schar: 0,
            eword: usize::MAX,
            echar: 0,
            ignore: Ignore::None,
            translate: false,
            skipsblanks: false,
            skipeblanks: false,
            numeric: false,
            general_numeric: false,
            human_numeric: false,
            month: false,
            random: false,
            version: false,
            reverse: false,
            traditional_used: false,
        }
    }

    /// 数値として比べるキーか (GNU の `key_numeric`)。
    pub fn is_numeric(&self) -> bool {
        self.numeric || self.general_numeric || self.human_numeric
    }

    /// テキスト以外として比べるキーか (数値・月・乱数・バージョン番号)。
    pub fn is_special(&self) -> bool {
        self.is_numeric() || self.month || self.random || self.version
    }

    /// 並べ替えの指定が何も無いか (GNU の `default_key_compare`。`reverse` は見ない)。
    pub fn is_default_compare(&self) -> bool {
        !(self.ignore != Ignore::None
            || self.translate
            || self.skipsblanks
            || self.skipeblanks
            || self.is_numeric()
            || self.month
            || self.version
            || self.random)
    }

    /// 並べ替えの指定 (`bdfgiMhnRrV`) を `s` から読む (GNU の `set_ordering`)。
    /// 指定でない最初の文字の位置を返す。
    pub fn set_ordering(&mut self, s: &[u8], blanktype: BlankType) -> usize {
        for (i, &c) in s.iter().enumerate() {
            match c {
                b'b' => {
                    if blanktype != BlankType::End {
                        self.skipsblanks = true;
                    }
                    if blanktype != BlankType::Start {
                        self.skipeblanks = true;
                    }
                }
                b'd' => self.ignore = Ignore::NonDictionary,
                b'f' => self.translate = true,
                b'g' => self.general_numeric = true,
                b'h' => self.human_numeric = true,
                // -d は -i を含むので、-i で -d を上書きしない
                b'i' => {
                    if self.ignore == Ignore::None {
                        self.ignore = Ignore::NonPrinting;
                    }
                }
                b'M' => self.month = true,
                b'n' => self.numeric = true,
                b'R' => self.random = true,
                b'r' => self.reverse = true,
                b'V' => self.version = true,
                _ => return i,
            }
        }
        s.len()
    }

    /// 指定を短いオプションの文字の並びにする (GNU の `key_to_opts`)。
    pub fn to_opts(self) -> String {
        let mut opts = String::new();
        if self.skipsblanks || self.skipeblanks {
            opts.push('b');
        }
        if self.ignore == Ignore::NonDictionary {
            opts.push('d');
        }
        if self.translate {
            opts.push('f');
        }
        if self.general_numeric {
            opts.push('g');
        }
        if self.human_numeric {
            opts.push('h');
        }
        if self.ignore == Ignore::NonPrinting {
            opts.push('i');
        }
        if self.month {
            opts.push('M');
        }
        if self.numeric {
            opts.push('n');
        }
        if self.random {
            opts.push('R');
        }
        if self.reverse {
            opts.push('r');
        }
        if self.version {
            opts.push('V');
        }
        opts
    }
}

/// `-i` で無視する文字か (`! isprint`)。
#[inline]
pub fn is_nonprinting(c: u8) -> bool {
    !(0x20..0x7f).contains(&c)
}

/// `-d` で無視する文字か (`! isalnum && ! blank`)。
#[inline]
pub fn is_nondictionary(c: u8) -> bool {
    !c.is_ascii_alphanumeric() && !field_sep(c)
}

impl Ignore {
    #[inline]
    pub fn ignores(self, c: u8) -> bool {
        match self {
            Ignore::None => false,
            Ignore::NonDictionary => is_nondictionary(c),
            Ignore::NonPrinting => is_nonprinting(c),
        }
    }
}

/// フィールドの区切り (`-t`)。`None` なら空白から非空白への境目で区切る。
pub type Tab = Option<u8>;

/// 行の中でフィールドの先頭を探す位置。
///
/// GNU の `begfield`・`limfield` は毎回行の先頭からフィールドを数える。前に数えた続きから
/// 数えるので、キーを順に調べる間は行を 1 度走査するだけで済む。
pub struct Fields<'l> {
    line: &'l [u8],
    tab: Tab,
    /// `ptr` までに読み飛ばしたフィールドの数。
    skipped: usize,
    ptr: usize,
}

impl<'l> Fields<'l> {
    /// `line` は行末の区切りを含まない。
    #[inline]
    pub fn new(line: &'l [u8], tab: Tab) -> Self {
        Fields {
            line,
            tab,
            skipped: 0,
            ptr: 0,
        }
    }

    /// 先頭の `n` 個のフィールドと、それぞれの直後の区切りを読み飛ばした位置 (`-t` が無ければ、
    /// 区切りの空白は次のフィールドに含める)。
    #[inline]
    fn skip(&mut self, n: usize) -> usize {
        if n < self.skipped {
            (self.skipped, self.ptr) = (0, 0);
        }
        let (line, lim) = (self.line, self.line.len());
        let mut ptr = self.ptr;
        let mut left = n - self.skipped;
        match self.tab {
            Some(t) => {
                while ptr < lim && left > 0 {
                    left -= 1;
                    ptr = memchr::memchr(t, &line[ptr..]).map_or(lim, |p| ptr + p + 1);
                }
            }
            None => {
                while ptr < lim && left > 0 {
                    left -= 1;
                    while ptr < lim && field_sep(line[ptr]) {
                        ptr += 1;
                    }
                    while ptr < lim && !field_sep(line[ptr]) {
                        ptr += 1;
                    }
                }
            }
        }
        (self.skipped, self.ptr) = (n, ptr);
        ptr
    }

    /// キーの開始位置 (GNU の `begfield`)。
    #[inline]
    fn begin(&mut self, key: &Key) -> usize {
        let lim = self.line.len();
        let mut ptr = self.skip(key.sword);
        if key.skipsblanks {
            while ptr < lim && field_sep(self.line[ptr]) {
                ptr += 1;
            }
        }
        lim.min(ptr.saturating_add(key.schar))
    }

    /// キーの終了位置 (直後の位置。GNU の `limfield`)。
    #[inline]
    fn end(&mut self, key: &Key) -> usize {
        let lim = self.line.len();
        if key.echar != 0 {
            let mut ptr = self.skip(key.eword);
            if key.skipeblanks {
                while ptr < lim && field_sep(self.line[ptr]) {
                    ptr += 1;
                }
            }
            return lim.min(ptr.saturating_add(key.echar));
        }
        let Some(t) = self.tab else {
            return self.skip(key.eword + 1);
        };
        // 区切りの手前まで。次のフィールドの先頭も分かる
        let ptr = self.skip(key.eword);
        let len = memchr::memchr(t, &self.line[ptr..]);
        self.skipped = key.eword + 1;
        self.ptr = len.map_or(lim, |n| ptr + n + 1);
        len.map_or(lim, |n| ptr + n)
    }

    /// キーの範囲 `(開始, 終了)` を求める (終了が開始より前なら開始と同じにする前の値)。
    ///
    /// GNU の `fillbuf` が最初のキーについて行う計算と、`keycompare` が 2 番目以降のキーについて
    /// 行う計算を合わせたもの。
    #[inline]
    pub fn bounds(&mut self, key: &Key) -> (usize, usize) {
        let beg = (key.sword != usize::MAX).then(|| self.begin(key));
        let lim = if key.eword == usize::MAX {
            self.line.len()
        } else {
            self.end(key)
        };
        let beg = beg.unwrap_or_else(|| {
            if !key.skipsblanks {
                return 0;
            }
            // 最初のキーでは行末まで、2 番目以降のキーでは終了位置まで読み飛ばすが、
            // 終了位置より後ろになった場合はどちらも空のキーになるので結果は同じ
            let blanks = self.line[..lim].iter().take_while(|&&c| field_sep(c));
            blanks.count()
        });
        (beg, lim)
    }
}

/// 行 `line` (行末の区切りを含まない) の中で、キーの開始位置を返す (GNU の `begfield`)。
pub fn begfield(line: &[u8], key: &Key, tab: Tab) -> usize {
    Fields::new(line, tab).begin(key)
}

/// 行 `line` の中で、キーの終了位置 (直後の位置) を返す (GNU の `limfield`)。
pub fn limfield(line: &[u8], key: &Key, tab: Tab) -> usize {
    Fields::new(line, tab).end(key)
}

/// 行の中の 1 つのキーの範囲 ([`Fields::bounds`])。
#[inline]
pub fn key_bounds(line: &[u8], key: &Key, tab: Tab) -> (usize, usize) {
    Fields::new(line, tab).bounds(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(sword: usize, schar: usize, eword: usize, echar: usize) -> Key {
        Key {
            sword,
            schar,
            eword,
            echar,
            ..Key::new()
        }
    }

    #[test]
    fn fields_with_blanks() {
        let line = b"  ab  cd ef";
        // -k2,2 → sword 1, eword 1
        let k = key(1, 0, 1, 0);
        assert_eq!(begfield(line, &k, None), 4);
        assert_eq!(limfield(line, &k, None), 8);
        // -k2b,2
        let k = Key {
            skipsblanks: true,
            ..k
        };
        assert_eq!(begfield(line, &k, None), 6);
    }

    #[test]
    fn fields_with_tab() {
        let line = b"a,b,,c";
        let k = key(2, 0, 2, 0);
        assert_eq!(begfield(line, &k, Some(b',')), 4);
        assert_eq!(limfield(line, &k, Some(b',')), 4);
        let k = key(1, 0, 1, 1);
        assert_eq!(limfield(line, &k, Some(b',')), 3);
        let k = key(5, 0, 6, 0);
        assert_eq!(begfield(line, &k, Some(b',')), 6);
        assert_eq!(limfield(line, &k, Some(b',')), 6);
    }

    /// 続けて求めても、行の先頭から 1 つずつ求めても、キーの範囲は変わらない。
    #[test]
    fn bounds_do_not_depend_on_previous_keys() {
        let lines: [&[u8]; 8] = [
            b"",
            b",",
            b"a",
            b"a,b,,c",
            b"a,b,,c,",
            b"  ab  cd ef",
            b" , a b, ",
            b"  ",
        ];
        let mut keys = Vec::new();
        for i in 0..5 * 3 * 6 * 3 * 4 {
            let last = i / 15 % 6;
            keys.push(Key {
                skipsblanks: i / 270 % 2 == 1,
                skipeblanks: i / 540 == 1,
                ..key(
                    i % 5,
                    i / 5 % 3,
                    if last == 5 { usize::MAX } else { last },
                    i / 90 % 3,
                )
            });
        }
        for line in lines {
            for tab in [None, Some(b',')] {
                for a in keys.iter().step_by(7) {
                    let mut fields = Fields::new(line, tab);
                    fields.bounds(a);
                    let state = (fields.skipped, fields.ptr);
                    for b in &keys {
                        (fields.skipped, fields.ptr) = state;
                        let want = key_bounds(line, b, tab);
                        assert_eq!(fields.bounds(b), want, "{line:?} {tab:?} {a:?} {b:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn opts_round_trip() {
        let mut k = Key::new();
        assert_eq!(k.set_ordering(b"nrbx", BlankType::Both), 3);
        assert_eq!(k.to_opts(), "bnr");
        let mut k = Key::new();
        k.set_ordering(b"di", BlankType::Start);
        assert_eq!(k.ignore, Ignore::NonDictionary);
    }
}
