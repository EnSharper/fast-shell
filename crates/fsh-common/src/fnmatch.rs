//! glibc 2.39 の `fnmatch` (`posix/fnmatch.c`・`posix/fnmatch_loop.c`) の移植。
//!
//! du の `--exclude`、dircolors の `TERM`・`COLORTERM` の行、ls の `--hide`・`--ignore` と
//! `TERM` の照合に使う。
//!
//! - フラグは [`FNM_PERIOD`] だけを扱う (`FNM_PATHNAME`・`FNM_NOESCAPE`・`FNM_CASEFOLD`・
//!   `FNM_EXTMATCH` 等は扱わない)。`FNM_PATHNAME` が無いので `*`・`?`・`[...]` は `/` にも一致し、
//!   `\` は次の文字をそのまま表す。
//! - [`FNM_PERIOD`] では、名前の先頭の `.` にはパターンの `.` (または `\.`) だけが一致する
//!   (`*`・`?`・`[...]` は一致しない)。
//! - `posix` (環境変数 `POSIXLY_CORRECT` が設定されているか) が真なら、`[^...]` を否定としない
//!   (`[!...]` だけが否定。glibc と同じ)。
//! - 照合順序・文字の種類は glibc の C・C.UTF-8 のロケールのもの (範囲は文字のコードの順、
//!   `[.c.]`・`[=c=]` は 1 文字だけ)。`C.UTF-8` 以外の UTF-8 のロケールの照合順序・等価クラスは
//!   再現しない。また glibc の C.UTF-8 では、U+0100 以上の文字が端や照合する文字になる範囲が
//!   コードの順と異なる結果になる (`[:-€]` が `é` に一致しない、`[Ā-ā]` が `ā` に一致しない等) が、
//!   これは再現しない (コードの順で照合する)。
//! - UTF-8 のロケール (`utf8`) では、glibc 2.39 と同じく、バイト単位で一致するか、名前と
//!   パターンがともに UTF-8 として正しく文字単位で一致すれば一致とする (`?` は 1 バイトにも
//!   1 文字にも一致する)。
//!
//! 同じパターンを多くの名前に当てるときは [`Pattern`] を使う (文字単位のパターンを作り直さない)。

use crate::mbchar::decode_complete;

/// 名前の先頭の `.` には、パターンの `.` だけが一致する (glibc の `FNM_PERIOD`)。
pub const FNM_PERIOD: u32 = 1 << 2;

/// 扱うフラグ全体。
const KNOWN_FLAGS: u32 = FNM_PERIOD;

/// `fnmatch (pattern, string, flags) == 0`。`utf8` はロケールが UTF-8 か、`posix` は
/// `POSIXLY_CORRECT` が設定されているか。C の文字列と同じく、`pattern`・`string` は NUL を
/// 含まないものとする。`flags` は `FNM_PERIOD` だけを扱い、ほかのビットは無視する
/// (debug ビルドでは assert で検出する)。
pub fn fnmatch(pattern: &[u8], string: &[u8], flags: u32, utf8: bool, posix: bool) -> bool {
    debug_assert_eq!(flags & !KNOWN_FLAGS, 0, "扱わないフラグ");
    let Some((pattern, string)) = strip_period(pattern, string, flags) else {
        return false;
    };
    let quirk = period_bracket(pattern, flags);
    if match_units(pattern, string, posix, quirk) {
        return true;
    }
    if !utf8 || (string.is_ascii() && pattern.is_ascii()) {
        return false;
    }
    let (Some(p), Some(s)) = (to_wide(pattern), to_wide(string)) else {
        return false;
    };
    match_units(&p, &s, posix, quirk)
}

/// 文字 ([`crate::mbchar`]) の並びにする (`mbsrtowcs`)。UTF-8 として不正なら `None`。
fn to_wide(s: &[u8]) -> Option<Vec<u32>> {
    let mut out = Vec::with_capacity(s.len());
    let mut rest = s;
    while !rest.is_empty() {
        let (c, len) = decode_complete(rest)?;
        out.push(c);
        rest = &rest[len..];
    }
    Some(out)
}

/// [`FNM_PERIOD`] の先頭の `.` の扱い。名前が `.` で始まれば、パターンの先頭の `.` か `\.` と
/// 名前の `.` を除いた残り (一致しえなければ `None`)。そうでなければそのまま。
///
/// glibc では名前の先頭の `.` に `*`・`?`・`[...]` が当たると不一致になる。`FNM_PATHNAME` が
/// 無ければ先頭以外の `.` は特別でないので、先頭の 1 単位を取り除けば残りは通常の照合になる。
fn strip_period<'a>(p: &'a [u8], s: &'a [u8], flags: u32) -> Option<(&'a [u8], &'a [u8])> {
    if flags & FNM_PERIOD == 0 || s.first() != Some(&b'.') {
        return Some((p, s));
    }
    let rest = match p {
        [b'.', rest @ ..] | [b'\\', b'.', rest @ ..] => rest,
        _ => return None,
    };
    Some((rest, &s[1..]))
}

