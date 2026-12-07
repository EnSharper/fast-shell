//! `--exclude`・`--exclude-from` のパターン (gnulib の `exclude.c` を `EXCLUDE_WILDCARDS` だけで
//! 使った場合) と、その照合に使う `fnmatch` (フラグ無し)。
//!
//! - ワイルドカード (`?`・`*`・`[`) を含むパターンは `fnmatch` で、含まないパターンは
//!   `\` を取り除いた文字列との完全一致で照合する (gnulib のパターンの区画とハッシュの区画)。
//! - 名前全体のほか、`/` の後ろから始まる末尾の部分 (`a/b/c` なら `b/c`・`c`) とも照合する
//!   (`EXCLUDE_ANCHORED` が無い場合)。
//! - `fnmatch` にはフラグを渡さない (`FNM_PATHNAME`・`FNM_PERIOD` が無いので `*` は `/` や先頭の
//!   `.` にも一致する。`\` は次の文字をそのまま表す)。
//! - UTF-8 のロケールでは、glibc 2.39 の `fnmatch` と同じく、バイト単位で一致するか、名前と
//!   パターンがともに UTF-8 として正しく文字単位で一致すれば一致とする (`?` は 1 バイトにも
//!   1 文字にも一致する)。

use std::collections::HashSet;

/// 除外するパターンの集まり (gnulib の `struct exclude`)。
#[derive(Debug, Default)]
pub struct Exclude {
    /// ワイルドカードを含むパターン。
    patterns: Vec<Vec<u8>>,
    /// ワイルドカードを含まないパターン (`\` を取り除いたもの)。
    literals: HashSet<Vec<u8>>,
    utf8: bool,
}

impl Exclude {
    /// 空の集まり。`utf8` はロケールが UTF-8 か (`fnmatch` の照合の単位)。
    pub fn new(utf8: bool) -> Self {
        Exclude {
            utf8,
            ..Exclude::default()
        }
    }

    /// パターンが 1 つも無いか。
    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty() && self.literals.is_empty()
    }

    /// パターンを加える (`add_exclude (ex, pattern, EXCLUDE_WILDCARDS)`)。C の文字列として
    /// NUL より前だけを使う。
    pub fn add(&mut self, pattern: &[u8]) {
        let pattern = until_nul(pattern);
        if has_wildcards(pattern) {
            self.patterns.push(pattern.to_vec());
        } else {
            self.literals.insert(unescape(pattern));
        }
    }

    /// ファイルの内容 (`add_exclude_fp` が読んだもの) の各行をパターンとして加える。行末の
    /// 空白を除き、空の行は無視する。
    pub fn add_lines(&mut self, data: &[u8]) {
        for line in data.split(|&c| c == b'\n') {
            let mut end = line.len();
            while end > 0 && is_space(line[end - 1]) {
                end -= 1;
            }
            if end > 0 {
                self.add(&line[..end]);
            }
        }
    }

    /// `f` が除外されるか (`excluded_file_name`)。
    pub fn excluded(&self, f: &[u8]) -> bool {
        if self.is_empty() {
            return false;
        }
        let f = until_nul(f);
        if !self.literals.is_empty() && self.literal_matches(f) {
            return true;
        }
        self.patterns.iter().any(|p| self.pattern_matches(p, f))
    }

    /// ハッシュの区画の照合 (`file_name_matches`)。`/` の直後から始まる部分すべてと比べる。
    fn literal_matches(&self, mut f: &[u8]) -> bool {
        loop {
            if self.literals.contains(f) {
                return true;
            }
            match f.iter().position(|&c| c == b'/') {
                Some(i) => f = &f[i + 1..],
                None => return false,
            }
        }
    }

    /// パターンの区画の照合 (`exclude_fnmatch`)。`/` の直後 (次も `/` の場合を除く) から始まる
    /// 部分とも比べる。
    fn pattern_matches(&self, pattern: &[u8], f: &[u8]) -> bool {
        if fnmatch(pattern, f, self.utf8) {
            return true;
        }
        // 末尾の `/` の後の空の部分とも比べる (gnulib と同じ)
        (0..f.len()).any(|i| {
            f[i] == b'/' && f.get(i + 1) != Some(&b'/') && fnmatch(pattern, &f[i + 1..], self.utf8)
        })
    }
}

fn until_nul(s: &[u8]) -> &[u8] {
    match s.iter().position(|&c| c == 0) {
        Some(n) => &s[..n],
        None => s,
    }
}

