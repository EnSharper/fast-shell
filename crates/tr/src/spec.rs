//! STRING1・STRING2 の解釈 (GNU coreutils 9.4 の `src/tr.c` の移植)。
//!
//! 文字列はバイト単位で扱う。エスケープ (`\NNN` 等) を展開したあと、
//! 文字クラス (`[:alpha:]`)・等価クラス (`[=c=]`)・繰り返し (`[c*n]`)・範囲 (`a-z`)・
//! 通常の文字の並び ([`Spec`]) に分解し、オプションとの組み合わせを検査してから、
//! 実際の処理に使う表 ([`Plan`]) を作る。
//!
//! 検査の順序・エラーメッセージ・SET2 の延長や `[c*]` の長さの決め方は GNU と同じにしている。
//! 文字クラスは C ロケール (ASCII) の定義を使う。glibc の UTF-8 ロケールでも
//! 1 バイトの文字クラスは ASCII の範囲だけなので、`C.UTF-8` 等でも GNU と同じ結果になる。

use fsh_common::quote::locale_quote_bytes;

/// 1 バイトで表せる文字の数。
pub const N_CHARS: usize = 256;

/// 走査の開始を表す状態 (GNU の `BEGIN_STATE`)。
const BEGIN_STATE: u64 = u64::MAX - 1;
/// 要素を初めて見ることを表す状態 (GNU の `NEW_ELEMENT`)。
const NEW_ELEMENT: u64 = u64::MAX;
/// 繰り返し回数・集合の長さの上限 (GNU の `REPEAT_COUNT_MAXIMUM`)。
const REPEAT_COUNT_MAXIMUM: u64 = BEGIN_STATE;

/// バイトの集合 (各バイトが含まれるか)。
pub type ByteSet = [bool; N_CHARS];

/// 文字クラス (`[:name:]`)。並びは GNU の `char_class_name` と同じ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CharClass {
    Alnum,
    Alpha,
    Blank,
    Cntrl,
    Digit,
    Graph,
    Lower,
    Print,
    Punct,
    Space,
    Upper,
    Xdigit,
}

const CHAR_CLASSES: [(&[u8], CharClass); 12] = [
    (b"alnum", CharClass::Alnum),
    (b"alpha", CharClass::Alpha),
    (b"blank", CharClass::Blank),
    (b"cntrl", CharClass::Cntrl),
    (b"digit", CharClass::Digit),
    (b"graph", CharClass::Graph),
    (b"lower", CharClass::Lower),
    (b"print", CharClass::Print),
    (b"punct", CharClass::Punct),
    (b"space", CharClass::Space),
    (b"upper", CharClass::Upper),
    (b"xdigit", CharClass::Xdigit),
];

impl CharClass {
    fn look_up(name: &[u8]) -> Option<Self> {
        CHAR_CLASSES
            .iter()
            .find(|(n, _)| *n == name)
            .map(|&(_, class)| class)
    }

    /// C ロケールの `isalpha` 等と同じ判定。
    fn contains(self, c: u8) -> bool {
        match self {
            CharClass::Alnum => c.is_ascii_alphanumeric(),
            CharClass::Alpha => c.is_ascii_alphabetic(),
            CharClass::Blank => c == b' ' || c == b'\t',
            CharClass::Cntrl => c.is_ascii_control(),
            CharClass::Digit => c.is_ascii_digit(),
            CharClass::Graph => c.is_ascii_graphic(),
            CharClass::Lower => c.is_ascii_lowercase(),
            CharClass::Print => is_print(c),
            CharClass::Punct => c.is_ascii_punctuation(),
            // `is_ascii_whitespace` は '\v' を含まないため使わない
            CharClass::Space => matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'),
            CharClass::Upper => c.is_ascii_uppercase(),
            CharClass::Xdigit => c.is_ascii_hexdigit(),
        }
    }

    /// 最初の要素以降で `c` より大きい最小のメンバー。
    fn next_member(self, from: usize) -> Option<u8> {
        (from..N_CHARS).map(|i| i as u8).find(|&c| self.contains(c))
    }