/// glibc の [`FNM_PERIOD`] の癖: パターンが `*` で始まり、`*`・`?` だけが続いた後に `[` が
/// 来ると、glibc は `*` の後の `?` が名前を読み進めた位置 (`?` の数 `k`) で `[` を試すときにも
/// 先頭の `.` の扱いを続けるため、名前の `k` 番目が `.` なら `[` はそこで一致しない (`*?[.]` は
/// `a.` に一致しない。`*` が 1 単位以上を取る位置では一致しうる)。その `[` のパターンの位置と
/// `k`。名前が `.` で始まる場合は [`strip_period`] で不一致になっている。
fn period_bracket(p: &[u8], flags: u32) -> Option<(usize, usize)> {
    if flags & FNM_PERIOD == 0 || p.first() != Some(&b'*') {
        return None;
    }
    let run = p.iter().take_while(|&&c| c == b'*' || c == b'?').count();
    if p.get(run) != Some(&b'[') {
        return None;
    }
    let k = p[..run].iter().filter(|&&c| c == b'?').count();
    Some((run, k))
}

/// 前もって用意したパターン (バイト単位と、UTF-8 のロケールでは文字単位の写し)。
#[derive(Clone, Debug)]
pub struct Pattern {
    bytes: Vec<u8>,
    /// 文字単位のパターン (UTF-8 のロケールで、パターンが正しい UTF-8 の場合だけ)。
    chars: Option<Vec<u32>>,
    /// パターンが ASCII だけか (文字単位でもバイト単位と同じ)。
    ascii: bool,
    flags: u32,
    utf8: bool,
    posix: bool,
}

impl Pattern {
    /// [`fnmatch`] と同じ引数のパターン。
    pub fn new(pattern: &[u8], flags: u32, utf8: bool, posix: bool) -> Self {
        debug_assert_eq!(flags & !KNOWN_FLAGS, 0, "扱わないフラグ");
        let ascii = pattern.is_ascii();
        let chars = utf8.then(|| to_wide(pattern)).flatten();
        Pattern {
            bytes: pattern.to_vec(),
            chars,
            ascii,
            flags,
            utf8,
            posix,
        }
    }

