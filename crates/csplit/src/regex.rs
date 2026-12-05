//! csplit の `/REGEXP/` と `%REGEXP%` に使う正規表現 (glibc の `re_compile_pattern` +
//! `re_search` 互換)。
//!
//! tac (`crates/tac/src/regex.rs`) の実装を写して構文を csplit 用に変えたもの (後で
//! fsh-common に共通化する前提)。GNU csplit は `re_syntax_options` を
//! `RE_SYNTAX_POSIX_BASIC & ~RE_CONTEXT_INVALID_DUP & ~RE_NO_EMPTY_RANGES` にして
//! `re_compile_pattern` を呼ぶ。主な規則は次のとおり。
//!
//! - `*` と、GNU 拡張の `\+` `\?` は後置演算子 (`+` `?` はリテラル)。区間指定 `\{m,n\}`
//!   (`\{n\}` `\{m,\}` `\{,n\}`) がある。式の先頭 (パターンの先頭・`\(` や `\|` の直後・
//!   アンカーの直後) ではリテラル (`\{` は `{`)。後置演算子は重ねられる (`a**`)。
//! - `\(` `\)` がグループ、`\|` が選択、`\1`〜`\9` が後方参照。`(` `)` `|` `{` `}` はリテラル。
//! - `^` はパターンの先頭・`\(` や `\|` の直後だけアンカー、`$` はパターンの末尾・`\)` や `\|` の
//!   直前だけアンカー。
//! - `.` は NUL 以外 (改行を含む)。`[...]` では `[:alpha:]` 等の文字クラス・`[.x.]`・`[=x=]` が
//!   使え、`[z-a]` のような空の範囲もエラーにしない。`[^...]` は改行にも一致する。
//! - GNU 拡張の `\w` `\W` `\s` `\S` `\b` `\B` `\<` `\>` `` \` `` `\'`。
//!
//! UTF-8 ロケールでは glibc と同じく 2 つの方式を使い分ける。
//!
//! - バイト単位 (glibc の `optimize_utf8`): パターンが ASCII だけの角括弧式・`.`・リテラル・
//!   行/バッファのアンカー等だけでできている場合。開始位置は任意のバイトで、`.` は正しい
//!   UTF-8 の 1 文字 (glibc の `OP_UTF8_PERIOD` と同じ判定) か NUL 以外の ASCII に一致する。
//! - 文字単位: 範囲・否定・非 ASCII・文字クラスを含む角括弧式、`\w` 等、単語のアンカーを含む
//!   場合。開始位置は文字の先頭だけで、`.` や角括弧式は 1 文字に一致し、不正なバイトには
//!   一致しない。

use std::collections::{HashMap, HashSet};
use std::fmt;

/// パターンのエラー (glibc の `re_compile_pattern` の文言)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    BadPat,
    Collate,
    Escape,
    Subreg,
    Brack,
    Paren,
    Range,
    RParen,
    BadBr,
    EBrace,
    ESize,
    CType,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::BadPat => "Invalid regular expression",
            Error::Collate => "Invalid collation character",
            Error::Escape => "Trailing backslash",
            Error::Subreg => "Invalid back reference",
            Error::Brack => "Unmatched [, [^, [:, [., or [=",
            Error::Paren => "Unmatched ( or \\(",
            Error::Range => "Invalid range end",
            Error::RParen => "Unmatched ) or \\)",
            Error::BadBr => "Invalid content of \\{\\}",
            Error::EBrace => "Unmatched \\{",
            Error::ESize => "Regular expression too big",
            Error::CType => "Invalid character class name",
        })
    }
}

/// 位置の条件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Look {
    /// `^`
    LineStart,
    /// `$`
    LineEnd,
    /// `` \` ``
    BufStart,
    /// `\'`
    BufEnd,
    /// `\b`
    WordBoundary,
    /// `\B`
    NotWordBoundary,
    /// `\<`
    WordStart,
    /// `\>`
    WordEnd,
}

/// 256 ビットのバイト集合。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ByteSet([u64; 4]);

impl ByteSet {
    fn insert(&mut self, b: u8) {
        self.0[usize::from(b >> 6)] |= 1 << (b & 63);
    }

    fn contains(&self, b: u8) -> bool {
        self.0[usize::from(b >> 6)] & (1 << (b & 63)) != 0
    }

    fn all() -> Self {
        ByteSet([u64::MAX; 4])
    }

    fn union(&mut self, other: &ByteSet) {
        for (a, b) in self.0.iter_mut().zip(other.0) {
            *a |= b;
        }
    }

    fn negate(&mut self) {
        for a in &mut self.0 {
            *a = !*a;
        }
    }
}

/// 文字の述語 (`\w` `\s` と角括弧式の文字クラス)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pred {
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
    fn from_class_name(name: &[u8]) -> Option<Pred> {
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
    fn matches_byte(self, b: u8) -> bool {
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
}

/// 文字単位の角括弧式 (UTF-8 の文字単位の方式)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Class {
    /// ASCII の文字の集合 (否定を適用済み)。
    ascii: ByteSet,
    /// 非 ASCII の文字の範囲。
    ranges: Vec<(u32, u32)>,
    preds: Vec<Pred>,
    negate: bool,
}

impl Class {
    fn matches(&self, c: char) -> bool {
        if c.is_ascii() {
            return self.ascii.contains(c as u8);
        }
        let cp = u32::from(c);
        let hit = self.ranges.iter().any(|&(lo, hi)| lo <= cp && cp <= hi)
            || self.preds.iter().any(|&p| pred_matches(p, c));
        hit != self.negate
    }
}