    fn count(self) -> u64 {
        (0..N_CHARS).filter(|&i| self.contains(i as u8)).count() as u64
    }
}

/// C ロケールの `isprint`。
fn is_print(c: u8) -> bool {
    (0x20..0x7f).contains(&c)
}

/// 取り出した文字が `[:upper:]`・`[:lower:]` のどちらから来たか (GNU の `Upper_Lower_class`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UlClass {
    Lower,
    Upper,
    None,
}

/// 文字列を構成する要素 (GNU の `List_element`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Elem {
    Normal(u8),
    Range(u8, u8),
    Class(CharClass),
    Equiv(u8),
    /// `[c*n]`。`n` が 0 なら `[c*]` (長さは検査の段階で決まる)。
    Repeat(u8, u64),
}

impl Elem {
    /// 要素が表す文字を (重複を除いて) 順に `f` に渡す。繰り返しは 1 回だけ渡す。
    fn for_each_distinct(self, mut f: impl FnMut(u8)) {
        match self {
            Elem::Normal(c) | Elem::Equiv(c) => f(c),
            Elem::Range(first, last) => (first..=last).for_each(f),
            Elem::Class(class) => (0..N_CHARS)
                .map(|i| i as u8)
                .filter(|&c| class.contains(c))
                .for_each(f),
            Elem::Repeat(c, n) => {
                if n > 0 {
                    f(c);
                }
            }
        }
    }
}

/// 解釈済みの文字列 (GNU の `Spec_list`)。
#[derive(Debug)]
pub struct Spec {
    elems: Vec<Elem>,
    /// 走査中の要素の位置 (`elems.len()` なら終わり)。
    tail: usize,
    /// 走査の状態 (範囲・文字クラスの現在の文字、繰り返しの回数等)。
    state: u64,
    /// 展開した長さ。
    length: u64,
    n_indefinite_repeats: usize,
    indefinite_repeat_element: usize,
    has_equiv_class: bool,
    has_char_class: bool,
    has_restricted_char_class: bool,
}

/// エスケープを展開した文字列 (GNU の `E_string`)。
struct EString {
    s: Vec<u8>,
    /// 各バイトがバックスラッシュでエスケープされていたか。
    escaped: Vec<bool>,
}

impl EString {
    /// `i` 番目がエスケープされていない `c` か。
    fn matches(&self, i: usize, c: u8) -> bool {
        self.s[i] == c && !self.escaped[i]
    }

    fn len(&self) -> usize {
        self.s.len()
    }
}

/// 処理を中止するエラー。`tr: ` の後ろに表示するメッセージ (複数行可) を持つ。
#[derive(Debug, PartialEq, Eq)]
pub struct Error(pub String);

fn fail<T>(msg: impl Into<String>) -> Result<T, Error> {
    Err(Error(msg.into()))
}

/// 1 回目の走査: `\` によるエスケープを展開する (GNU の `unquote`)。
///
/// 警告 (曖昧な 8 進数のエスケープ、末尾のバックスラッシュ) は `warn` に渡す。
fn unquote(s: &[u8], warn: &mut dyn FnMut(String)) -> EString {
    // C 文字列と同じく NUL で終わるものとして扱う
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let mut es = EString {
        s: Vec::with_capacity(s.len()),
        escaped: Vec::with_capacity(s.len()),
    };
    let mut i = 0;
    while at(i) != 0 {
        if at(i) != b'\\' {
            es.s.push(at(i));
            es.escaped.push(false);
            i += 1;
            continue;
        }
        let mut escaped = true;
        let c = match at(i + 1) {
            b'\\' => b'\\',
            b'a' => 0x07,
            b'b' => 0x08,
            b'f' => 0x0c,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'v' => 0x0b,
            d @ b'0'..=b'7' => {
                let mut c = d - b'0';
                let d2 = at(i + 2);
                if (b'0'..=b'7').contains(&d2) {
                    c = 8 * c + (d2 - b'0');
                    i += 1;
                    let d3 = at(i + 2);
                    if (b'0'..=b'7').contains(&d3) {
                        let v = 8 * u32::from(c) + u32::from(d3 - b'0');
                        if v < N_CHARS as u32 {
                            c = v as u8;
                            i += 1;
                        } else {
                            // 3 桁で 0o377 を超える場合は 2 桁で止める
                            let (a, b, d) = (
                                char::from(at(i)),
                                char::from(at(i + 1)),
                                char::from(at(i + 2)),
                            );
                            warn(format!(
                                "warning: the ambiguous octal escape \\{a}{b}{d} is being\n\
                                 \tinterpreted as the 2-byte sequence \\0{a}{b}, {d}"
                            ));
                        }
                    }
                }
                c
            }
            0 => {
                warn("warning: an unescaped backslash at end of string is not portable".into());
                escaped = false;
                // 次の `i += 2` で末尾 (NUL) の位置に進む
                i -= 1;
                b'\\'
            }
            other => other,
        };
        i += 2;
        es.s.push(c);
        es.escaped.push(escaped);
    }
    es
}

