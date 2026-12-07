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
    patterns: Vec<Pattern>,
    /// ワイルドカードを含まないパターン (`\` を取り除いたもの)。
    literals: HashSet<Vec<u8>>,
    utf8: bool,
    posix: bool,
}

impl Exclude {
    /// 空の集まり。`utf8` はロケールが UTF-8 か (`fnmatch` の照合の単位)、`posix` は
    /// `POSIXLY_CORRECT` が設定されているか (`[^...]` を否定としない)。
    pub fn new(utf8: bool, posix: bool) -> Self {
        Exclude {
            utf8,
            posix,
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
            self.patterns
                .push(Pattern::new(pattern, self.utf8, self.posix));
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
        self.patterns.iter().any(|p| Self::pattern_matches(p, f))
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
    fn pattern_matches(pattern: &Pattern, f: &[u8]) -> bool {
        if pattern.matches(f) {
            return true;
        }
        // 末尾の `/` の後の空の部分とも比べる (gnulib と同じ)
        (0..f.len())
            .any(|i| f[i] == b'/' && f.get(i + 1) != Some(&b'/') && pattern.matches(&f[i + 1..]))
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

/// フラグ無しの `fnmatch (pattern, string, 0) == 0` (テスト用。`POSIXLY_CORRECT` は無し)。
#[cfg(test)]
pub fn fnmatch(pattern: &[u8], string: &[u8], utf8: bool) -> bool {
    Pattern::new(pattern, utf8, false).matches(string)
}

/// 1 つのパターン (バイト単位と、UTF-8 のロケールでは文字単位の写し)。
#[derive(Debug)]
struct Pattern {
    bytes: Vec<u8>,
    /// 文字単位のパターン (UTF-8 のロケールで、パターンが正しい UTF-8 の場合だけ)。
    chars: Option<Vec<char>>,
    /// パターンが ASCII だけか (文字単位でもバイト単位と同じ)。
    ascii: bool,
    utf8: bool,
    /// `POSIXLY_CORRECT` が設定されているか (`[^...]` を否定としない)。
    posix: bool,
}

impl Pattern {
    fn new(p: &[u8], utf8: bool, posix: bool) -> Self {
        let chars = utf8
            .then(|| std::str::from_utf8(p).ok())
            .flatten()
            .map(|s| s.chars().collect());
        Pattern {
            bytes: p.to_vec(),
            chars,
            ascii: p.is_ascii(),
            utf8,
            posix,
        }
    }

    /// `fnmatch (pattern, string, 0) == 0`。
    fn matches(&self, string: &[u8]) -> bool {
        if match_units(&self.bytes, string, self.posix) {
            return true;
        }
        if !self.utf8 || (string.is_ascii() && self.ascii) {
            return false;
        }
        let (Some(p), Ok(s)) = (&self.chars, std::str::from_utf8(string)) else {
            return false;
        };
        let s: Vec<char> = s.chars().collect();
        match_units(p, &s, self.posix)
    }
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

/// glibc の `CHAR_CLASS_MAX_LENGTH`。
const CHAR_CLASS_MAX_LENGTH: usize = 256;

/// パターンの 1 つの要素を名前の 1 単位 `c` に当てた結果。
enum Step {
    /// 一致した。次の要素の位置。
    Next(usize),
    /// 一致しない (この位置では)。
    Fail,
}

/// glibc 2.39 の `posix/fnmatch_loop.c` (`internal_fnmatch`) の `*` 以外の要素の照合を、`p[pi]` から始まる
/// 要素について行う。`*` の後戻りは [`match_units`] で行う。
fn step<T: Unit>(p: &[T], pi: usize, c: T, posix: bool) -> Step {
    let x = p[pi];
    if x == T::from_ascii(b'?') {
        Step::Next(pi + 1)
    } else if x == T::from_ascii(b'\\') {
        // 末尾の `\` は何にも一致しない
        match p.get(pi + 1) {
            Some(&e) if e == c => Step::Next(pi + 2),
            _ => Step::Fail,
        }
    } else if x == T::from_ascii(b'[') {
        bracket(p, pi, c, posix)
    } else if x == c {
        Step::Next(pi + 1)
    } else {
        Step::Fail
    }
}

/// `p[start]` の `[` から始まる角括弧の式を `c` に当てる (glibc の C ロケールと同じく、照合順序は
/// 文字のコードの順、`[.c.]`・`[=c=]` は 1 文字だけ)。glibc と同じく式を前から読みながら照合し、
/// 一致した後の残りは別の規則で読み飛ばす (そのため式の終わりの位置が一致した要素で変わりうる)。
fn bracket<T: Unit>(p: &[T], start: usize, c: T, posix: bool) -> Step {
    let ch = |i: usize| p.get(i).copied();
    let is = |i: usize, b: u8| p.get(i) == Some(&T::from_ascii(b));
    let code = c.code();
    let mut i = start + 1;
    let not = is(i, b'!') || (!posix && is(i, b'^'));
    if not {
        i += 1;
    }
    // glibc の `c = *p++`
    let mut cur = ch(i);
    i += 1;
    let mut cold: u32 = 0;
    loop {
        let Some(item) = cur else {
            // 閉じていない `[` は文字そのもの
            return if c == T::from_ascii(b'[') {
                Step::Next(start + 1)
            } else {
                Step::Fail
            };
        };
        // 範囲の始まりになりうる要素か (normal_bracket・照合要素)
        let mut range_start = false;
        // normal_bracket に渡す文字
        let mut normal: Option<u32> = None;
        if item == T::from_ascii(b'\\') {
            match ch(i) {
                None => return Step::Fail,
                Some(e) => {
                    normal = Some(e.code());
                    i += 1;
                }
            }
        } else if item == T::from_ascii(b'[') && is(i, b':') {
            // 文字の種類。名前が a〜y 以外を含めば `[` そのもの
            let startp = i;
            let mut j = i;
            let mut name = Vec::new();
            let mut valid_syntax = true;
            loop {
                if name.len() == CHAR_CLASS_MAX_LENGTH {
                    return Step::Fail;
                }
                j += 1;
                if is(j, b':') && is(j + 1, b']') {
                    j += 2;
                    break;
                }
                match ch(j).map(Unit::code) {
                    Some(k) if (u32::from(b'a')..u32::from(b'z')).contains(&k) => {
                        name.push(k as u8)
                    }
                    _ => {
                        valid_syntax = false;
                        break;
                    }
                }
            }
            if valid_syntax {
                i = j;
                match c.is_class(&name) {
                    None => return Step::Fail,
                    Some(true) => return skip_rest(p, i, not, start, c),
                    Some(false) => {}
                }
                cur = ch(i);
                i += 1;
            } else {
                i = startp;
                normal = Some(u32::from(b'['));
            }
        } else if item == T::from_ascii(b'[') && is(i, b'=') {
            // 等価クラス (1 文字だけ)。形が合わなければ `[` そのもの
            match ch(i + 1) {
                Some(e) if is(i + 2, b'=') && is(i + 3, b']') => {
                    i += 4;
                    if e == c {
                        return skip_rest(p, i, not, start, c);
                    }
                    cur = ch(i);
                    i += 1;
                }
                _ => normal = Some(u32::from(b'[')),
            }
        } else if item == T::from_ascii(b'[') && is(i, b'.') {
            // 照合要素 (1 文字だけ)
            let sym = i + 1;
            let mut j = i;
            let mut c1 = 0;
            loop {
                j += 1;
                match ch(j) {
                    None => return Step::Fail,
                    Some(k) if k == T::from_ascii(b'.') && is(j + 1, b']') => {
                        j += 2;
                        break;
                    }
                    Some(_) => c1 += 1,
                }
            }
            i = j;
            if c1 != 1 {
                return Step::Fail;
            }
            let is_range = is(i, b'-') && ch(i + 1).is_some();
            if !is_range && p[sym] == c {
                return skip_rest(p, i, not, start, c);
            }
            cold = p[sym].code();
            cur = ch(i);
            i += 1;
            range_start = true;
        } else {
            normal = Some(item.code());
        }
        if let Some(v) = normal {
            // normal_bracket
            let is_range = is(i, b'-') && ch(i + 1).is_some() && !is(i + 1, b']');
            if !is_range && v == code {
                return skip_rest(p, i, not, start, c);
            }
            cold = v;
            cur = ch(i);
            i += 1;
            range_start = true;
        }
        if range_start && cur == Some(T::from_ascii(b'-')) && !is(i, b']') {
            // 範囲
            let mut cend = ch(i);
            i += 1;
            if cend == Some(T::from_ascii(b'[')) && is(i, b'.') {
                let sym = i + 1;
                let mut j = i;
                let mut c1 = 0;
                loop {
                    j += 1;
                    match ch(j) {
                        None => return Step::Fail,
                        Some(k) if k == T::from_ascii(b'.') && is(j + 1, b']') => {
                            j += 2;
                            break;
                        }
                        Some(_) => c1 += 1,
                    }
                }
                if c1 != 1 {
                    return Step::Fail;
                }
                cend = Some(p[sym]);
                i = j;
            } else {
                if cend == Some(T::from_ascii(b'\\')) {
                    cend = ch(i);
                    i += 1;
                }
                if cend.is_none() {
                    return Step::Fail;
                }
            }
            let hi = cend.map_or(0, Unit::code);
            if cold <= code && code <= hi {
                return skip_rest(p, i, not, start, c);
            }
            cur = ch(i);
            i += 1;
        }
        if cur == Some(T::from_ascii(b']')) {
            break;
        }
    }
    if not {
        Step::Next(i)
    } else {
        Step::Fail
    }
}

/// 一致した角括弧の式の残りを読み飛ばす (glibc の `matched:`)。`i` は読み飛ばし始める位置。
/// `start` は式の始まりの `[` の位置、`unit` は照合中の名前の単位。
fn skip_rest<T: Unit>(p: &[T], mut i: usize, not: bool, start: usize, unit: T) -> Step {
    let ch = |i: usize| p.get(i).copied();
    let is = |i: usize, b: u8| p.get(i) == Some(&T::from_ascii(b));
    loop {
        let Some(c) = ch(i) else {
            // 閉じていない式は `[` そのもの (glibc 2.39。coreutils 9.4 同梱の gnulib 版は不一致にする)
            return if unit == T::from_ascii(b'[') {
                Step::Next(start + 1)
            } else {
                Step::Fail
            };
        };
        i += 1;
        if c == T::from_ascii(b']') {
            break;
        }
        if c == T::from_ascii(b'\\') {
            if ch(i).is_none() {
                return Step::Fail;
            }
            i += 1;
        } else if c == T::from_ascii(b'[') && is(i, b':') {
            let startp = i;
            let mut j = i;
            let mut c1 = 0;
            loop {
                j += 1;
                c1 += 1;
                if c1 == CHAR_CLASS_MAX_LENGTH {
                    return Step::Fail;
                }
                if is(j, b':') && is(j + 1, b']') {
                    break;
                }
                match ch(j).map(Unit::code) {
                    Some(k) if (u32::from(b'a')..u32::from(b'z')).contains(&k) => {}
                    _ => {
                        j = startp - 2;
                        break;
                    }
                }
            }
            i = j + 2;
        } else if c == T::from_ascii(b'[') && is(i, b'=') {
            if ch(i + 1).is_none() || !(is(i + 2, b'=') && is(i + 3, b']')) {
                return Step::Fail;
            }
            i += 4;
        } else if c == T::from_ascii(b'[') && is(i, b'.') {
            let mut j = i;
            loop {
                j += 1;
                match ch(j) {
                    None => return Step::Fail,
                    Some(k) if k == T::from_ascii(b'.') && is(j + 1, b']') => break,
                    Some(_) => {}
                }
            }
            i = j + 2;
        }
    }
    if not {
        Step::Fail
    } else {
        Step::Next(i)
    }
}

/// `*` 以外の要素がちょうど 1 単位に一致することを使った、後戻りが最後の `*` だけの照合。
/// 時間は (パターンの長さ × 名前の長さ) 程度 (角括弧の式は 1 回の照合ごとに読み直す。glibc と同じ)。
fn match_units<T: Unit>(p: &[T], s: &[T], posix: bool) -> bool {
    let star = T::from_ascii(b'*');
    let mut pi = 0;
    let mut si = 0;
    // 最後の `*` の次のパターンの位置と、そこで試している名前の位置
    let mut backtrack: Option<(usize, usize)> = None;
    loop {
        if pi < p.len() {
            if p[pi] == star {
                pi += 1;
                backtrack = Some((pi, si));
                continue;
            }
            if si < s.len() {
                if let Step::Next(next) = step(p, pi, s[si], posix) {
                    pi = next;
                    si += 1;
                    continue;
                }
            }
        } else if si == s.len() {
            return true;
        }
        match backtrack {
            Some((sp, ss)) if ss < s.len() => {
                backtrack = Some((sp, ss + 1));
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
    fn glibc_bracket_quirks() {
        // 一致した後の残りは別の規則で読み飛ばすため、式の終わりが一致した要素で変わる
        assert!(m("[b[a-[=c=]]", "b"));
        assert!(m("[b[a-[=c=]]", "c]"));
        assert!(!m("[b[a-[=c=]]", "b]"));
        // 範囲の終わりの `[:` は `[` そのもの
        assert!(m("[a-[:alpha:]]", "l]"));
        assert!(!m("[a-[:alpha:]]", "a"));
        // 照合要素は範囲の始まり・終わりになる
        assert!(m("[[.a.]-c]", "b"));
        assert!(m("[a-[.c.]]", "b"));
        assert!(!m("[[.a.]-]", "a"));
        assert!(m("[[.a.]-]", "-"));
        // 不正な文字の種類は、それより前で一致すれば一致
        assert!(m("[a[[:foo:]]", "a"));
        assert!(!m("[b[:foo:]]", "a"));
        // 一致した後に閉じていないとわかった式は `[` そのもの
        assert!(m("[[", "[["));
        assert!(m("[*[", "[]["));
        assert!(m("[*[", "[["));
        assert!(!m("[[", "["));
        // POSIXLY_CORRECT では `^` は否定ではない
        assert!(!Pattern::new(b"[^a]", false, true).matches(b"b"));
        assert!(Pattern::new(b"[^a]", false, true).matches(b"^"));
    }

    #[test]
    fn pathological_pattern_is_fast() {
        let mut p = b"*".to_vec();
        for _ in 0..4000 {
            p.extend_from_slice(b"[[:");
        }
        let pat = Pattern::new(&p, false, false);
        let start = std::time::Instant::now();
        for _ in 0..10 {
            assert!(!pat.matches(b"some/file.name"));
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(10));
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
        let mut ex = Exclude::new(false, false);
        ex.add(b"b*");
        assert!(ex.excluded(b"a/bc"));
        assert!(ex.excluded(b"bc/d"));
        assert!(!ex.excluded(b"a/c"));
        let mut ex = Exclude::new(false, false);
        ex.add(b"c\\d");
        assert!(ex.excluded(b"x/cd"));
        assert!(!ex.excluded(b"x/c\\d"));
        let mut ex = Exclude::new(false, false);
        ex.add_lines(b"  \nfoo  \n\nbar");
        assert!(ex.excluded(b"x/foo"));
        assert!(ex.excluded(b"bar"));
        assert!(!ex.excluded(b"x/foo  "));
    }
}