/// C の `isspace` (C ロケール)。
fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r')
}

/// `fnmatch_pattern_has_wildcards (str, EXCLUDE_WILDCARDS)`。
fn has_wildcards(s: &[u8]) -> bool {
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b'\\' => {
                i += 1;
                if i < s.len() {
                    i += 1;
                }
            }
            b'?' | b'*' | b'[' => return true,
            _ => i += 1,
        }
    }
    false
}

/// `unescape_pattern`: 次に文字のある `\` を取り除く。
fn unescape(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\' && i + 1 < s.len() {
            i += 1;
        }
        out.push(s[i]);
        i += 1;
    }
    out
}

/// フラグ無しの `fnmatch (pattern, string, 0) == 0`。
pub fn fnmatch(pattern: &[u8], string: &[u8], utf8: bool) -> bool {
    if match_units(pattern, string) {
        return true;
    }
    if utf8 && !(pattern.is_ascii() && string.is_ascii()) {
        if let (Ok(p), Ok(s)) = (std::str::from_utf8(pattern), std::str::from_utf8(string)) {
            let p: Vec<char> = p.chars().collect();
            let s: Vec<char> = s.chars().collect();
            return match_units(&p, &s);
        }
    }
    false
}

/// 照合の単位 (バイトか文字)。
trait Unit: Copy + Eq {
    fn from_ascii(c: u8) -> Self;
    fn code(self) -> u32;
    /// 文字の種類 (`[:alpha:]` 等) に当たるか。名前が不正なら `None`。
    fn is_class(self, name: &[u8]) -> Option<bool>;
}

impl Unit for u8 {
    fn from_ascii(c: u8) -> Self {
        c
    }
    fn code(self) -> u32 {
        u32::from(self)
    }
    fn is_class(self, name: &[u8]) -> Option<bool> {
        // C・C.UTF-8 のロケールでは 0x80 以上のバイトはどの種類にも当たらない
        if self.is_ascii() {
            ascii_class(self, name)
        } else {
            ascii_class(b'a', name).map(|_| false)
        }
    }
}

impl Unit for char {
    fn from_ascii(c: u8) -> Self {
        char::from(c)
    }
    fn code(self) -> u32 {
        u32::from(self)
    }
    fn is_class(self, name: &[u8]) -> Option<bool> {
        if self.is_ascii() {
            return ascii_class(self as u8, name);
        }
        // glibc の C.UTF-8 の分類に近いもの
        let c = self;
        Some(match name {
            b"alpha" => c.is_alphabetic(),
            b"alnum" => c.is_alphanumeric(),
            b"upper" => c.is_uppercase(),
            b"lower" => c.is_lowercase(),
            b"digit" | b"xdigit" | b"blank" => false,
            b"space" => c.is_whitespace(),
            b"cntrl" => c.is_control(),
            b"punct" => !c.is_alphanumeric() && !c.is_whitespace() && !c.is_control(),
            b"graph" | b"print" => !c.is_whitespace() && !c.is_control(),
            _ => return None,
        })
    }
}

/// ASCII の文字の種類 (C ロケールの `isalpha` 等)。
fn ascii_class(c: u8, name: &[u8]) -> Option<bool> {
    Some(match name {
        b"alpha" => c.is_ascii_alphabetic(),
        b"alnum" => c.is_ascii_alphanumeric(),
        b"upper" => c.is_ascii_uppercase(),
        b"lower" => c.is_ascii_lowercase(),
        b"digit" => c.is_ascii_digit(),
        b"xdigit" => c.is_ascii_hexdigit(),
        b"space" => is_space(c),
        b"blank" => c == b' ' || c == b'\t',
        b"cntrl" => c.is_ascii_control(),
        b"punct" => c.is_ascii_punctuation(),
        b"graph" => c.is_ascii_graphic(),
        b"print" => c.is_ascii_graphic() || c == b' ',
        _ => return None,
    })
}

/// パターンの 1 つの要素。`*` 以外は名前の 1 単位に一致する。
enum Token {
    Star,
    /// 任意の 1 単位 (`?`)。
    Any,
    /// その単位 (パターンの位置)。
    Literal(usize),
    /// 角括弧の式 (`[` の位置と `]` の次の位置)。
    Bracket(usize, usize),
    /// 何にも一致しない (末尾の `\`、不正な文字の種類)。
    Never,
}