/// エラーメッセージ用に 1 文字を表示できる形にする (GNU の `make_printable_char`)。
fn printable_char(c: u8) -> String {
    if is_print(c) {
        char::from(c).to_string()
    } else {
        format!("\\{c:03o}")
    }
}

/// エラーメッセージ用に文字列を表示できる形にする (GNU の `make_printable_str`)。
fn printable_str(s: &[u8]) -> String {
    let mut out = String::with_capacity(s.len());
    for &c in s {
        match c {
            b'\\' => out.push('\\'),
            0x07 => out.push_str("\\a"),
            0x08 => out.push_str("\\b"),
            0x0c => out.push_str("\\f"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x0b => out.push_str("\\v"),
            _ => out.push_str(&printable_char(c)),
        }
    }
    out
}

/// `start` 以降で、エスケープされていない `pre` と `]` の並びを探す (GNU の `find_closing_delim`)。
fn find_closing_delim(es: &EString, start: usize, pre: u8) -> Option<usize> {
    (start..es.len().saturating_sub(1)).find(|&i| es.matches(i, pre) && es.matches(i + 1, b']'))
}

/// `strtoumax (s, &end, base)` と gnulib の `xstrtoumax` (接尾辞なし) の組み合わせ。
/// 値と解析を終えた位置を返す。不正・あふれなら `None`。
fn strtoumax(s: &[u8], base: u32) -> Option<(u64, usize)> {
    let mut i = 0;
    while s
        .get(i)
        .is_some_and(|&c| matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'))
    {
        i += 1;
    }
    match s.get(i) {
        Some(b'-') => return None,
        Some(b'+') => i += 1,
        _ => {}
    }
    let start = i;
    let mut value: u64 = 0;
    let mut overflow = false;
    while let Some(d) = s.get(i).and_then(|&c| char::from(c).to_digit(base)) {
        match value
            .checked_mul(u64::from(base))
            .and_then(|v| v.checked_add(u64::from(d)))
        {
            Some(v) => value = v,
            None => overflow = true,
        }
        i += 1;
    }
    if i == start || overflow {
        return None;
    }
    Some((value, i))
}

/// `[c*n]` の解析の結果 (GNU の `find_bracketed_repeat` の戻り値)。
enum Repeat {
    /// `[c*n]` だった (文字・回数・閉じ括弧の位置)。
    Found(u8, u64, usize),
    /// `[c*n]` の形ではない。
    NotFound,
}

/// `start` (`[` の次) から `[c*n]` の形を探す。回数が不正ならエラー。
fn find_bracketed_repeat(es: &EString, start: usize, utf8: bool) -> Result<Repeat, Error> {
    if !es.matches(start + 1, b'*') {
        return Ok(Repeat::NotFound);
    }
    let mut i = start + 2;
    while i < es.len() && !es.escaped[i] {
        if es.s[i] == b']' {
            let digits = &es.s[start + 2..i];
            let count = if digits.is_empty() {
                0
            } else {
                let base = if digits[0] == b'0' { 8 } else { 10 };
                match strtoumax(digits, base) {
                    Some((n, end)) if n <= REPEAT_COUNT_MAXIMUM && end == digits.len() => n,
                    _ => {
                        return fail(format!(
                            "invalid repeat count {} in [c*n] construct",
                            locale_quote_bytes(printable_str(digits).as_bytes(), utf8)
                        ));
                    }
                }
            };
            return Ok(Repeat::Found(es.s[start], count, i));
        }
        i += 1;
    }
    Ok(Repeat::NotFound)
}

/// `idx` からの文字列が `\*[0-9]*]` に一致するか (GNU の `star_digits_closebracket`)。
fn star_digits_closebracket(es: &EString, idx: usize) -> bool {
    if !es.matches(idx, b'*') {
        return false;
    }
    for i in idx + 1..es.len() {
        if !es.s[i].is_ascii_digit() || es.escaped[i] {
            return es.matches(i, b']');
        }
    }
    false
}

/// 2 回目の走査: 要素の並びに分解する (GNU の `build_spec_list`)。
fn build_spec_list(es: &EString, utf8: bool) -> Result<Vec<Elem>, Error> {
    let p = &es.s;
    let mut elems = Vec::new();
    let mut i = 0;
    // 複数文字の構文は 3 文字以上なので、残り 2 文字以下は通常の文字になる
    while i + 2 < es.len() {
        if es.matches(i, b'[') {
            if es.matches(i + 1, b':') || es.matches(i + 1, b'=') {
                if let Some(close) = find_closing_delim(es, i + 2, p[i + 1]) {
                    let opnd = &p[i + 2..close];
                    if opnd.is_empty() {
                        return fail(if p[i + 1] == b':' {
                            "missing character class name '[::]'"
                        } else {
                            "missing equivalence class character '[==]'"
                        });
                    }
                    let parsed = if p[i + 1] == b':' {
                        CharClass::look_up(opnd).map(Elem::Class)
                    } else if opnd.len() == 1 {
                        Some(Elem::Equiv(opnd[0]))
                    } else {
                        None
                    };
                    match parsed {
                        Some(elem) => {
                            elems.push(elem);
                            i = close + 2;
                            continue;
                        }
                        None if star_digits_closebracket(es, i + 2) => {}
                        None if p[i + 1] == b':' => {
                            return fail(format!(
                                "invalid character class {}",
                                locale_quote_bytes(printable_str(opnd).as_bytes(), utf8)
                            ));
                        }
                        None => {
                            return fail(format!(
                                "{}: equivalence class operand must be a single character",
                                printable_str(opnd)
                            ));
                        }
                    }
                }
                // 見つからなければ `[:*]` や `[=*]` かもしれない
            }
            // `[c*n]` (`[:*n]` 等を含む)。違えば `[` は通常の文字として扱う
            if let Repeat::Found(c, n, close) = find_bracketed_repeat(es, i + 1, utf8)? {
                elems.push(Elem::Repeat(c, n));
                i = close + 1;
                continue;
            }
        }
        // 範囲 (`a-z`)
        if es.matches(i + 1, b'-') {
            let (first, last) = (p[i], p[i + 2]);
            if last < first {
                return fail(format!(
                    "range-endpoints of '{}-{}' are in reverse collating sequence order",
                    printable_char(first),
                    printable_char(last)
                ));
            }
            elems.push(Elem::Range(first, last));
            i += 3;
        } else {
            elems.push(Elem::Normal(p[i]));
            i += 1;
        }
    }
    elems.extend(p[i..].iter().map(|&c| Elem::Normal(c)));
    Ok(elems)
}

impl Spec {
    /// 引数の文字列を解釈する (GNU の `parse_str`)。
    pub fn parse(s: &[u8], utf8: bool, warn: &mut dyn FnMut(String)) -> Result<Spec, Error> {
        let es = unquote(s, warn);
        let elems = build_spec_list(&es, utf8)?;
        Ok(Spec {
            elems,
            tail: 0,
            state: BEGIN_STATE,
            length: 0,
            n_indefinite_repeats: 0,
            indefinite_repeat_element: 0,
            has_equiv_class: false,
            has_char_class: false,
            has_restricted_char_class: false,
        })
    }

    /// 次の 1 文字を返す (GNU の `get_next`)。終わりなら `None`。
    /// `[:upper:]`・`[:lower:]` から取り出した場合は `class` にそれを入れる。
    fn get_next(&mut self, class: &mut UlClass) -> Option<u8> {
        *class = UlClass::None;
        if self.state == BEGIN_STATE {
            self.tail = 0;
            self.state = NEW_ELEMENT;
        }
        loop {
            let elem = *self.elems.get(self.tail)?;
            let c = match elem {
                Elem::Normal(c) | Elem::Equiv(c) => {
                    self.advance();
                    c
                }
                Elem::Range(first, last) => {
                    let c = if self.state == NEW_ELEMENT {
                        first
                    } else {
                        self.state as u8 + 1
                    };
                    self.state = u64::from(c);
                    if c == last {
                        self.advance();
                    }
                    c
                }
                Elem::Class(cc) => {
                    *class = match cc {
                        CharClass::Lower => UlClass::Lower,
                        CharClass::Upper => UlClass::Upper,
                        _ => UlClass::None,
                    };
                    let c = if self.state == NEW_ELEMENT {
                        cc.next_member(0).expect("文字クラスは空でない")
                    } else {
                        self.state as u8
                    };
                    match cc.next_member(usize::from(c) + 1) {
                        Some(next) => self.state = u64::from(next),
                        None => self.advance(),
                    }
                    c
                }
                Elem::Repeat(c, n) => {
                    // 回数が 0 の繰り返しは何も表さない
                    if n == 0 {
                        self.advance();
                        continue;
                    }
                    if self.state == NEW_ELEMENT {
                        self.state = 0;
                    }
                    self.state += 1;
                    if self.state == n {
                        self.advance();
                    }
                    c
                }
            };
            return Some(c);
        }
    }

    /// 次の要素に進む (GNU の `skip_construct`)。
    fn advance(&mut self) {
        if self.tail < self.elems.len() {
            self.tail += 1;
        }
        self.state = NEW_ELEMENT;
    }

    /// 表す文字の集合 (GNU の `set_initialize`)。
    fn to_set(&self, complement: bool) -> ByteSet {
        let mut set = [false; N_CHARS];
        for &elem in &self.elems {
            elem.for_each_distinct(|c| set[usize::from(c)] = true);
        }
        if complement {
            for b in &mut set {
                *b = !*b;
            }
        }
        set
    }

    /// 長さ等の統計を取る (GNU の `get_spec_stats`)。
    fn compute_stats(&mut self) -> Result<(), Error> {
        let mut length: u64 = 0;
        self.n_indefinite_repeats = 0;
        self.has_equiv_class = false;
        self.has_restricted_char_class = false;
        self.has_char_class = false;
        for (idx, &elem) in self.elems.iter().enumerate() {
            let len = match elem {
                Elem::Normal(_) => 1,
                Elem::Range(first, last) => u64::from(last - first) + 1,
                Elem::Class(cc) => {
                    self.has_char_class = true;
                    if !matches!(cc, CharClass::Upper | CharClass::Lower) {
                        self.has_restricted_char_class = true;
                    }
                    cc.count()
                }
                Elem::Equiv(_) => {
                    self.has_equiv_class = true;
                    1
                }
                Elem::Repeat(_, n) => {
                    if n == 0 {
                        self.indefinite_repeat_element = idx;
                        self.n_indefinite_repeats += 1;
                    }
                    n
                }
            };
            length = match length.checked_add(len) {
                Some(l) if l <= REPEAT_COUNT_MAXIMUM => l,
                _ => return fail("too many characters in set"),
            };
        }
        self.length = length;
        Ok(())
    }

    /// 最後の文字を繰り返して `len` の長さに延ばす (GNU の `string2_extend`)。
    fn extend_to(&mut self, len: u64) -> Result<(), Error> {
        let c = match self.elems.last() {
            Some(&Elem::Normal(c)) | Some(&Elem::Repeat(c, _)) => c,
            Some(&Elem::Range(_, last)) => last,
            Some(&Elem::Class(_)) => {
                return fail(
                    "when translating with string1 longer than string2,\n\
                     the latter string must not end with a character class",
                );
            }
            // 等価クラスは検査で弾いており、長さが 0 でないので空でもない
            Some(&Elem::Equiv(_)) | None => unreachable!("string2_extend"),
        };
        self.elems.push(Elem::Repeat(c, len - self.length));
        self.length = len;
        Ok(())
    }

    /// 空でなく、1 種類の文字だけからなるか (GNU の `homogeneous_spec_list`)。
    fn is_homogeneous(&self) -> bool {
        let mut first: Option<u8> = None;
        let mut same = true;
        for &elem in &self.elems {
            elem.for_each_distinct(|c| match first {
                None => first = Some(c),
                Some(f) => same &= f == c,
            });
        }
        first.is_some() && same
    }
}

/// `[:upper:]`・`[:lower:]` の位置が揃っているかを検査し、大文字・小文字の変換に使う
/// 文字クラスの長さを 1 として数え直す (GNU の `validate_case_classes`)。
fn validate_case_classes(s1: &mut Spec, s2: &mut Spec, complement: bool) -> Result<(), Error> {
    if complement || !s2.has_char_class {
        return Ok(());
    }
    let n_upper = CharClass::Upper.count();
    let n_lower = CharClass::Lower.count();
    let (s1_tail, s2_tail) = (s1.tail, s2.tail);
    let mut s1_new_element = true;
    let mut s2_new_element = true;
    s1.state = BEGIN_STATE;
    s2.state = BEGIN_STATE;
    let (mut c1, mut c2) = (Some(0), Some(0));
    while c1.is_some() && c2.is_some() {
        let (mut class_s1, mut class_s2) = (UlClass::None, UlClass::None);
        c1 = s1.get_next(&mut class_s1);
        c2 = s2.get_next(&mut class_s2);
        // SET2 で大文字・小文字のクラスが始まるなら、SET1 でも同時に始まる必要がある
        if s2_new_element
            && class_s2 != UlClass::None
            && !(s1_new_element && class_s1 != UlClass::None)
        {
            return fail("misaligned [:upper:] and/or [:lower:] construct");
        }
        if class_s2 != UlClass::None {
            s1.advance();
            s2.advance();
            let n = |class| {
                if class == UlClass::Upper {
                    n_upper
                } else {
                    n_lower
                }
            };
            s1.length = s1.length.wrapping_sub(n(class_s1) - 1);
            s2.length = s2.length.wrapping_sub(n(class_s2) - 1);
        }
        s1_new_element = s1.state == NEW_ELEMENT;
        s2_new_element = s2.state == NEW_ELEMENT;
    }
    s1.tail = s1_tail;
    s2.tail = s2_tail;
    Ok(())
}

/// 処理の内容。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// `-s STRING1`: 圧縮だけ。
    Squeeze(Box<ByteSet>),
    /// `-d STRING1`: 削除だけ。
    Delete(Box<ByteSet>),
    /// `-ds STRING1 STRING2`: 削除してから圧縮する。
    DeleteSqueeze {
        delete: Box<ByteSet>,
        squeeze: Box<ByteSet>,
    },
    /// 変換 (`-s` があれば変換してから圧縮する)。
    Translate {
        table: Box<[u8; N_CHARS]>,
        squeeze: Option<Box<ByteSet>>,
    },
}

/// オプションと解釈済みの文字列から [`Plan`] を作る。
#[derive(Clone, Copy, Debug, Default)]
pub struct Flags {
    pub complement: bool,
    pub delete: bool,
    pub squeeze: bool,
    pub truncate_set1: bool,
}

/// 検査 (GNU の `validate`) を行い、処理の表を作る (GNU の `main` の後半)。
pub fn plan(mut s1: Spec, mut s2: Option<Spec>, flags: Flags) -> Result<Plan, Error> {
    let translating = s2.is_some() && !flags.delete;

    // validate
    s1.compute_stats()?;
    if flags.complement {
        let set = s1.to_set(false);
        s1.length = set.iter().filter(|&&b| !b).count() as u64;
    }
    if s1.n_indefinite_repeats > 0 {
        return fail("the [c*] repeat construct may not appear in string1");
    }
    if let Some(s2) = s2.as_mut() {
        s2.compute_stats()?;
        if s1.length >= s2.length && s2.n_indefinite_repeats == 1 {
            let idx = s2.indefinite_repeat_element;
            if let Elem::Repeat(c, _) = s2.elems[idx] {
                s2.elems[idx] = Elem::Repeat(c, s1.length - s2.length);
            }
            s2.length = s1.length;
        }
        if s2.n_indefinite_repeats > 1 {
            return fail("only one [c*] repeat construct may appear in string2");
        }
        if translating {
            if s2.has_equiv_class {
                return fail("[=c=] expressions may not appear in string2 when translating");
            }
            if s2.has_restricted_char_class {
                return fail(
                    "when translating, the only character classes that may appear in\n\
                     string2 are 'upper' and 'lower'",
                );
            }
            validate_case_classes(&mut s1, s2, flags.complement)?;
            if s1.length > s2.length && !flags.truncate_set1 {
                if s2.length == 0 {
                    return fail("when not truncating set1, string2 must be non-empty");
                }
                s2.extend_to(s1.length)?;
            }
            if flags.complement
                && s1.has_char_class
                && !(s2.length == s1.length && s2.is_homogeneous())
            {
                return fail(
                    "when translating with complemented character classes,\n\
                     string2 must map all characters in the domain to one",
                );
            }
        } else if s2.n_indefinite_repeats > 0 {
            return fail("the [c*] construct may appear in string2 only when translating");
        }
    }

    let plan = match s2 {
        None if flags.squeeze => Plan::Squeeze(Box::new(s1.to_set(flags.complement))),
        None => Plan::Delete(Box::new(s1.to_set(flags.complement))),
        Some(s2) if flags.delete => Plan::DeleteSqueeze {
            delete: Box::new(s1.to_set(flags.complement)),
            squeeze: Box::new(s2.to_set(false)),
        },
        Some(mut s2) => {
            let table = translation_table(&mut s1, &mut s2, flags.complement);
            Plan::Translate {
                table,
                squeeze: flags.squeeze.then(|| Box::new(s2.to_set(false))),
            }
        }
    };
    Ok(plan)
}

/// 変換表を作る。
fn translation_table(s1: &mut Spec, s2: &mut Spec, complement: bool) -> Box<[u8; N_CHARS]> {
    let mut xlate = Box::new([0u8; N_CHARS]);
    for (i, x) in xlate.iter_mut().enumerate() {
        *x = i as u8;
    }
    let mut class = UlClass::None;
    if complement {
        let in_s1 = s1.to_set(false);
        s2.state = BEGIN_STATE;
        for i in 0..N_CHARS {
            if !in_s1[i] {
                // -t で SET2 が短い場合 (`tr -cs A-Za-z0-9 '\012'` 等) はここで終わる
                let Some(c) = s2.get_next(&mut class) else {
                    break;
                };
                xlate[i] = c;
            }
        }
        return xlate;
    }
    s1.state = BEGIN_STATE;
    s2.state = BEGIN_STATE;
    loop {
        let (mut class_s1, mut class_s2) = (UlClass::None, UlClass::None);
        let c1 = s1.get_next(&mut class_s1);
        let c2 = s2.get_next(&mut class_s2);
        match (class_s1, class_s2) {
            (UlClass::Lower, UlClass::Upper) => {
                for c in b'a'..=b'z' {
                    xlate[usize::from(c)] = c.to_ascii_uppercase();
                }
            }
            (UlClass::Upper, UlClass::Lower) => {
                for c in b'A'..=b'Z' {
                    xlate[usize::from(c)] = c.to_ascii_lowercase();
                }
            }
            _ => {
                let (Some(c1), Some(c2)) = (c1, c2) else {
                    break;
                };
                xlate[usize::from(c1)] = c2;
            }
        }
        // 大文字・小文字の変換ではクラスの残りを読み飛ばす
        if class_s2 != UlClass::None {
            s1.advance();
            s2.advance();
        }
    }
    xlate
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Spec {
        Spec::parse(s.as_bytes(), false, &mut |w| panic!("warning: {w}")).unwrap()
    }

    fn expand(s: &str) -> Vec<u8> {
        let mut spec = parse(s);
        let mut out = Vec::new();
        let mut class = UlClass::None;
        spec.state = BEGIN_STATE;
        while let Some(c) = spec.get_next(&mut class) {
            out.push(c);
        }
        out
    }

    fn parse_err(s: &str) -> String {
        Spec::parse(s.as_bytes(), false, &mut |_| {}).unwrap_err().0
    }

    fn translate(s1: &str, s2: &str, flags: Flags) -> Result<Box<[u8; N_CHARS]>, Error> {
        match plan(parse(s1), Some(parse(s2)), flags)? {
            Plan::Translate { table, .. } => Ok(table),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn escapes() {
        assert_eq!(expand(r"\n\t\\\a\b\f\r\v"), b"\n\t\\\x07\x08\x0c\r\x0b");
        assert_eq!(expand(r"\101\0\12x\q"), b"A\0\nxq");
        let mut warnings = Vec::new();
        let spec = Spec::parse(br"\400\", false, &mut |w| warnings.push(w)).unwrap();
        assert_eq!(spec.elems.len(), 3);
        assert_eq!(
            warnings,
            [
                "warning: the ambiguous octal escape \\400 is being\n\tinterpreted as the 2-byte sequence \\040, 0",
                "warning: an unescaped backslash at end of string is not portable",
            ]
        );
    }

    #[test]
    fn constructs() {
        assert_eq!(expand("a-d[y*3]"), b"abcdyyy");
        assert_eq!(expand("[:digit:]"), b"0123456789");
        assert_eq!(expand("[=x=]"), b"x");
        assert_eq!(expand("[x*010]").len(), 8);
        assert_eq!(expand("[x*]"), b"");
        assert_eq!(expand("[:*3]"), b":::");
        assert_eq!(expand("a-"), b"a-");
        assert_eq!(expand(r"a\-z"), b"a-z");
        assert_eq!(expand("[a"), b"[a");
    }

    #[test]
    fn parse_errors() {
        assert_eq!(
            parse_err("z-a"),
            "range-endpoints of 'z-a' are in reverse collating sequence order"
        );
        assert_eq!(parse_err("[:foo:]"), "invalid character class 'foo'");
        assert_eq!(parse_err("[::]"), "missing character class name '[::]'");
        assert_eq!(
            parse_err("[==]"),
            "missing equivalence class character '[==]'"
        );
        assert_eq!(
            parse_err("[=ab=]"),
            "ab: equivalence class operand must be a single character"
        );
        assert_eq!(
            parse_err("[a*1x]"),
            "invalid repeat count '1x' in [c*n] construct"
        );
        assert_eq!(
            parse_err("[a*08]"),
            "invalid repeat count '08' in [c*n] construct"
        );
    }

    #[test]
    fn case_conversion() {
        let t = translate("[:lower:]", "[:upper:]", Flags::default()).unwrap();
        assert_eq!(t[usize::from(b'q')], b'Q');
        assert_eq!(t[usize::from(b'Q')], b'Q');
        assert_eq!(
            translate("a-z", "[:upper:]", Flags::default())
                .unwrap_err()
                .0,
            "misaligned [:upper:] and/or [:lower:] construct"
        );
    }

    #[test]
    fn extends_string2() {
        let t = translate("a-e", "xy", Flags::default()).unwrap();
        assert_eq!(&t[usize::from(b'a')..=usize::from(b'f')], b"xyyyyf");
        let flags = Flags {
            truncate_set1: true,
            ..Flags::default()
        };
        let t = translate("a-e", "xy", flags).unwrap();
        assert_eq!(&t[usize::from(b'a')..=usize::from(b'f')], b"xycdef");
        let t = translate("a-e", "x[y*]z", Flags::default()).unwrap();
        assert_eq!(&t[usize::from(b'a')..=usize::from(b'f')], b"xyyyzf");
    }
}