    /// パターンのバイト列。
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// `fnmatch (pattern, string, flags) == 0`。
    pub fn matches(&self, string: &[u8]) -> bool {
        let Some((p, s)) = strip_period(&self.bytes, string, self.flags) else {
            return false;
        };
        let quirk = period_bracket(p, self.flags);
        if match_units(p, s, self.posix, quirk) {
            return true;
        }
        if !self.utf8 || self.ascii && string.is_ascii() {
            return false;
        }
        let (Some(chars), Some(s)) = (&self.chars, to_wide(s)) else {
            return false;
        };
        // 取り除いた `.`・`\.` は ASCII なので、文字単位でも同じ数だけ取り除く
        let p = &chars[self.bytes.len() - p.len()..];
        match_units(p, &s, self.posix, quirk)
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

/// 文字 (U+10FFFF を超えるものも含む)。
impl Unit for u32 {
    fn from_ascii(c: u8) -> Self {
        u32::from(c)
    }
    fn code(self) -> u32 {
        self
    }
    fn is_class(self, name: &[u8]) -> Option<bool> {
        if self < 0x80 {
            return ascii_class(self as u8, name);
        }
        // glibc の C.UTF-8 の分類に近いもの。U+10FFFF を超える文字はどの種類にも当たらない
        let Some(c) = char::from_u32(self) else {
            return ascii_class(b'a', name).map(|_| false);
        };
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
        b"space" => crate::ctype::is_space(c),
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
///
/// `quirk` は [`period_bracket`] の結果 (この位置の組で名前の `.` に当たる `[` は一致しない)。
/// `*`・`?` は ASCII なので、位置はバイト単位でも文字単位でも同じ。
fn match_units<T: Unit>(p: &[T], s: &[T], posix: bool, quirk: Option<(usize, usize)>) -> bool {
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
            if si < s.len() && !(quirk == Some((pi, si)) && s[si] == T::from_ascii(b'.')) {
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
        fnmatch(p.as_bytes(), s.as_bytes(), 0, false, false)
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
        assert!(!fnmatch(b"[^a]", b"b", 0, false, true));
        assert!(fnmatch(b"[^a]", b"^", 0, false, true));
    }

    #[test]
    fn pathological_pattern_is_fast() {
        let mut p = b"*".to_vec();
        for _ in 0..4000 {
            p.extend_from_slice(b"[[:");
        }
        let pat = Pattern::new(&p, 0, false, false);
        let start = std::time::Instant::now();
        for _ in 0..10 {
            assert!(!pat.matches(b"some/file.name"));
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn utf8() {
        let u = |p: &str, s: &str| fnmatch(p.as_bytes(), s.as_bytes(), 0, true, false);
        assert!(u("?", "é"));
        assert!(u("??", "é"));
        assert!(!u("???", "é"));
        assert!(u("[[:alpha:]]", "é"));
        assert!(!m("[[:alpha:]]", "é"));
        assert!(!u("[a-z]", "é"));
    }

    #[test]
    fn period() {
        let f = |p: &str, s: &str| fnmatch(p.as_bytes(), s.as_bytes(), FNM_PERIOD, false, false);
        assert!(f("*.txt", "a.txt"));
        assert!(!f("*.txt", ".a.txt"));
        assert!(!f("*", ".a"));
        assert!(!f("?a", ".a"));
        assert!(!f("[.]a", ".a"));
        assert!(f(".*", ".a"));
        assert!(f("\\.*", ".a"));
        assert!(f(".*~", ".a~"));
        assert!(f("a*", "a.b"));
        assert!(!f("", "."));
        assert!(f(".", "."));
        // glibc の癖: 先頭の `*` の後の `?` が読み進めた位置では `[` は `.` に一致しない
        assert!(!f("*?[.]", "a."));
        assert!(!f("*??[.]", "ab."));
        assert!(!f("**?*?[.]", "ab."));
        assert!(!f("*?[!a]", "b."));
        assert!(!f("*?[.]*[.]", "a.."));
        assert!(f("*?[.]*[.]", "a..."));
        assert!(f("*?[.]", "aa."));
        assert!(f("*?\\.", "a."));
        assert!(f("*?a[.]", "xa."));
        assert!(fnmatch(b"*?[.]", b"a.", 0, false, false));
        // UTF-8 ではバイト単位の照合 (`?` が 1 バイト) でも一致する
        assert!(fnmatch(
            "*?[.]".as_bytes(),
            "é.".as_bytes(),
            FNM_PERIOD,
            true,
            false
        ));
        assert!(!fnmatch(
            "*??[.]".as_bytes(),
            "é.".as_bytes(),
            FNM_PERIOD,
            true,
            false
        ));
        // フラグ無しなら先頭の `.` も特別でない
        assert!(fnmatch(b"*", b".a", 0, false, false));
        // 前もって用意したパターンでも同じ (文字単位の照合を含む)
        let p = Pattern::new(".é?".as_bytes(), FNM_PERIOD, true, false);
        assert!(p.matches(".éx".as_bytes()));
        assert!(p.matches(".éé".as_bytes()));
        assert!(!p.matches("xéé".as_bytes()));
        let p = Pattern::new("\\.?".as_bytes(), FNM_PERIOD, true, false);
        assert!(p.matches(".é".as_bytes()));
        assert!(!Pattern::new("?é".as_bytes(), FNM_PERIOD, true, false).matches(".é".as_bytes()));
    }

    /// U+10FFFF を超える文字も 1 文字 (glibc 2.39 で確かめた結果)。
    #[test]
    fn beyond_unicode() {
        let c = b"\xf4\x90\x80\x80";
        let f = |pat: &[u8]| fnmatch(pat, &[&b"a"[..], c, b"b"].concat(), 0, true, false);
        assert!(f(b"a?b"));
        assert!(f(b"a[!x]b"));
        assert!(f(&[&b"a["[..], c, b"]b"].concat()));
        assert!(f(b"a[![:print:]]b"));
        assert!(!f(b"a[[:alpha:]]b"));
        assert!(!f(b"a[[:nosuch:]]b"));
        // サロゲートは不正なので、バイト単位の照合だけになる
        assert!(!fnmatch(b"a?b", b"a\xed\xa0\x80b", 0, true, false));
    }

    #[test]
    fn pattern_agrees_with_fnmatch() {
        let pats = [
            "*",
            "?",
            "??",
            "[[:alpha:]]*",
            "é*",
            "*[é]",
            ".?",
            "[!a]é",
            "\\é",
        ];
        let names: [&[u8]; 9] = [
            b"",
            b"a",
            "é".as_bytes(),
            ".é".as_bytes(),
            "aé".as_bytes(),
            b"\xc3\xa9\xff",
            "e\u{301}".as_bytes(),
            b".a",
            b"ab",
        ];
        for &flags in &[0, FNM_PERIOD] {
            for &utf8 in &[false, true] {
                for p in pats {
                    let pat = Pattern::new(p.as_bytes(), flags, utf8, false);
                    for n in names {
                        assert_eq!(
                            pat.matches(n),
                            fnmatch(p.as_bytes(), n, flags, utf8, false),
                            "{p:?} {n:?} {flags} {utf8}"
                        );
                    }
                }
            }
        }
    }
}