/// `p[i..]` の先頭の要素と、その次の位置。
fn token<T: Unit>(p: &[T], i: usize) -> (Token, usize) {
    let c = p[i];
    if c == T::from_ascii(b'*') {
        (Token::Star, i + 1)
    } else if c == T::from_ascii(b'?') {
        (Token::Any, i + 1)
    } else if c == T::from_ascii(b'\\') {
        if i + 1 < p.len() {
            (Token::Literal(i + 1), i + 2)
        } else {
            (Token::Never, i + 1)
        }
    } else if c == T::from_ascii(b'[') {
        match bracket_end(p, i) {
            Some(Ok(end)) => (Token::Bracket(i, end), end),
            Some(Err(())) => (Token::Never, p.len()),
            None => (Token::Literal(i), i + 1),
        }
    } else {
        (Token::Literal(i), i + 1)
    }
}

/// `[` で始まる角括弧の式の終わり (`]` の次の位置)。閉じていなければ `None` (`[` は
/// 文字そのもの)。不正な文字の種類を含めば `Some(Err)`。
fn bracket_end<T: Unit>(p: &[T], start: usize) -> Option<Result<usize, ()>> {
    let mut i = start + 1;
    if i < p.len() && (p[i] == T::from_ascii(b'!') || p[i] == T::from_ascii(b'^')) {
        i += 1;
    }
    let mut first = true;
    let mut bad_class = false;
    loop {
        if i >= p.len() {
            return None;
        }
        let c = p[i];
        if c == T::from_ascii(b']') && !first {
            return Some(if bad_class { Err(()) } else { Ok(i + 1) });
        }
        first = false;
        if c == T::from_ascii(b'\\') {
            i += 2;
            continue;
        }
        if c == T::from_ascii(b'[') {
            if let Some((kind, name, end)) = bracket_word(p, i) {
                if kind == b':' && T::from_ascii(b'a').is_class(&name).is_none() {
                    bad_class = true;
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
}

/// `p[i]` の `[` から始まる `[:name:]`・`[.c.]`・`[=c=]` の種類 (`:`・`.`・`=`)、名前
/// (ASCII だけ。文字の種類の名前に使う)、次の位置。
fn bracket_word<T: Unit>(p: &[T], i: usize) -> Option<(u8, Vec<u8>, usize)> {
    let kind = *b":.="
        .iter()
        .find(|&&k| p.get(i + 1) == Some(&T::from_ascii(k)))?;
    let delim = T::from_ascii(kind);
    let close = T::from_ascii(b']');
    let mut j = i + 2;
    while j + 1 < p.len() {
        if p[j] == delim && p[j + 1] == close {
            let name = p[i + 2..j]
                .iter()
                .map(|c| u8::try_from(c.code()).unwrap_or(0xff))
                .collect();
            return Some((kind, name, j + 2));
        }
        j += 1;
    }
    None
}

/// 角括弧の式の中の 1 つの要素。
enum Elem<T> {
    Char(T),
    /// 文字の種類 (`[:alpha:]`)。
    Class(Vec<u8>),
    /// 2 文字以上の `[.xx.]`・`[=xx=]` (扱わない)。
    Other,
}

/// 角括弧の式の中の `p[i]` から始まる要素と、その次の位置。
fn elem<T: Unit>(p: &[T], i: usize) -> (Elem<T>, usize) {
    if p[i] == T::from_ascii(b'\\') && i + 1 < p.len() {
        return (Elem::Char(p[i + 1]), i + 2);
    }
    if p[i] == T::from_ascii(b'[') {
        if let Some((kind, name, next)) = bracket_word(p, i) {
            if kind == b':' {
                return (Elem::Class(name), next);
            }
            let inner = &p[i + 2..next - 2];
            return match inner {
                [c] => (Elem::Char(*c), next),
                _ => (Elem::Other, next),
            };
        }
    }
    (Elem::Char(p[i]), i + 1)
}

/// 角括弧の式 `p[start..end]` が `c` に一致するか。
fn bracket_matches<T: Unit>(p: &[T], start: usize, end: usize, c: T) -> bool {
    let mut i = start + 1;
    let mut negate = false;
    if p[i] == T::from_ascii(b'!') || p[i] == T::from_ascii(b'^') {
        negate = true;
        i += 1;
    }
    let close = end - 1; // 終わりの `]` の位置
    let mut matched = false;
    while i < close {
        let (e, next) = elem(p, i);
        i = next;
        match e {
            Elem::Class(name) => matched |= c.is_class(&name) == Some(true),
            Elem::Other => {}
            Elem::Char(lo) => {
                // 範囲 (`a-z`)。`-` の後が終わりの `]` なら `-` はそのもの
                if i + 1 < close && p[i] == T::from_ascii(b'-') {
                    let (hi, next) = elem(p, i + 1);
                    i = next;
                    if let Elem::Char(hi) = hi {
                        matched |= lo.code() <= c.code() && c.code() <= hi.code();
                    }
                } else {
                    matched |= lo == c;
                }
            }
        }
    }
    matched != negate
}

/// 要素 `t` が単位 `c` に一致するか (`Star` 以外)。
fn token_matches<T: Unit>(p: &[T], t: &Token, c: T) -> bool {
    match *t {
        Token::Any => true,
        Token::Literal(i) => p[i] == c,
        Token::Bracket(s, e) => bracket_matches(p, s, e, c),
        Token::Never | Token::Star => false,
    }
}

/// `*` 以外の要素がちょうど 1 単位に一致することを使った、後戻りの少ない照合。
fn match_units<T: Unit>(p: &[T], s: &[T]) -> bool {
    let mut pi = 0;
    let mut si = 0;
    // 最後の `*` の次のパターンの位置と、そこで試している名前の位置
    let mut star: Option<(usize, usize)> = None;
    loop {
        if pi < p.len() {
            let (t, next) = token(p, pi);
            if let Token::Star = t {
                star = Some((next, si));
                pi = next;
                continue;
            }
            if si < s.len() && token_matches(p, &t, s[si]) {
                pi = next;
                si += 1;
                continue;
            }
        } else if si == s.len() {
            return true;
        }
        match star {
            Some((sp, ss)) if ss < s.len() => {
                star = Some((sp, ss + 1));
                pi = sp;
                si = ss + 1;
            }
            _ => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(p: &str, s: &str) -> bool {
        fnmatch(p.as_bytes(), s.as_bytes(), false)
    }

    #[test]
    fn basic() {
        assert!(m("*.c", ".x.c"));
        assert!(m("a*b", "a/x/b"));
        assert!(m("[!a]", "/"));
        assert!(m("\\*", "*"));
        assert!(!m("\\*", "a"));
        assert!(m("[", "["));
        assert!(m("[a", "[a"));
        assert!(m("[]]", "]"));
        assert!(m("[!]]", "a"));
        assert!(m("[a-]", "-"));
        assert!(m("[\\]]", "]"));
        assert!(!m("[[:foo:]]", "a"));
        assert!(m("[[.a.]]", "a"));
        assert!(m("[[=a=]]", "a"));
        assert!(!m("\\", "\\"));
        assert!(!m("a\\", "a\\"));
        assert!(!m("[z-a]", "m"));
        assert!(!m("[[:alpha:]", "a"));
        assert!(m("[^a]", "b"));
        assert!(m("[a-c]x*", "bxyz"));
        assert!(m("*a*b*c", "xxaxxbxxc"));
        assert!(!m("*a*b*c", "xxaxxbxx"));
        assert!(m("[[:digit:][:alpha:]]", "z"));
    }

    #[test]
    fn utf8() {
        let u = |p: &str, s: &str| fnmatch(p.as_bytes(), s.as_bytes(), true);
        assert!(u("?", "é"));
        assert!(u("??", "é"));
        assert!(!u("???", "é"));
        assert!(u("[[:alpha:]]", "é"));
        assert!(!m("[[:alpha:]]", "é"));
        assert!(!u("[a-z]", "é"));
    }

    #[test]
    fn exclude_suffixes() {
        let mut ex = Exclude::new(false);
        ex.add(b"b*");
        assert!(ex.excluded(b"a/bc"));
        assert!(ex.excluded(b"bc/d"));
        assert!(!ex.excluded(b"a/c"));
        let mut ex = Exclude::new(false);
        ex.add(b"c\\d");
        assert!(ex.excluded(b"x/cd"));
        assert!(!ex.excluded(b"x/c\\d"));
        let mut ex = Exclude::new(false);
        ex.add_lines(b"  \nfoo  \n\nbar");
        assert!(ex.excluded(b"x/foo"));
        assert!(ex.excluded(b"bar"));
        assert!(!ex.excluded(b"x/foo  "));
    }
}