/// 非 ASCII の文字の分類 (glibc の C.UTF-8 の `iswalpha` 等を Unicode の性質で近似する)。
fn pred_matches(p: Pred, c: char) -> bool {
    match p {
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
fn is_word_char(c: char) -> bool {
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

fn is_ascii_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_ascii_space(b: u8) -> bool {
    matches!(b, b'\t'..=b'\r' | b' ')
}

/// 構文木。
#[derive(Clone, Debug)]
enum Node {
    Empty,
    Byte(u8),
    /// バイトの集合 (C ロケール、または UTF-8 のバイト単位の方式の ASCII だけの角括弧式)。
    Set(ByteSet),
    /// `.`
    Any,
    /// UTF-8 の文字単位の角括弧式・`\w` 等。
    Class(Box<Class>),
    Look(Look),
    Group(Box<Node>, usize),
    Backref(usize),
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Star(Box<Node>),
    Plus(Box<Node>),
    Quest(Box<Node>),
}

/// 命令。
#[derive(Clone, Debug)]
enum Inst {
    Byte(u8),
    Set(ByteSet),
    /// `.` (C ロケールでは NUL 以外の 1 バイト、UTF-8 では 1 文字)。
    Any,
    Class(Box<Class>),
    Look(Look),
    Split(usize, usize),
    Jmp(usize),
    Save(usize),
    Backref(usize),
    /// 繰り返しの本体に入った位置を記録する (後方参照ありの探索で空の繰り返しを止める)。
    Mark(usize),
    /// 繰り返しの本体が空でなかったことを確認する。
    /// 空だった場合は、そこで得たグループの値を保ったまま繰り返しの出口 (2 つ目) へ進む
    /// (glibc と同じく空の反復を 1 回だけ許す)。
    Check(usize, usize),
    /// 繰り返しを抜けたので、記録した位置を消す (状態の数を減らす)。
    Unmark(usize),
    Match,
}

/// 照合の方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// 1 バイト = 1 文字 (C ロケール)。
    Bytes,
    /// UTF-8 のバイト単位の方式 (glibc の `optimize_utf8`)。
    Utf8Bytes,
    /// UTF-8 の文字単位の方式。
    Utf8Chars,
}

/// 後方参照の対象にできるグループの数 (`\1`〜`\9`)。
const MAX_REF_GROUPS: usize = 9;

/// コンパイル済みの正規表現。
#[derive(Debug)]
pub struct Regex {
    prog: Vec<Inst>,
    mode: Mode,
    has_backref: bool,
    /// 後方参照されるグループ (1〜9) の、状態の中での番号。
    cap_index: [Option<usize>; MAX_REF_GROUPS + 1],
    /// 後方参照の照合で記録する状態の数の上限 ([`MAX_STATES`]。テストでは小さくする)。
    max_states: usize,
    n_marks: usize,
    /// 一致の先頭になりうるバイト (glibc の fastmap)。
    prefilter: Prefilter,
    /// 空文字列に一致しうるか (すべての位置が候補になる)。
    can_be_empty: bool,
    pike: std::cell::RefCell<Pike>,
    /// 遅延 DFA (使えるパターンだけ)。
    dfa: Option<std::cell::RefCell<Dfa>>,
    /// パターンが固定の文字列なら、その照合方法。
    literal: Option<Literal>,
    /// 一致に必ず含まれる固定の文字列 (含まない行はすぐに不一致とする)。
    required: Option<memchr::memmem::Finder<'static>>,
}

/// 一致に必ず含まれる、最も長い固定のバイト列 (最上位の連接の中で続くリテラル)。
fn required_literal(node: &Node) -> Option<Vec<u8>> {
    let items: &[Node] = match node {
        Node::Concat(v) => v,
        n => std::slice::from_ref(n),
    };
    let mut best: Vec<u8> = Vec::new();
    let mut cur: Vec<u8> = Vec::new();
    for item in items {
        match item {
            Node::Byte(b) => cur.push(*b),
            Node::Concat(v) if v.iter().all(|n| matches!(n, Node::Byte(_))) => {
                cur.extend(v.iter().filter_map(|n| match n {
                    Node::Byte(b) => Some(*b),
                    _ => None,
                }));
            }
            _ => {
                if cur.len() > best.len() {
                    best = std::mem::take(&mut cur);
                }
                cur.clear();
            }
        }
    }
    if cur.len() > best.len() {
        best = cur;
    }
    (!best.is_empty()).then_some(best)
}

/// 固定の文字列のパターン (1 行の中での照合を `memmem` 等で行う)。
#[derive(Debug)]
enum Literal {
    /// `abc`
    Anywhere(Vec<u8>),
    /// `^abc`
    Prefix(Vec<u8>),
    /// `abc$`
    Suffix(Vec<u8>),
    /// `^abc$`
    Whole(Vec<u8>),
}

impl Literal {
    /// 構文木が (行頭・行末のアンカー付きの) 固定の文字列なら、その照合方法を返す。
    /// 1 行は改行を含まないので、`^` `$` は行の先頭・末尾にだけ一致する。
    fn of(node: &Node) -> Option<Literal> {
        let items: &[Node] = match node {
            Node::Concat(v) => v,
            n => std::slice::from_ref(n),
        };
        let mut bytes = Vec::new();
        let mut start = false;
        let mut end = false;
        for (i, item) in items.iter().enumerate() {
            match item {
                Node::Byte(b) if !end => bytes.push(*b),
                Node::Concat(v) if !end => {
                    for n in v {
                        let Node::Byte(b) = n else { return None };
                        bytes.push(*b);
                    }
                }
                Node::Look(Look::LineStart | Look::BufStart) if i == 0 => start = true,
                Node::Look(Look::LineEnd | Look::BufEnd) if i + 1 == items.len() => end = true,
                _ => return None,
            }
        }
        Some(match (start, end) {
            (false, false) => Literal::Anywhere(bytes),
            (true, false) => Literal::Prefix(bytes),
            (false, true) => Literal::Suffix(bytes),
            (true, true) => Literal::Whole(bytes),
        })
    }
}

impl Regex {
    /// `pattern` をコンパイルする。`utf8` は LC_CTYPE が UTF-8 かどうか。
    pub fn new(pattern: &[u8], utf8: bool) -> Result<Regex, Error> {
        let mut parser = ParserState {
            pat: pattern,
            pos: 0,
            utf8,
            n_groups: 0,
            completed: 0,
            needs_chars: false,
            has_backref: false,
            referenced: 0,
        };
        let node = parser.parse_reg_exp(0)?;
        if parser.pos < pattern.len() {
            // 対応しない `\)`
            return Err(Error::RParen);
        }
        let mode = if !utf8 {
            Mode::Bytes
        } else if parser.needs_chars {
            Mode::Utf8Chars
        } else {
            Mode::Utf8Bytes
        };
        let node = if mode == Mode::Utf8Chars {
            to_char_mode(node)
        } else {
            node
        };
        let literal = Literal::of(&node);
        let required =
            required_literal(&node).map(|r| memchr::memmem::Finder::new(&r).into_owned());
        let mut c = Compiler {
            prog: Vec::new(),
            n_marks: 0,
        };
        c.compile(&node);
        c.prog.push(Inst::Match);
        let (first, can_be_empty) = first_bytes(&c.prog, mode);
        let n = c.prog.len();
        let mut re = Regex {
            prog: c.prog,
            mode,
            has_backref: parser.has_backref,
            max_states: MAX_STATES,
            cap_index: {
                let mut idx = [None; MAX_REF_GROUPS + 1];
                let mut n = 0;
                for (g, slot) in idx.iter_mut().enumerate() {
                    if parser.referenced & (1 << g) != 0 {
                        *slot = Some(n);
                        n += 1;
                    }
                }
                idx
            },
            n_marks: c.n_marks,
            prefilter: Prefilter::new(&first),
            can_be_empty,
            pike: std::cell::RefCell::new(Pike::new(n)),
            dfa: None,
            literal,
            required,
        };
        re.dfa = Dfa::new(&re).map(std::cell::RefCell::new);
        Ok(re)
    }

    /// `hay` (glibc の `re_search` に渡す 1 行) のどこかに一致するか。
    ///
    /// GNU csplit は `re_search (re, line, len, 0, len, NULL)` の結果が -1 かどうかだけを見る。
    pub fn is_match(&self, hay: &[u8]) -> Result<bool, SearchError> {
        match &self.literal {
            Some(Literal::Anywhere(lit)) => {
                return Ok(memchr::memmem::find(hay, lit).is_some());
            }
            Some(Literal::Prefix(lit)) => return Ok(hay.starts_with(lit)),
            Some(Literal::Suffix(lit)) => return Ok(hay.ends_with(lit)),
            Some(Literal::Whole(lit)) => return Ok(hay == &lit[..]),
            None => {}
        }
        if let Some(req) = &self.required {
            if req.find(hay).is_none() {
                return Ok(false);
            }
        }
        if let Some(dfa) = &self.dfa {
            let maybe = dfa.borrow_mut().any_match(self, hay);
            // 後方参照を含むパターンでは一致しうるかだけがわかる
            if !maybe || !self.has_backref {
                return Ok(maybe);
            }
        }
        if !self.has_backref {
            return Ok(self.pike.borrow_mut().any_match(self, hay));
        }
        // 後方参照の照合で調べた状態。一致が見つかったら探索を終えるので、それまでに記録した
        // 状態からは一致に到達できない。よって開始位置をまたいで共有できる (上限を超えたら捨てる)
        let mut seen = Seen::new();
        let mut s = 0;
        while s <= hay.len() {
            if !self.can_be_empty {
                match self.next_candidate(hay, s) {
                    Some(c) => s = c,
                    None => return Ok(false),
                }
            }
            let boundary =
                self.mode != Mode::Utf8Chars || s == hay.len() || is_char_boundary(hay, s);
            if boundary && self.longest_at(hay, s, &mut seen)?.is_some() {
                return Ok(true);
            }
            s += 1;
        }
        Ok(false)
    }

    /// `s` 以上で先頭のバイトが一致しうる最小の位置。
    fn next_candidate(&self, hay: &[u8], s: usize) -> Option<usize> {
        let window = hay.get(s..)?;
        let i = match &self.prefilter {
            Prefilter::One(a) => memchr::memchr(*a, window),
            Prefilter::Two(a, b) => memchr::memchr2(*a, *b, window),
            Prefilter::Three(a, b, c) => memchr::memchr3(*a, *b, *c, window),
            Prefilter::Table(t) => window.iter().position(|&b| t[usize::from(b)]),
        }?;
        Some(s + i)
    }

    /// 位置 `s` から始まる最長一致の終端。
    fn longest_at(
        &self,
        hay: &[u8],
        s: usize,
        seen: &mut Seen,
    ) -> Result<Option<usize>, SearchError> {
        if self.has_backref {
            // 後方参照を任意のバイト列とみなした照合 (本来の一致を必ず含む) で先に弾く
            // (glibc が DFA で候補を絞るのと同じ考え方)。この照合は一致の有無だけを調べ、
            // 最初に一致に届いたら終える (最長の終端まで走ると、一致しない開始位置ごとに
            // バッファの末尾まで進み 2 乗の時間がかかる)
            match self.pike.borrow_mut().run(self, hay, s) {
                Some(_) => self.backtrack(hay, s, seen),
                None => Ok(None),
            }
        } else {
            Ok(self.pike.borrow_mut().run(self, hay, s))
        }
    }

    /// 消費する命令 `inst` が位置 `pos` で一致したときの長さ。
    fn step(&self, inst: &Inst, hay: &[u8], pos: usize) -> Option<usize> {
        let b = *hay.get(pos)?;
        match inst {
            Inst::Byte(c) => (b == *c).then_some(1),
            Inst::Set(set) => set.contains(b).then_some(1),
            Inst::Any => match self.mode {
                Mode::Bytes => (b != 0).then_some(1),
                Mode::Utf8Bytes => utf8_period(hay, pos),
                Mode::Utf8Chars => match decode(hay, pos) {
                    Some((c, n)) if c != '\0' => Some(n),
                    _ => None,
                },
            },
            Inst::Class(class) => match decode(hay, pos) {
                Some((c, n)) if class.matches(c) => Some(n),
                _ => None,
            },
            _ => None,
        }
    }

    /// 位置の条件 `look` が位置 `pos` で成り立つか。
    fn look(&self, look: Look, hay: &[u8], pos: usize) -> bool {
        match look {
            Look::LineStart => pos == 0 || hay[pos - 1] == b'\n',
            Look::LineEnd => pos == hay.len() || hay[pos] == b'\n',
            Look::BufStart => pos == 0,
            Look::BufEnd => pos == hay.len(),
            Look::WordBoundary => self.word_before(hay, pos) != self.word_after(hay, pos),
            Look::NotWordBoundary => self.word_before(hay, pos) == self.word_after(hay, pos),
            Look::WordStart => !self.word_before(hay, pos) && self.word_after(hay, pos),
            Look::WordEnd => self.word_before(hay, pos) && !self.word_after(hay, pos),
        }
    }

    fn word_after(&self, hay: &[u8], pos: usize) -> bool {
        if pos >= hay.len() {
            return false;
        }
        match self.mode {
            // 不正なバイトは glibc と同じくその値の文字 (Latin-1) とみなす
            Mode::Utf8Chars => {
                is_word_char(decode(hay, pos).map_or(char::from(hay[pos]), |(c, _)| c))
            }
            _ => is_ascii_word(hay[pos]),
        }
    }

    fn word_before(&self, hay: &[u8], pos: usize) -> bool {
        if pos == 0 {
            return false;
        }
        match self.mode {
            Mode::Utf8Chars => {
                is_word_char(decode_before(hay, pos).unwrap_or(char::from(hay[pos - 1])))
            }
            _ => is_ascii_word(hay[pos - 1]),
        }
    }

    /// 後方参照を含む場合の照合 (すべての経路を調べて最長の終端を求める)。
    ///
    /// 同じ状態から到達できる終端は同じなので、一度調べた状態は記録しておき、たどり直さない。
    /// 状態は (命令, 位置, 後方参照されるグループの位置, 各繰り返しで本体に入ってから
    /// 1 バイト以上進んだかのビット)。`seen` は同じ `search_backward` の中で前の開始位置から
    /// 調べた状態 (一致に到達できないもの)。記録した状態が [`MAX_STATES`] を超えたとき、
    /// 前の開始位置から引き継いだ状態があれば捨てて続ける (記録は高速化のためだけのもの)。
    /// この開始位置の照合だけで超えたら、glibc の `re_search` がメモリ不足で -2 を返すのに
    /// ならってエラーにする。
    fn backtrack(
        &self,
        hay: &[u8],
        s: usize,
        seen: &mut Seen,
    ) -> Result<Option<usize>, SearchError> {
        const UNSET: usize = usize::MAX;
        // 状態のキーは位置を u32 に詰める (未設定の u32::MAX と区別できる長さまで)
        if hay.len() >= u32::MAX as usize {
            return Err(SearchError);
        }
        let n_caps = 2 * self.cap_index.iter().flatten().count();
        let n_words = self.n_marks.div_ceil(usize::BITS as usize);
        /// `slots` は後方参照されるグループの位置と、繰り返しの進捗のビット (1 なら進んだか
        /// 繰り返しの外)。
        struct Thread {
            pc: usize,
            pos: usize,
            slots: Box<[usize]>,
        }
        let mut init = vec![UNSET; n_caps + n_words];
        init[n_caps..].fill(usize::MAX);
        let mut stack = vec![Thread {
            pc: 0,
            pos: s,
            slots: init.into_boxed_slice(),
        }];
        let bit = |k: usize| {
            (
                n_caps + k / usize::BITS as usize,
                1usize << (k % usize::BITS as usize),
            )
        };
        // 前の開始位置から引き継いだ状態があるか
        let mut inherited = !seen.is_empty();
        let mut best: Option<usize> = None;
        while let Some(mut t) = stack.pop() {
            loop {
                match &self.prog[t.pc] {
                    Inst::Match => {
                        best = best.max(Some(t.pos));
                        break;
                    }
                    Inst::Jmp(x) => t.pc = *x,
                    Inst::Split(x, y) => {
                        if !seen.insert(state_key(t.pc, t.pos, &t.slots, n_caps)) {
                            break;
                        }
                        if seen.len() > self.max_states {
                            if !inherited {
                                return Err(SearchError);
                            }
                            seen.clear();
                            inherited = false;
                        }
                        stack.push(Thread {
                            pc: *y,
                            pos: t.pos,
                            slots: t.slots.clone(),
                        });
                        t.pc = *x;
                    }
                    Inst::Save(slot) => {
                        // 後方参照されないグループの位置は結果に影響しないので記録しない
                        if let Some(Some(ci)) = self.cap_index.get(slot / 2) {
                            t.slots[2 * ci + slot % 2] = t.pos;
                        }
                        t.pc += 1;
                    }
                    Inst::Mark(k) => {
                        let (w, m) = bit(*k);
                        t.slots[w] &= !m;
                        t.pc += 1;
                    }
                    Inst::Unmark(k) => {
                        let (w, m) = bit(*k);
                        t.slots[w] |= m;
                        t.pc += 1;
                    }
                    Inst::Check(k, exit) => {
                        let (w, m) = bit(*k);
                        if t.slots[w] & m == 0 {
                            // 空の反復: 繰り返しを抜ける (グループの値は空のまま確定する)
                            t.pc = *exit;
                        } else {
                            t.pc += 1;
                        }
                    }
                    Inst::Look(l) => {
                        if !self.look(*l, hay, t.pos) {
                            break;
                        }
                        t.pc += 1;
                    }
                    Inst::Backref(g) => {
                        let Some(ci) = self.cap_index[*g] else { break };
                        let (a, b) = (t.slots[2 * ci], t.slots[2 * ci + 1]);
                        if a == UNSET || b == UNSET {
                            break;
                        }
                        let len = b - a;
                        if hay.len() - t.pos < len || hay[a..b] != hay[t.pos..t.pos + len] {
                            break;
                        }
                        if len > 0 {
                            t.slots[n_caps..].fill(usize::MAX);
                        }
                        t.pos += len;
                        t.pc += 1;
                    }
                    inst => match self.step(inst, hay, t.pos) {
                        Some(n) => {
                            t.slots[n_caps..].fill(usize::MAX);
                            t.pos += n;
                            t.pc += 1;
                        }
                        None => break,
                    },
                }
            }
            if best == Some(hay.len()) {
                break;
            }
        }
        Ok(best)
    }
}

/// 後方参照・単語のアンカー・多バイトの照合を含まないパターンの照合に使う遅延 DFA
/// (Pike VM の命令列から状態を必要になった時点で作る)。
///
/// 状態は「その位置で生きている消費命令 (と `Match`・行末のアンカー) の集合」で、どの位置からも
/// 一致を始められるよう、遷移のたびに開始状態 (命令 0) の閉包を加える。1 行は改行を含まないので、
/// 行頭・バッファの先頭のアンカーは位置 0 だけ、行末・バッファの末尾のアンカーは行末だけで
/// 成り立つ。行末のアンカーは遷移では通さずに集合に残し、行末で通したときに一致に届くかを調べる。
#[derive(Debug)]
struct Dfa {
    /// 状態ごとの集合。
    sets: Vec<Box<[u32]>>,
    index: HashMap<Box<[u32]>, u32>,
    /// 状態ごとの遷移 (未計算は [`UNKNOWN`])。
    trans: Vec<[u32; 256]>,
    /// 状態が `Match` を含むか。
    accept: Vec<bool>,
    /// 行末で一致に届くか (未計算は `None`)。
    accept_at_end: Vec<Option<bool>>,
    /// 位置 0 の状態。
    start: u32,
    /// 何も進行していない状態 (位置 1 以降の開始状態だけ)。
    idle: u32,
    /// 閉包の計算に使う作業領域。
    stack: Vec<usize>,
    seen: Vec<bool>,
}

const UNKNOWN: u32 = u32::MAX;

/// 作る状態の数の上限 (超えたらすべて捨てて作り直す)。
const MAX_DFA_STATES: usize = 4096;

impl Dfa {
    /// `prog` が DFA で照合できるなら作る。後方参照は任意のバイト列とみなす (後方参照を
    /// 含むパターンでは、一致しない行を先に弾くために使う)。
    fn new(re: &Regex) -> Option<Dfa> {
        for inst in &re.prog {
            match inst {
                Inst::Class(_) => return None,
                Inst::Any if re.mode != Mode::Bytes => return None,
                Inst::Look(
                    Look::WordBoundary | Look::NotWordBoundary | Look::WordStart | Look::WordEnd,
                ) => return None,
                _ => {}
            }
        }
        let mut dfa = Dfa {
            sets: Vec::new(),
            index: HashMap::new(),
            trans: Vec::new(),
            accept: Vec::new(),
            accept_at_end: Vec::new(),
            start: 0,
            idle: 0,
            stack: Vec::new(),
            seen: vec![false; re.prog.len()],
        };
        dfa.reset(re);
        Some(dfa)
    }

    /// 状態をすべて捨てて、開始状態だけにする。
    fn reset(&mut self, re: &Regex) {
        self.sets.clear();
        self.index.clear();
        self.trans.clear();
        self.accept.clear();
        self.accept_at_end.clear();
        let start = self.closure(re, &[0], true);
        self.start = self.intern(re, start);
        let idle = self.closure(re, &[0], false);
        self.idle = self.intern(re, idle);
    }

    /// `pcs` から空遷移で届く命令の集合 (消費命令・`Match`・行末のアンカー)。
    fn closure(&mut self, re: &Regex, pcs: &[usize], at_start: bool) -> Vec<u32> {
        self.seen.fill(false);
        let mut out = Vec::new();
        self.stack.extend(pcs.iter().rev());
        while let Some(pc) = self.stack.pop() {
            if std::mem::replace(&mut self.seen[pc], true) {
                continue;
            }
            match &re.prog[pc] {
                Inst::Jmp(x) => self.stack.push(*x),
                Inst::Split(x, y) => {
                    self.stack.push(*y);
                    self.stack.push(*x);
                }
                Inst::Save(_) | Inst::Mark(_) | Inst::Check(..) | Inst::Unmark(_) => {
                    self.stack.push(pc + 1)
                }
                Inst::Look(Look::LineStart | Look::BufStart) => {
                    if at_start {
                        self.stack.push(pc + 1);
                    }
                }
                Inst::Backref(_) => {
                    // 空にも、任意のバイト列にも一致するとみなす
                    out.push(pc as u32);
                    self.stack.push(pc + 1);
                }
                _ => out.push(pc as u32),
            }
        }
        out.sort_unstable();
        out
    }

    fn intern(&mut self, re: &Regex, set: Vec<u32>) -> u32 {
        if let Some(&id) = self.index.get(&set[..]) {
            return id;
        }
        let id = self.sets.len() as u32;
        let accept = set
            .iter()
            .any(|&pc| matches!(re.prog[pc as usize], Inst::Match));
        let set = set.into_boxed_slice();
        self.index.insert(set.clone(), id);
        self.sets.push(set);
        self.trans.push([UNKNOWN; 256]);
        self.accept.push(accept);
        self.accept_at_end.push(None);
        id
    }

    /// 状態 `s` からバイト `b` で移る状態。
    fn next(&mut self, re: &Regex, s: u32, b: u8) -> u32 {
        let t = self.trans[s as usize][usize::from(b)];
        if t != UNKNOWN {
            return t;
        }
        let mut targets = vec![0usize];
        for &pc in self.sets[s as usize].iter() {
            match &re.prog[pc as usize] {
                Inst::Byte(c) if *c == b => targets.push(pc as usize + 1),
                Inst::Set(set) if set.contains(b) => targets.push(pc as usize + 1),
                Inst::Any if b != 0 => targets.push(pc as usize + 1),
                Inst::Backref(_) => targets.push(pc as usize),
                _ => {}
            }
        }
        let set = self.closure(re, &targets, false);
        if self.sets.len() >= MAX_DFA_STATES && !self.index.contains_key(&set[..]) {
            // 状態が多すぎる: 捨てて作り直す (`s` の番号は無効になるので遷移は記録しない。
            // 呼び出し側は返した状態から続ける)
            self.reset(re);
            return self.intern(re, set);
        }
        let t = self.intern(re, set);
        self.trans[s as usize][usize::from(b)] = t;
        t
    }

    /// 状態 `s` (位置 0 なら `at_start`) が行末で一致に届くか。
    fn accepts_at_end(&mut self, re: &Regex, s: u32, at_start: bool) -> bool {
        if self.accept[s as usize] {
            return true;
        }
        if !at_start {
            if let Some(v) = self.accept_at_end[s as usize] {
                return v;
            }
        }
        let mut stack: Vec<usize> = self.sets[s as usize]
            .iter()
            .filter(|&&pc| matches!(re.prog[pc as usize], Inst::Look(_) | Inst::Backref(_)))
            .map(|&pc| pc as usize)
            .collect();
        let mut seen = vec![false; re.prog.len()];
        let mut hit = false;
        while let Some(pc) = stack.pop() {
            if std::mem::replace(&mut seen[pc], true) {
                continue;
            }
            match &re.prog[pc] {
                Inst::Match => {
                    hit = true;
                    break;
                }
                Inst::Jmp(x) => stack.push(*x),
                Inst::Split(x, y) => {
                    stack.push(*y);
                    stack.push(*x);
                }
                Inst::Save(_) | Inst::Mark(_) | Inst::Check(..) | Inst::Unmark(_) => {
                    stack.push(pc + 1)
                }
                Inst::Look(Look::LineEnd | Look::BufEnd) | Inst::Backref(_) => stack.push(pc + 1),
                Inst::Look(Look::LineStart | Look::BufStart) if at_start => stack.push(pc + 1),
                _ => {}
            }
        }
        if !at_start {
            self.accept_at_end[s as usize] = Some(hit);
        }
        hit
    }

    /// `hay` のどこかに一致するか。
    fn any_match(&mut self, re: &Regex, hay: &[u8]) -> bool {
        let mut s = self.start;
        let mut pos = 0;
        loop {
            if self.accept[s as usize] {
                return true;
            }
            if pos == hay.len() {
                return self.accepts_at_end(re, s, pos == 0);
            }
            if s == self.idle && !re.can_be_empty {
                // 進行中の一致が無ければ、次に一致を始めうる位置まで飛ばす
                match re.next_candidate(hay, pos) {
                    Some(c) => pos = c,
                    None => return false,
                }
            }
            s = self.next(re, s, hay[pos]);
            pos += 1;
        }
    }
}

/// 後方参照の照合で調べた状態 (命令, 位置, グループの位置と繰り返しの進捗)。
/// 記憶量を減らすため 32 ビットに詰める (位置は行の長さ以下で、[`Regex::backtrack`] は
/// `u32::MAX` 以上の長さの行をエラーにする)。
type Seen = HashSet<Box<[u32]>>;

/// 状態を [`Seen`] のキーにする。`slots` の先頭 `n_caps` 個はグループの位置
/// (未設定は `usize::MAX`)、残りは繰り返しの進捗のビット。
fn state_key(pc: usize, pos: usize, slots: &[usize], n_caps: usize) -> Box<[u32]> {
    let (caps, marks) = slots.split_at(n_caps);
    let mut key = Vec::with_capacity(2 + caps.len() + 2 * marks.len());
    key.push(pc as u32);
    key.push(pos as u32);
    // 位置は u32::MAX 未満に収まり (backtrack で確認済み)、未設定は u32::MAX になる
    key.extend(caps.iter().map(|&v| v as u32));
    for &v in marks {
        key.push(v as u32);
        key.push((v as u64 >> 32) as u32);
    }
    key.into_boxed_slice()
}

/// 後方参照の照合で記録する状態の数の上限 (およそ 250 MB)。
const MAX_STATES: usize = 3_000_000;

/// 照合を続けられなかった (glibc の `re_search` が -2 を返す場合に相当)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchError;

/// 開始位置の候補を探す方法 (fastmap の要素はコンパイル時に求めておく)。
#[derive(Debug)]
enum Prefilter {
    One(u8),
    Two(u8, u8),
    Three(u8, u8, u8),
    Table(Box<[bool; 256]>),
}

impl Prefilter {
    fn new(set: &ByteSet) -> Self {
        let bytes: Vec<u8> = (0..=255u8).filter(|&b| set.contains(b)).collect();
        match bytes[..] {
            [a] => Prefilter::One(a),
            [a, b] => Prefilter::Two(a, b),
            [a, b, c] => Prefilter::Three(a, b, c),
            _ => {
                let mut t = Box::new([false; 256]);
                for b in bytes {
                    t[usize::from(b)] = true;
                }
                Prefilter::Table(t)
            }
        }
    }
}

/// 後方参照の無いパターンの照合 (Pike VM)。開始位置からの最長一致の終端を求める。
#[derive(Debug)]
struct Pike {
    /// 位置 `pos % LOOKAHEAD` ごとのスレッドの集合 (1 文字は最大 6 バイト)。
    sets: Vec<SparseSet>,
    stack: Vec<usize>,
}

const LOOKAHEAD: usize = 7;

impl Pike {
    fn new(n: usize) -> Self {
        Pike {
            sets: (0..LOOKAHEAD).map(|_| SparseSet::new(n)).collect(),
            stack: Vec::new(),
        }
    }

    fn run(&mut self, re: &Regex, hay: &[u8], s: usize) -> Option<usize> {
        for set in &mut self.sets {
            set.clear();
        }
        let mut best = None;
        self.add(re, hay, s % LOOKAHEAD, 0, s, &mut best);
        let mut pos = s;
        let mut idle = 0;
        // 1 バイト = 1 文字なら、スレッドが無くなった時点で終わる
        let max_idle = if re.mode == Mode::Bytes { 1 } else { LOOKAHEAD };
        // 後方参照があるときは一致の有無だけを調べるので、最初に一致に届いたら終える
        while pos <= hay.len() && idle < max_idle && !(re.has_backref && best.is_some()) {
            let slot = pos % LOOKAHEAD;
            if self.sets[slot].is_empty() {
                idle += 1;
            } else {
                idle = 0;
                let cur = std::mem::replace(&mut self.sets[slot], SparseSet::new(0));
                for &pc in cur.iter() {
                    if let Inst::Backref(_) = re.prog[pc] {
                        // 任意のバイト列とみなす (1 バイト進めて同じ命令に留まる)
                        if pos < hay.len() {
                            self.add(re, hay, (pos + 1) % LOOKAHEAD, pc, pos + 1, &mut best);
                        }
                        continue;
                    }
                    if let Some(n) = re.step(&re.prog[pc], hay, pos) {
                        self.add(re, hay, (pos + n) % LOOKAHEAD, pc + 1, pos + n, &mut best);
                    }
                }
                self.sets[slot] = cur;
                self.sets[slot].clear();
            }
            pos += 1;
        }
        best
    }

    /// 開始位置を問わず一致があるか (後方参照の無いパターン)。すべての開始位置のスレッドを
    /// 1 回の走査でまとめて進める。
    fn any_match(&mut self, re: &Regex, hay: &[u8]) -> bool {
        for set in &mut self.sets {
            set.clear();
        }
        let mut best = None;
        let mut pos = 0;
        while pos <= hay.len() {
            if !re.can_be_empty && self.sets.iter().all(SparseSet::is_empty) {
                // 進行中のスレッドが無ければ、次に一致を始めうる位置まで飛ばす
                match re.next_candidate(hay, pos) {
                    Some(c) => pos = c,
                    None => return false,
                }
            }
            let slot = pos % LOOKAHEAD;
            if re.mode != Mode::Utf8Chars || pos == hay.len() || is_char_boundary(hay, pos) {
                self.add(re, hay, slot, 0, pos, &mut best);
            }
            if best.is_some() {
                return true;
            }
            let cur = std::mem::replace(&mut self.sets[slot], SparseSet::new(0));
            for &pc in cur.iter() {
                if let Some(n) = re.step(&re.prog[pc], hay, pos) {
                    self.add(re, hay, (pos + n) % LOOKAHEAD, pc + 1, pos + n, &mut best);
                }
            }
            self.sets[slot] = cur;
            self.sets[slot].clear();
            if best.is_some() {
                return true;
            }
            pos += 1;
        }
        false
    }

    /// `pc` から空遷移で届く命令をすべて位置 `pos` の集合に加える。
    fn add(
        &mut self,
        re: &Regex,
        hay: &[u8],
        slot: usize,
        pc: usize,
        pos: usize,
        best: &mut Option<usize>,
    ) {
        self.stack.push(pc);
        while let Some(pc) = self.stack.pop() {
            if !self.sets[slot].insert(pc) {
                continue;
            }
            match &re.prog[pc] {
                Inst::Match => *best = (*best).max(Some(pos)),
                Inst::Jmp(x) => self.stack.push(*x),
                Inst::Split(x, y) => {
                    self.stack.push(*y);
                    self.stack.push(*x);
                }
                // 後方参照は任意のバイト列 (空を含む) とみなす。集合に残して 1 バイトずつ進める
                Inst::Backref(_) => self.stack.push(pc + 1),
                Inst::Save(_) | Inst::Mark(_) | Inst::Check(..) | Inst::Unmark(_) => {
                    self.stack.push(pc + 1)
                }
                Inst::Look(l) if re.look(*l, hay, pos) => self.stack.push(pc + 1),
                _ => {}
            }
        }
    }
}

/// 挿入順を保つ疎集合。
#[derive(Debug)]
struct SparseSet {
    dense: Vec<usize>,
    sparse: Vec<usize>,
}

impl SparseSet {
    fn new(n: usize) -> Self {
        SparseSet {
            dense: Vec::with_capacity(n),
            sparse: vec![0; n],
        }
    }

    fn insert(&mut self, x: usize) -> bool {
        let i = self.sparse[x];
        if i < self.dense.len() && self.dense[i] == x {
            return false;
        }
        self.sparse[x] = self.dense.len();
        self.dense.push(x);
        true
    }

    fn is_empty(&self) -> bool {
        self.dense.is_empty()
    }

    fn clear(&mut self) {
        self.dense.clear();
    }

    fn iter(&self) -> std::slice::Iter<'_, usize> {
        self.dense.iter()
    }
}

/// glibc の `OP_UTF8_PERIOD` の判定。一致したときの長さを返す。
fn utf8_period(hay: &[u8], pos: usize) -> Option<usize> {
    let c = hay[pos];
    if c < 0x80 {
        return (c != 0).then_some(1);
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
fn decode(hay: &[u8], pos: usize) -> Option<(char, usize)> {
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
fn decode_before(hay: &[u8], pos: usize) -> Option<char> {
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
fn is_char_boundary(hay: &[u8], pos: usize) -> bool {
    if hay[pos] & 0xc0 != 0x80 {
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

/// 文字単位の方式に合わせて、`.` 以外のバイト集合を文字の集合に直す
/// (ASCII だけの角括弧式も文字単位の方式では不正なバイトに一致しない)。
fn to_char_mode(node: Node) -> Node {
    match node {
        Node::Set(set) => {
            let mut ascii = ByteSet::default();
            for b in 0..0x80u8 {
                if set.contains(b) {
                    ascii.insert(b);
                }
            }
            Node::Class(Box::new(Class {
                ascii,
                ..Class::default()
            }))
        }
        Node::Group(n, i) => Node::Group(Box::new(to_char_mode(*n)), i),
        Node::Concat(v) => Node::Concat(v.into_iter().map(to_char_mode).collect()),
        Node::Alt(v) => Node::Alt(v.into_iter().map(to_char_mode).collect()),
        Node::Star(n) => Node::Star(Box::new(to_char_mode(*n))),
        Node::Plus(n) => Node::Plus(Box::new(to_char_mode(*n))),
        Node::Quest(n) => Node::Quest(Box::new(to_char_mode(*n))),
        other => other,
    }
}

struct Compiler {
    prog: Vec<Inst>,
    n_marks: usize,
}

impl Compiler {
    fn compile(&mut self, node: &Node) {
        match node {
            Node::Empty => {}
            Node::Byte(b) => self.prog.push(Inst::Byte(*b)),
            Node::Set(set) => self.prog.push(Inst::Set(*set)),
            Node::Any => self.prog.push(Inst::Any),
            Node::Class(c) => self.prog.push(Inst::Class(c.clone())),
            Node::Look(l) => self.prog.push(Inst::Look(*l)),
            Node::Group(n, idx) => {
                self.prog.push(Inst::Save(2 * idx));
                self.compile(n);
                self.prog.push(Inst::Save(2 * idx + 1));
            }
            Node::Backref(idx) => self.prog.push(Inst::Backref(*idx)),
            Node::Concat(v) => v.iter().for_each(|n| self.compile(n)),
            Node::Alt(v) => {
                let mut jumps = Vec::new();
                for (i, n) in v.iter().enumerate() {
                    if i + 1 < v.len() {
                        let split = self.prog.len();
                        self.prog.push(Inst::Split(split + 1, 0));
                        self.compile(n);
                        jumps.push(self.prog.len());
                        self.prog.push(Inst::Jmp(0));
                        let next = self.prog.len();
                        self.prog[split] = Inst::Split(split + 1, next);
                    } else {
                        self.compile(n);
                    }
                }
                let end = self.prog.len();
                for j in jumps {
                    self.prog[j] = Inst::Jmp(end);
                }
            }
            Node::Star(n) => self.star(n),
            Node::Plus(n) => {
                self.compile(n);
                self.star(n);
            }
            Node::Quest(n) => {
                let split = self.prog.len();
                self.prog.push(Inst::Split(split + 1, 0));
                self.compile(n);
                let end = self.prog.len();
                self.prog[split] = Inst::Split(split + 1, end);
            }
        }
    }

    fn star(&mut self, n: &Node) {
        let mark = self.n_marks;
        self.n_marks += 1;
        let split = self.prog.len();
        self.prog.push(Inst::Split(split + 1, 0));
        self.prog.push(Inst::Mark(mark));
        self.compile(n);
        let check = self.prog.len();
        self.prog.push(Inst::Check(mark, 0));
        self.prog.push(Inst::Jmp(split));
        let end = self.prog.len();
        self.prog.push(Inst::Unmark(mark));
        self.prog[split] = Inst::Split(split + 1, end);
        self.prog[check] = Inst::Check(mark, end);
    }
}

/// 一致の先頭になりうるバイトの集合と、空文字列に一致しうるかを求める。
fn first_bytes(prog: &[Inst], mode: Mode) -> (ByteSet, bool) {
    let mut set = ByteSet::default();
    let mut seen = vec![false; prog.len()];
    let mut stack = vec![0];
    while let Some(pc) = stack.pop() {
        if std::mem::replace(&mut seen[pc], true) {
            continue;
        }
        match &prog[pc] {
            Inst::Byte(b) => set.insert(*b),
            Inst::Set(s) => set.union(s),
            Inst::Any => {
                let mut all = ByteSet::all();
                if mode == Mode::Bytes {
                    all = ByteSet::default();
                    (0..=255u8).filter(|&b| b != 0).for_each(|b| all.insert(b));
                }
                set.union(&all);
            }
            Inst::Class(c) => {
                set.union(&c.ascii);
                (0x80..=0xffu8).for_each(|b| set.insert(b));
            }
            Inst::Match | Inst::Backref(_) => return (ByteSet::all(), true),
            Inst::Jmp(x) => stack.push(*x),
            Inst::Split(x, y) => {
                stack.push(*x);
                stack.push(*y);
            }
            Inst::Save(_) | Inst::Mark(_) | Inst::Check(..) | Inst::Unmark(_) | Inst::Look(_) => {
                stack.push(pc + 1)
            }
        }
    }
    (set, false)
}

/// 字句の種類 (glibc の `peek_token`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token {
    End,
    /// リテラルの 1 バイト (`\` によるエスケープを含む)。
    Char(u8),
    Period,
    OpenBracket,
    Star,
    /// `\+`
    Plus,
    /// `\?`
    Quest,
    /// `\{`
    OpenDup,
    /// `\}`
    CloseDup,
    OpenGroup,
    CloseGroup,
    Alt,
    Backref(usize),
    /// `^` `$` `\b` 等 (この位置でアンカーになるもの)。
    Anchor(Look),
    /// `\w` `\W` `\s` `\S`。
    Word(bool),
    Space(bool),
    TrailingBackslash,
}

struct ParserState<'a> {
    pat: &'a [u8],
    pos: usize,
    utf8: bool,
    n_groups: usize,
    /// 閉じたグループのビット集合 (後方参照の検査用)。
    completed: u32,
    /// UTF-8 で文字単位の方式が必要か。
    needs_chars: bool,
    has_backref: bool,
    referenced: u32,
}

impl ParserState<'_> {
    /// 位置 `self.pos` の字句と長さ。`caret_anchors` は `^` を常にアンカーとみなす位置か
    /// (`\(` と `\|` の直後。glibc の `RE_CARET_ANCHORS_HERE`)。
    fn peek(&self, caret_anchors: bool) -> (Token, usize) {
        let Some(&c) = self.pat.get(self.pos) else {
            return (Token::End, 0);
        };
        if c == b'\\' {
            let Some(&c2) = self.pat.get(self.pos + 1) else {
                return (Token::TrailingBackslash, 1);
            };
            let t = match c2 {
                b'|' => Token::Alt,
                b'1'..=b'9' => Token::Backref(usize::from(c2 - b'1') + 1),
                b'<' => Token::Anchor(Look::WordStart),
                b'>' => Token::Anchor(Look::WordEnd),
                b'b' => Token::Anchor(Look::WordBoundary),
                b'B' => Token::Anchor(Look::NotWordBoundary),
                b'w' => Token::Word(false),
                b'W' => Token::Word(true),
                b's' => Token::Space(false),
                b'S' => Token::Space(true),
                b'`' => Token::Anchor(Look::BufStart),
                b'\'' => Token::Anchor(Look::BufEnd),
                b'(' => Token::OpenGroup,
                b')' => Token::CloseGroup,
                b'+' => Token::Plus,
                b'?' => Token::Quest,
                b'{' => Token::OpenDup,
                b'}' => Token::CloseDup,
                _ => Token::Char(c2),
            };
            return (t, 2);
        }
        let t = match c {
            b'*' => Token::Star,
            b'.' => Token::Period,
            b'[' => Token::OpenBracket,
            b'^' if self.pos == 0 || caret_anchors => Token::Anchor(Look::LineStart),
            b'$' if self.dollar_is_anchor() => Token::Anchor(Look::LineEnd),
            _ => Token::Char(c),
        };
        (t, 1)
    }

    /// `$` がアンカーか (パターンの末尾か、直後が `\|` か `\)`)。
    fn dollar_is_anchor(&self) -> bool {
        match self.pat.get(self.pos + 1..self.pos + 3) {
            None => self.pos + 1 == self.pat.len(),
            Some(next) => next == b"\\|" || next == b"\\)",
        }
    }

    /// `\|` で区切られた並び。
    fn parse_reg_exp(&mut self, nest: usize) -> Result<Node, Error> {
        let initial = self.completed;
        let mut branches = vec![self.parse_branch(nest, false)?];
        while self.peek(false).0 == Token::Alt {
            self.pos += 2;
            let (t, _) = self.peek(true);
            let ends = t == Token::Alt || t == Token::End || (nest > 0 && t == Token::CloseGroup);
            branches.push(if ends {
                Node::Empty
            } else {
                self.parse_alternative(initial, nest)?
            });
        }
        Ok(if branches.len() == 1 {
            branches.pop().unwrap_or(Node::Empty)
        } else {
            Node::Alt(branches)
        })
    }

    /// `\|` の後ろの分岐。glibc と同じく、前の分岐で閉じたグループは後方参照できない
    /// (選択の後では、すべての分岐で閉じたグループを参照できる)。
    fn parse_alternative(&mut self, initial: u32, nest: usize) -> Result<Node, Error> {
        let accumulated = self.completed;
        self.completed = initial;
        let branch = self.parse_branch(nest, true)?;
        self.completed |= accumulated;
        Ok(branch)
    }

    /// 連接。`caret_anchors` は最初の字句で `^` をアンカーとみなすか。
    fn parse_branch(&mut self, nest: usize, caret_anchors: bool) -> Result<Node, Error> {
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let (t, _) = self.peek(caret_anchors && first);
            if t == Token::End || t == Token::Alt || (nest > 0 && t == Token::CloseGroup) {
                break;
            }
            items.push(self.parse_expression(nest, caret_anchors && first)?);
            first = false;
        }
        Ok(match items.len() {
            0 => Node::Empty,
            1 => items.pop().unwrap_or(Node::Empty),
            _ => Node::Concat(items),
        })
    }

    /// 1 つの要素と後置演算子。
    fn parse_expression(&mut self, nest: usize, caret_anchors: bool) -> Result<Node, Error> {
        let (t, len) = self.peek(caret_anchors);
        let start = self.pos;
        self.pos += len;
        let mut node = match t {
            Token::End | Token::Alt => unreachable!("parse_branch で処理済み"),
            Token::TrailingBackslash => return Err(Error::Escape),
            Token::CloseGroup => return Err(Error::RParen),
            Token::Char(c) => self.literal(c, start + len - 1),
            // 式の先頭の繰り返し演算子はリテラル (RE_CONTEXT_INDEP_OPS と
            // RE_CONTEXT_INVALID_DUP が無い)
            Token::Star => Node::Byte(b'*'),
            Token::Plus => Node::Byte(b'+'),
            Token::Quest => Node::Byte(b'?'),
            Token::OpenDup => Node::Byte(b'{'),
            Token::CloseDup => Node::Byte(b'}'),
            Token::Period => Node::Any,
            Token::OpenBracket => self.parse_bracket()?,
            Token::OpenGroup => {
                self.n_groups += 1;
                let idx = self.n_groups;
                let inner = if self.peek(true).0 == Token::CloseGroup {
                    Node::Empty
                } else {
                    let (t, _) = self.peek(true);
                    if t == Token::End {
                        return Err(Error::Paren);
                    }
                    // 先頭の要素は `^` をアンカーとみなす
                    self.parse_group_body(nest + 1)?
                };
                if self.peek(false).0 != Token::CloseGroup {
                    return Err(Error::Paren);
                }
                self.pos += 2;
                if idx <= MAX_REF_GROUPS {
                    self.completed |= 1 << idx;
                }
                Node::Group(Box::new(inner), idx)
            }
            Token::Backref(idx) => {
                if self.completed & (1 << idx) == 0 {
                    return Err(Error::Subreg);
                }
                self.has_backref = true;
                self.referenced |= 1 << idx;
                Node::Backref(idx)
            }
            Token::Anchor(look) => {
                if matches!(
                    look,
                    Look::WordBoundary | Look::NotWordBoundary | Look::WordStart | Look::WordEnd
                ) {
                    self.needs_chars = true;
                }
                // アンカーの直後に繰り返し演算子は付かない (次の式の先頭になる)
                return Ok(Node::Look(look));
            }
            Token::Word(neg) => self.char_class(Pred::Word, neg),
            Token::Space(neg) => self.char_class(Pred::Space, neg),
        };
        loop {
            let (t, len) = self.peek(false);
            self.pos += len;
            node = match t {
                Token::Star => Node::Star(Box::new(node)),
                Token::Plus => Node::Plus(Box::new(node)),
                Token::Quest => Node::Quest(Box::new(node)),
                Token::OpenDup => {
                    let (min, max) = self.parse_interval()?;
                    repeat(node, min, max)
                }
                _ => {
                    self.pos -= len;
                    break;
                }
            };
        }
        Ok(node)
    }

    /// 区間指定 `\{m,n\}` の中身 (`\{` の直後から `\}` の直後まで)。glibc の `parse_dup_op`。
    fn parse_interval(&mut self) -> Result<(usize, Option<usize>), Error> {
        let (start, tok) = self.fetch_number();
        let start = match start {
            Num::None if tok == NumEnd::Comma => Num::Value(0),
            Num::None => return Err(Error::BadBr),
            n => n,
        };
        let (end, tok) = match (start, tok) {
            (Num::Invalid, _) => (Num::Invalid, tok),
            (_, NumEnd::Close) => (start, tok),
            (_, NumEnd::Comma) => self.fetch_number(),
            (_, NumEnd::End) => (Num::Invalid, tok),
        };
        let (Num::Value(min), end) = (start, end) else {
            return Err(if tok == NumEnd::End {
                Error::EBrace
            } else {
                Error::BadBr
            });
        };
        let max = match end {
            Num::Value(v) => Some(v),
            Num::None => None,
            Num::Invalid => {
                return Err(if tok == NumEnd::End {
                    Error::EBrace
                } else {
                    Error::BadBr
                })
            }
        };
        if max.is_some_and(|m| min > m) || tok != NumEnd::Close {
            return Err(Error::BadBr);
        }
        if max.unwrap_or(min) > RE_DUP_MAX {
            return Err(Error::ESize);
        }
        Ok((min, max))
    }

    /// glibc の `fetch_number`。`\}` か `,` か終端まで字句を読み、数値と止まった字句を返す。
    fn fetch_number(&mut self) -> (Num, NumEnd) {
        let mut num = Num::None;
        loop {
            let (t, len) = self.peek(false);
            self.pos += len;
            match t {
                Token::End => return (Num::Invalid, NumEnd::End),
                Token::CloseDup => return (num, NumEnd::Close),
                // glibc は字句の種類によらず文字が `,` なら止まる (`\,` も含む)
                Token::Char(b',') => return (num, NumEnd::Comma),
                Token::Char(c @ b'0'..=b'9') => {
                    let d = usize::from(c - b'0');
                    num = match num {
                        Num::Invalid => Num::Invalid,
                        Num::None => Num::Value(d),
                        Num::Value(v) => Num::Value((v * 10 + d).min(RE_DUP_MAX + 1)),
                    };
                }
                _ => num = Num::Invalid,
            }
        }
    }

    /// `\(` の中身 (最初の分岐の先頭で `^` をアンカーとみなす)。
    fn parse_group_body(&mut self, nest: usize) -> Result<Node, Error> {
        let initial = self.completed;
        let mut branches = vec![self.parse_branch(nest, true)?];
        while self.peek(false).0 == Token::Alt {
            self.pos += 2;
            let (t, _) = self.peek(true);
            let ends = t == Token::Alt || t == Token::End || t == Token::CloseGroup;
            branches.push(if ends {
                Node::Empty
            } else {
                self.parse_alternative(initial, nest)?
            });
        }
        if self.peek(false).0 == Token::End {
            return Err(Error::Paren);
        }
        Ok(if branches.len() == 1 {
            branches.pop().unwrap_or(Node::Empty)
        } else {
            Node::Alt(branches)
        })
    }

    /// リテラルの 1 文字 (`at` はそのバイトの位置)。UTF-8 では多バイト文字をまとめて 1 要素にする。
    fn literal(&mut self, c: u8, at: usize) -> Node {
        if self.utf8 && c >= 0x80 {
            if let Some((_, n)) = decode(self.pat, at) {
                if n > 1 && at + 1 == self.pos {
                    let bytes = &self.pat[at..at + n];
                    self.pos = at + n;
                    return Node::Concat(bytes.iter().map(|&b| Node::Byte(b)).collect());
                }
            }
        }
        Node::Byte(c)
    }

    fn char_class(&mut self, pred: Pred, negate: bool) -> Node {
        if !self.utf8 {
            let mut set = ByteSet::default();
            for b in 0..=255u8 {
                let hit = pred.matches_byte(b);
                if hit != negate {
                    set.insert(b);
                }
            }
            return Node::Set(set);
        }
        self.needs_chars = true;
        let mut ascii = ByteSet::default();
        for b in 0..0x80u8 {
            let hit = pred.matches_byte(b);
            if hit != negate {
                ascii.insert(b);
            }
        }
        Node::Class(Box::new(Class {
            ascii,
            ranges: Vec::new(),
            preds: vec![pred],
            negate,
        }))
    }

    /// 角括弧式 (`[` の直後から)。
    fn parse_bracket(&mut self) -> Result<Node, Error> {
        let mut negate = false;
        if self.pat.get(self.pos) == Some(&b'^') {
            negate = true;
            self.pos += 1;
        }
        // glibc: `[` (`[^`) の直後がパターンの終わりなら REG_BADPAT
        if self.pos >= self.pat.len() {
            return Err(Error::BadPat);
        }
        let mut bytes = ByteSet::default();
        // 非 ASCII の文字・範囲 (UTF-8)
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        let mut preds: Vec<Pred> = Vec::new();
        let mut first_round = true;
        loop {
            let start = self.bracket_element(first_round)?;
            first_round = false;
            let mut end = None;
            if !matches!(start, Elem::Equiv(_) | Elem::Class(_)) {
                if self.pos >= self.pat.len() {
                    return Err(Error::Brack);
                }
                if self.pat[self.pos] == b'-' {
                    match self.pat.get(self.pos + 1) {
                        None => return Err(Error::Brack),
                        Some(b']') => {}
                        Some(_) => {
                            self.pos += 1;
                            end = Some(self.bracket_element(true)?);
                        }
                    }
                }
            }
            match end {
                Some(end) => {
                    let (Some(lo), Some(hi)) = (start.code(), end.code()) else {
                        return Err(Error::Range);
                    };
                    // C.UTF-8 (照合規則が無い) では多バイト文字を範囲の端にできない
                    if matches!(start, Elem::Char(_)) || matches!(end, Elem::Char(_)) {
                        return Err(Error::Collate);
                    }
                    if self.utf8 {
                        self.needs_chars = true;
                        for b in 0..0x80u32 {
                            if lo <= b && b <= hi {
                                bytes.insert(b as u8);
                            }
                        }
                        if hi >= 0x80 {
                            ranges.push((lo.max(0x80), hi));
                        }
                    } else {
                        for b in lo..=hi.min(255) {
                            bytes.insert(b as u8);
                        }
                    }
                }
                None => match start {
                    Elem::Byte(b) | Elem::Equiv(b) => {
                        // UTF-8 では 0x80 以上の 1 バイトの要素は捨てる (glibc の
                        // `bitset_mask (sbcset, dfa->sb_char)`。バイト単位の方式のまま)
                        if !(self.utf8 && b >= 0x80) {
                            bytes.insert(b);
                        }
                    }
                    Elem::Char(c) => {
                        self.needs_chars = true;
                        ranges.push((c, c));
                    }
                    Elem::Class(pred) => {
                        let top = if self.utf8 { 0x80 } else { 0x100 };
                        for b in 0..top {
                            if pred.matches_byte(b as u8) {
                                bytes.insert(b as u8);
                            }
                        }
                        if self.utf8 {
                            // glibc は文字クラスを含む角括弧式を COMPLEX_BRACKET にする
                            self.needs_chars = true;
                            preds.push(pred);
                        }
                    }
                },
            }
            if self.pos >= self.pat.len() {
                return Err(Error::Brack);
            }
            if self.pat[self.pos] == b']' {
                self.pos += 1;
                break;
            }
        }
        if !self.utf8 {
            if negate {
                bytes.negate();
            }
            return Ok(Node::Set(bytes));
        }
        if negate {
            self.needs_chars = true;
            let mut ascii = ByteSet::default();
            for b in 0..0x80u8 {
                if !bytes.contains(b) {
                    ascii.insert(b);
                }
            }
            bytes = ascii;
        }
        if ranges.is_empty() && preds.is_empty() && !negate {
            return Ok(Node::Set(bytes));
        }
        Ok(Node::Class(Box::new(Class {
            ascii: bytes,
            ranges,
            preds,
            negate,
        })))
    }

    /// 角括弧式の 1 要素。`accept_hyphen` が偽なら `]` の直前以外の `-` はエラー。
    fn bracket_element(&mut self, accept_hyphen: bool) -> Result<Elem, Error> {
        let Some(&c) = self.pat.get(self.pos) else {
            return Err(Error::Brack);
        };
        if c == b'[' {
            if let Some(&delim @ (b'.' | b'=' | b':')) = self.pat.get(self.pos + 1) {
                let name_start = self.pos + 2;
                let mut i = name_start;
                loop {
                    if i >= self.pat.len() || i - name_start >= 32 {
                        return Err(Error::Brack);
                    }
                    if self.pat[i] == delim && self.pat.get(i + 1) == Some(&b']') {
                        break;
                    }
                    i += 1;
                }
                let name = &self.pat[name_start..i];
                self.pos = i + 2;
                if delim == b':' {
                    return Pred::from_class_name(name)
                        .map(Elem::Class)
                        .ok_or(Error::CType);
                }
                if name.len() != 1 {
                    return Err(Error::Collate);
                }
                return Ok(if delim == b'.' {
                    Elem::Byte(name[0])
                } else {
                    Elem::Equiv(name[0])
                });
            }
        }
        if c == b'-' && !accept_hyphen && self.pat.get(self.pos + 1) != Some(&b']') {
            return Err(Error::Range);
        }
        if self.utf8 && c >= 0x80 {
            if let Some((ch, n)) = decode(self.pat, self.pos) {
                self.pos += n;
                return Ok(Elem::Char(u32::from(ch)));
            }
        }
        self.pos += 1;
        Ok(Elem::Byte(c))
    }
}

/// 区間指定の数値 (glibc の `fetch_number` の -1 / -2 / 値)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Num {
    /// 数字が無い (-1)。
    None,
    /// 不正 (-2)。
    Invalid,
    Value(usize),
}

/// [`ParserState::fetch_number`] が止まった字句。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NumEnd {
    Close,
    Comma,
    End,
}

/// 区間指定の上限 (glibc の `RE_DUP_MAX`)。
const RE_DUP_MAX: usize = 0x7fff;

/// `node` の `min` 回以上 `max` 回以下 (`None` は上限なし) の繰り返し (glibc と同じ展開)。
fn repeat(node: Node, min: usize, max: Option<usize>) -> Node {
    if max == Some(0) {
        return Node::Empty;
    }
    let mut items: Vec<Node> = (0..min).map(|_| node.clone()).collect();
    match max {
        None => items.push(Node::Star(Box::new(node))),
        Some(max) => {
            // (a(a(a)?)?)? のように入れ子にする
            let mut opt: Option<Node> = None;
            for _ in min..max {
                let inner = match opt.take() {
                    Some(o) => Node::Concat(vec![node.clone(), o]),
                    None => node.clone(),
                };
                opt = Some(Node::Quest(Box::new(inner)));
            }
            items.extend(opt);
        }
    }
    match items.len() {
        0 => Node::Empty,
        1 => items.pop().unwrap_or(Node::Empty),
        _ => Node::Concat(items),
    }
}

/// 角括弧式の要素。
#[derive(Clone, Copy, Debug)]
enum Elem {
    /// 1 バイトの文字 (`[.x.]` を含む)。
    Byte(u8),
    /// 非 ASCII の文字 (UTF-8)。
    Char(u32),
    /// `[=x=]` (範囲の端にはできない)。
    Equiv(u8),
    /// `[:alpha:]` 等 (範囲の端にはできない)。
    Class(Pred),
}

impl Elem {
    fn code(self) -> Option<u32> {
        match self {
            Elem::Byte(b) => Some(u32::from(b)),
            Elem::Char(c) => Some(c),
            Elem::Equiv(_) | Elem::Class(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(pat: &str, hay: &[u8]) -> bool {
        Regex::new(pat.as_bytes(), false)
            .unwrap()
            .is_match(hay)
            .unwrap()
    }

    fn mu(pat: &str, hay: &[u8]) -> bool {
        Regex::new(pat.as_bytes(), true)
            .unwrap()
            .is_match(hay)
            .unwrap()
    }

    fn err(pat: &str) -> Error {
        Regex::new(pat.as_bytes(), false).unwrap_err()
    }

    #[test]
    fn literals_and_operators() {
        assert!(m("a", b"xax"));
        assert!(!m("a", b"xyz"));
        assert!(m("", b""));
        assert!(m("a+", b"a+"));
        assert!(!m("a+", b"aa"));
        assert!(m("ba\\+c", b"baac"));
        assert!(!m("ba\\+c", b"bc"));
        assert!(m("ba\\?c", b"bc"));
        assert!(m("*a", b"x*a"));
        assert!(m("\\(*a\\)", b"*a"));
        assert!(m("a**", b"x"));
        assert!(m("a|b", b"a|b"));
        assert!(m("a\\|b", b"xb"));
        assert!(m("x\\(ab\\)*c", b"xababc"));
    }

    #[test]
    fn intervals() {
        assert!(m("^a\\{2\\}$", b"aa"));
        assert!(!m("^a\\{2\\}$", b"aaa"));
        assert!(m("^a\\{2,\\}$", b"aaaa"));
        assert!(m("^a\\{,2\\}$", b""));
        assert!(!m("^a\\{,2\\}$", b"aaa"));
        assert!(m("^a\\{1,3\\}b$", b"aaab"));
        assert!(!m("^a\\{1,3\\}b$", b"aaaab"));
        assert!(m("^xa\\{0\\}b$", b"xb"));
        assert!(m("\\{1\\}", b"{1}"));
        assert!(m("^*\\{2\\}", b"**"));
        assert!(m("^a*\\{2\\}$", b"aaa"));
        assert_eq!(err("a\\{"), Error::EBrace);
        assert_eq!(err("a\\{1"), Error::EBrace);
        assert_eq!(err("a\\{1,"), Error::EBrace);
        assert_eq!(err("a\\{\\}"), Error::BadBr);
        assert_eq!(err("a\\{x\\}"), Error::BadBr);
        assert_eq!(err("a\\{2,1\\}"), Error::BadBr);
        assert_eq!(err("a\\{1,2,3\\}"), Error::BadBr);
        assert_eq!(err("a\\{32768\\}"), Error::ESize);
        assert!(Regex::new(b"a\\{32767\\}", false).is_ok());
    }

    #[test]
    fn anchors() {
        assert!(m("^a", b"ab"));
        assert!(!m("^a", b"ba"));
        assert!(m("a^", b"a^"));
        assert!(m("b$", b"ab"));
        assert!(m("a$b", b"a$b"));
        assert!(m("^*", b"*a"));
        assert!(!m("^*", b"a*"));
        assert!(!m("\\(^a\\)", b"ba"));
        assert!(m("x\\|^a", b"ab"));
        assert!(m("\\`a\\'", b"a"));
        assert!(m("\\<b", b"a b"));
        assert!(!m("\\<b", b"ab"));
    }

    #[test]
    fn backrefs() {
        assert!(m("\\(a\\)\\1", b"xaay"));
        assert!(!m("\\(a\\)\\1", b"xay"));
        assert!(m("^\\(.*\\)\\1$", b"abcabc"));
        assert!(!m("^\\(.*\\)\\1$", b"abcab"));
        assert_eq!(err("\\1"), Error::Subreg);
        let a30 = [b'a'; 30];
        assert!(!m("\\(a*\\)*b\\1", &a30));
    }

    #[test]
    fn brackets() {
        assert!(m("[]a]", b"x]"));
        assert!(m("[[:digit:]]", b"a1"));
        assert!(!m("[[:digit:]]", b"ab"));
        assert!(m("[^[:alpha:]]", b"ab1"));
        assert!(m("[[:alpha:]_]", b"_"));
        assert!(!m("[z-a]", b"za"));
        assert_eq!(err("[[:foo:]]"), Error::CType);
        assert_eq!(err("[[:alpha:]-z]"), Error::Range);
        assert_eq!(err("[a-[:alpha:]]"), Error::Range);
        assert_eq!(err("[[.ab.]]"), Error::Collate);
        assert_eq!(err("[a"), Error::Brack);
        assert_eq!(err("["), Error::BadPat);
        assert!(mu("[[:alpha:]]", "é".as_bytes()));
        assert!(!m("[[:alpha:]]", "é".as_bytes()));
    }

    #[test]
    fn period() {
        assert!(m("a.b", b"axb"));
        assert!(!m("a.b", b"a\0b"));
        assert!(m("a.b", b"a\nb"));
        assert!(mu("a.b", "aéb".as_bytes()));
        assert!(!mu("a.b", b"a\xffb"));
        assert!(m("a.b", b"a\xffb"));
    }

    /// DFA と Pike VM の結果が一致する。
    #[test]
    fn dfa_matches_pike() {
        let pats = [
            "a$",
            "^$",
            "^a",
            "a\\'",
            "\\`a",
            "x\\|^a",
            "b$\\|c",
            "[ab]*c\\{2\\}",
            "^\\(ab\\)*$",
            "a.c",
            "\\(a\\|b\\)*a\\(a\\|b\\)\\{12\\}",
            "",
            "$",
        ];
        let mut seed = 12345u32;
        let mut hays = vec![Vec::new()];
        for _ in 0..300 {
            let len = (seed % 20) as usize;
            let mut h = Vec::new();
            for _ in 0..len {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                h.push(b"abcx\0"[(seed >> 16) as usize % 5]);
            }
            hays.push(h);
        }
        for pat in pats {
            let re = Regex::new(pat.as_bytes(), false).unwrap();
            let dfa = re.dfa.as_ref().expect(pat);
            for h in &hays {
                let want = re.pike.borrow_mut().any_match(&re, h);
                assert_eq!(dfa.borrow_mut().any_match(&re, h), want, "{pat} {h:?}");
            }
        }
    }

    #[test]
    fn errors() {
        assert_eq!(err("\\("), Error::Paren);
        assert_eq!(err("a\\)"), Error::RParen);
        assert_eq!(err("a\\"), Error::Escape);
    }
}
