//! `nl -bpBRE` 等の正規表現 (glibc の `re_compile_pattern` + `re_search` 互換)。
//!
//! GNU nl は `re_syntax_options` を
//! `RE_SYNTAX_POSIX_BASIC & ~RE_CONTEXT_INVALID_DUP & ~RE_NO_EMPTY_RANGES` にして
//! `re_compile_pattern` を呼ぶ。主な規則は次のとおり。
//!
//! - `*` は後置演算子、`\+` `\?` も後置演算子 (GNU 拡張。`+` `?` はリテラル)、区間指定は
//!   `\{m,n\}`。いずれも式の先頭 (パターンの先頭・`\(` や `\|` の直後・アンカーの直後) では
//!   リテラル (`\{` は `{`)。連続した繰り返し (`a**`、`a\{2\}\{3\}`) も使える。
//! - `\(` `\)` がグループ、`\|` が選択 (GNU 拡張)、`\1`〜`\9` が後方参照。
//!   `(` `)` `|` `{` `}` はリテラル。
//! - `^` はパターンの先頭・`\(` や `\|` の直後だけアンカー、`$` はパターンの末尾・`\)` や
//!   `\|` の直前だけアンカー。
//! - `.` は NUL 以外の 1 文字 (`RE_DOT_NOT_NULL`)。角括弧式では `[:alpha:]` 等の文字クラス、
//!   `[.x.]`、`[=x=]` が使える。範囲の端が逆順 (`[z-a]`) でもエラーにしない (空の集合)。
//! - GNU 拡張の `\w` `\W` `\s` `\S` `\b` `\B` `\<` `\>` `` \` `` `\'`。
//!
//! nl は一致するかどうかだけを使う (行の番号付けの判定) ため、一致の位置は求めない。
//!
//! UTF-8 ロケールでは glibc と同じく 2 つの方式を使い分ける。
//!
//! - バイト単位 (glibc の `optimize_utf8`): パターンが ASCII だけの角括弧式・`.`・リテラル・
//!   行/バッファのアンカー等だけでできている場合。開始位置は任意のバイトで、`.` は正しい
//!   UTF-8 の 1 文字 (glibc の `OP_UTF8_PERIOD` と同じ判定) か NUL 以外の ASCII に一致する。
//! - 文字単位: 範囲・否定・非 ASCII・文字クラスを含む角括弧式、`\w` 等、単語のアンカーを
//!   含む場合。開始位置は文字の先頭だけで、`.` や角括弧式は 1 文字に一致し、不正なバイトには
//!   一致しない。

use std::cell::RefCell;
use std::fmt;

use memchr::memmem;

/// パターンのエラー (glibc の `re_compile_pattern` の文言)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    BadPat,
    Collate,
    Ctype,
    Escape,
    Subreg,
    Brack,
    Paren,
    Brace,
    BadBr,
    Range,
    Size,
    RParen,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::BadPat => "Invalid regular expression",
            Error::Collate => "Invalid collation character",
            Error::Ctype => "Invalid character class name",
            Error::Escape => "Trailing backslash",
            Error::Subreg => "Invalid back reference",
            Error::Brack => "Unmatched [, [^, [:, [., or [=",
            Error::Paren => "Unmatched ( or \\(",
            Error::Brace => "Unmatched \\{",
            Error::BadBr => "Invalid content of \\{\\}",
            Error::Range => "Invalid range end",
            Error::Size => "Regular expression too big",
            Error::RParen => "Unmatched ) or \\)",
        })
    }
}

/// glibc の `RE_DUP_MAX`。
const RE_DUP_MAX: i64 = 0x7fff;

/// コンパイル後の命令数の上限 (区間指定の展開で巨大になる場合。glibc はメモリ不足になる)。
const MAX_PROGRAM: usize = 1 << 22;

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

    fn len(&self) -> u32 {
        self.0.iter().map(|w| w.count_ones()).sum()
    }

    fn iter(&self) -> impl Iterator<Item = u8> + '_ {
        (0..=255u8).filter(|&b| self.contains(b))
    }
}

/// 文字クラス (`[:alpha:]` 等と `\w` `\s`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pred {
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
    /// `\w` (`alnum` と `_`)。
    Word,
}

impl Pred {
    fn from_name(name: &[u8]) -> Option<Pred> {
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
            b"xdigit" => Pred::Xdigit,
            _ => return None,
        })
    }

    /// C ロケールの `isalpha` 等 (0x80 以上はどのクラスにも属さない)。
    fn matches_byte(self, b: u8) -> bool {
        match self {
            Pred::Alnum => b.is_ascii_alphanumeric(),
            Pred::Alpha => b.is_ascii_alphabetic(),
            Pred::Blank => b == b' ' || b == b'\t',
            Pred::Cntrl => b.is_ascii_control(),
            Pred::Digit => b.is_ascii_digit(),
            Pred::Graph => b.is_ascii_graphic(),
            Pred::Lower => b.is_ascii_lowercase(),
            Pred::Print => b.is_ascii_graphic() || b == b' ',
            Pred::Punct => b.is_ascii_punctuation(),
            Pred::Space => matches!(b, b'\t'..=b'\r' | b' '),
            Pred::Upper => b.is_ascii_uppercase(),
            Pred::Xdigit => b.is_ascii_hexdigit(),
            Pred::Word => b.is_ascii_alphanumeric() || b == b'_',
        }
    }

    /// glibc の C.UTF-8 の `iswalpha` 等の近似 (ASCII は C ロケールと同じ)。
    fn matches_char(self, c: char) -> bool {
        if c.is_ascii() {
            return self.matches_byte(c as u8);
        }
        match self {
            // glibc は ASCII 以外の数字を alpha に含める
            Pred::Alnum | Pred::Alpha | Pred::Word => c.is_alphanumeric(),
            Pred::Blank => is_blank_char(c),
            Pred::Cntrl => is_cntrl_char(c),
            Pred::Digit | Pred::Xdigit => false,
            Pred::Graph => !is_cntrl_char(c) && !is_space_char(c),
            Pred::Lower => c.is_lowercase(),
            Pred::Print => !is_cntrl_char(c),
            Pred::Punct => !is_cntrl_char(c) && !is_space_char(c) && !c.is_alphanumeric(),
            Pred::Space => is_space_char(c),
            Pred::Upper => c.is_uppercase(),
        }
    }
}

fn is_cntrl_char(c: char) -> bool {
    c.is_control() || c == '\u{2028}' || c == '\u{2029}'
}

/// glibc の C.UTF-8 の `iswblank`。
fn is_blank_char(c: char) -> bool {
    matches!(
        c,
        '\t' | ' '
            | '\u{1680}'
            | '\u{2000}'..='\u{2006}'
            | '\u{2008}'..='\u{200A}'
            | '\u{205F}'
            | '\u{3000}'
    )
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
            || self.preds.iter().any(|&p| p.matches_char(c));
        hit != self.negate
    }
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
    /// 繰り返し (`max` が `None` なら上限なし)。
    Repeat(Box<Node>, u32, Option<u32>),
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
    Check(usize),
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

/// 単純なパターンの高速な照合。
#[derive(Debug)]
enum Fast {
    /// 必ず一致する (空のパターン等)。
    Always,
    /// リテラルのバイト列。`start` / `end` は行頭・行末に固定するか。
    Literal {
        finder: Box<memmem::Finder<'static>>,
        start: bool,
        end: bool,
    },
}

/// コンパイル済みの正規表現。
#[derive(Debug)]
pub struct Regex {
    prog: Vec<Inst>,
    mode: Mode,
    has_backref: bool,
    n_marks: usize,
    /// 一致の先頭になりうるバイト (glibc の fastmap)。
    first: ByteSet,
    /// 空文字列に一致しうるか (すべての位置が候補になる)。
    can_be_empty: bool,
    /// 一致は行頭からしか始まらない (パターンが `^` や `` \` `` で始まる)。
    anchored: bool,
    fast: Option<Fast>,
    pike: RefCell<Pike>,
    /// 遅延構築の DFA (使える場合だけ)。
    dfa: Option<RefCell<Dfa>>,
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
        };
        let node = parser.parse_reg_exp(0, true)?;
        debug_assert_eq!(parser.pos, pattern.len());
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
        let fast = fast_path(&node);
        let mut c = Compiler {
            prog: Vec::new(),
            n_marks: 0,
        };
        c.compile(&node)?;
        c.prog.push(Inst::Match);
        let (first, can_be_empty) = first_bytes(&c.prog, mode);
        let n = c.prog.len();
        let anchored = matches!(c.prog[0], Inst::Look(Look::LineStart | Look::BufStart));
        // 1 バイトずつ進む命令と、前後の文字によらない位置の条件だけなら DFA にできる
        let dfa_eligible = !parser.has_backref
            && mode != Mode::Utf8Chars
            && c.prog.iter().all(|i| match i {
                Inst::Any => mode == Mode::Bytes,
                Inst::Look(l) => matches!(
                    l,
                    Look::LineStart | Look::BufStart | Look::LineEnd | Look::BufEnd
                ),
                Inst::Class(_) | Inst::Backref(_) => false,
                _ => true,
            });
        Ok(Regex {
            prog: c.prog,
            mode,
            has_backref: parser.has_backref,
            n_marks: c.n_marks,
            first,
            can_be_empty,
            anchored,
            fast,
            pike: RefCell::new(Pike::new(n)),
            dfa: dfa_eligible.then(|| RefCell::new(Dfa::new())),
        })
    }

    /// `hay` (改行を含まない 1 行) の中に一致する部分があるか (glibc の `re_search` が
    /// -1 以外を返すか)。
    pub fn is_match(&self, hay: &[u8]) -> bool {
        match &self.fast {
            Some(Fast::Always) => return true,
            Some(Fast::Literal { finder, start, end }) => {
                let needle = finder.needle();
                return match (start, end) {
                    (false, false) => finder.find(hay).is_some(),
                    (true, false) => hay.starts_with(needle),
                    (false, true) => hay.ends_with(needle),
                    (true, true) => hay == needle,
                };
            }
            None => {}
        }
        if let Some(dfa) = &self.dfa {
            if let Some(m) = dfa.borrow_mut().search(self, hay) {
                return m;
            }
        }
        if self.has_backref {
            self.backtrack_search(hay)
        } else {
            self.pike.borrow_mut().search(self, hay)
        }
    }

    /// 位置 `pos` から一致を始められるか (文字の途中でなく、先頭のバイトが候補か)。
    fn can_start(&self, hay: &[u8], pos: usize) -> bool {
        // 行には改行が無いので、行頭のアンカーは位置 0 でだけ成り立つ
        if self.anchored && pos > 0 {
            return false;
        }
        if pos == hay.len() {
            return self.can_be_empty;
        }
        if !self.can_be_empty && !self.first.contains(hay[pos]) {
            return false;
        }
        self.mode != Mode::Utf8Chars || is_char_boundary(hay, pos)
    }

    /// `pos` 以降で先頭のバイトが一致しうる最初の位置。
    fn next_candidate(&self, hay: &[u8], pos: usize) -> Option<usize> {
        let window = &hay[pos..];
        let mut it = self.first.iter();
        let found = match self.first.len() {
            1 => memchr::memchr(it.next()?, window),
            2 => memchr::memchr2(it.next()?, it.next()?, window),
            3 => memchr::memchr3(it.next()?, it.next()?, it.next()?, window),
            _ => window.iter().position(|&b| self.first.contains(b)),
        };
        found.map(|k| pos + k)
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
                Pred::Word.matches_char(decode(hay, pos).map_or(char::from(hay[pos]), |(c, _)| c))
            }
            _ => Pred::Word.matches_byte(hay[pos]),
        }
    }

    fn word_before(&self, hay: &[u8], pos: usize) -> bool {
        if pos == 0 {
            return false;
        }
        match self.mode {
            Mode::Utf8Chars => {
                Pred::Word.matches_char(decode_before(hay, pos).unwrap_or(char::from(hay[pos - 1])))
            }
            _ => Pred::Word.matches_byte(hay[pos - 1]),
        }
    }

    /// 後方参照を含む場合の照合 (開始位置ごとにすべての経路を調べる)。
    fn backtrack_search(&self, hay: &[u8]) -> bool {
        let mut stack = Vec::new();
        (0..=hay.len()).any(|s| self.can_start(hay, s) && self.backtrack_at(hay, s, &mut stack))
    }

    fn backtrack_at(&self, hay: &[u8], s: usize, stack: &mut Vec<Thread>) -> bool {
        stack.clear();
        stack.push(Thread {
            pc: 0,
            pos: s,
            caps: [UNSET; 2 * (MAX_REF_GROUPS + 1)],
            marks: vec![UNSET; self.n_marks],
        });
        while let Some(mut t) = stack.pop() {
            loop {
                match &self.prog[t.pc] {
                    Inst::Match => return true,
                    Inst::Jmp(x) => t.pc = *x,
                    Inst::Split(x, y) => {
                        stack.push(Thread {
                            pc: *y,
                            pos: t.pos,
                            caps: t.caps,
                            marks: t.marks.clone(),
                        });
                        t.pc = *x;
                    }
                    Inst::Save(slot) => {
                        if let Some(c) = t.caps.get_mut(*slot) {
                            *c = t.pos;
                        }
                        t.pc += 1;
                    }
                    Inst::Mark(k) => {
                        t.marks[*k] = t.pos;
                        t.pc += 1;
                    }
                    Inst::Check(k) => {
                        if t.marks[*k] == t.pos {
                            break;
                        }
                        t.pc += 1;
                    }
                    Inst::Look(l) => {
                        if !self.look(*l, hay, t.pos) {
                            break;
                        }
                        t.pc += 1;
                    }
                    Inst::Backref(g) => {
                        let (a, b) = (t.caps[2 * g], t.caps[2 * g + 1]);
                        if a == UNSET || b == UNSET {
                            break;
                        }
                        let len = b - a;
                        if hay.len() - t.pos < len || hay[a..b] != hay[t.pos..t.pos + len] {
                            break;
                        }
                        t.pos += len;
                        t.pc += 1;
                    }
                    inst => match self.step(inst, hay, t.pos) {
                        Some(n) => {
                            t.pos += n;
                            t.pc += 1;
                        }
                        None => break,
                    },
                }
            }
        }
        false
    }
}

const UNSET: usize = usize::MAX;

/// バックトラックの 1 経路。
struct Thread {
    pc: usize,
    pos: usize,
    caps: [usize; 2 * (MAX_REF_GROUPS + 1)],
    marks: Vec<usize>,
}

/// DFA の状態の数の上限 (超えたら作り直す)。
const DFA_MAX_STATES: usize = 2048;

/// 遷移が未計算であることを表す値。
const UNKNOWN: u32 = u32::MAX;

/// 遅延構築の DFA (後方参照・単語のアンカー・多バイトの命令を含まないパターン用)。
///
/// 状態は「その位置で次のバイトを待っている命令 (1 バイトを消費する命令) の集合」。
/// 位置の条件は、行頭 (位置 0) と行末 (位置 = 行の長さ) でだけ成り立つものしか無いため、
/// 行の途中の遷移は位置によらず同じになる。各遷移には、遷移先の位置が行の途中なら一致するか、
/// 行末なら一致するかの 2 つのフラグを持たせる。
#[derive(Debug)]
struct Dfa {
    /// 状態ごとの命令の集合。
    sets: Vec<Vec<usize>>,
    /// `trans[state * 256 + byte]` = 遷移先 << 2 | 行末なら一致 << 1 | 途中なら一致。
    trans: Vec<u32>,
    ids: std::collections::HashMap<Vec<usize>, u32>,
    /// 位置 0 の状態 (行の長さが 0 か) ごと: (状態, 一致するか)。
    start: [Option<(u32, bool)>; 2],
    /// 行の途中で何も進行していない状態 (開始のスレッドだけ)。
    idle: Option<u32>,
    stack: Vec<usize>,
    seen: Vec<bool>,
}

impl Dfa {
    fn new() -> Self {
        Dfa {
            sets: Vec::new(),
            trans: Vec::new(),
            ids: std::collections::HashMap::new(),
            start: [None; 2],
            idle: None,
            stack: Vec::new(),
            seen: Vec::new(),
        }
    }

    fn reset(&mut self) {
        self.sets.clear();
        self.trans.clear();
        self.ids.clear();
        self.start = [None; 2];
        self.idle = None;
    }

    /// `kernel` から空遷移で届く消費する命令の集合と、一致に届くか。
    fn closure(
        &mut self,
        re: &Regex,
        kernel: &[usize],
        at_start: bool,
        at_end: bool,
    ) -> (Vec<usize>, bool) {
        self.seen.clear();
        self.seen.resize(re.prog.len(), false);
        self.stack.clear();
        self.stack.extend(kernel.iter().rev());
        let mut set = Vec::new();
        let mut matched = false;
        while let Some(pc) = self.stack.pop() {
            if std::mem::replace(&mut self.seen[pc], true) {
                continue;
            }
            match &re.prog[pc] {
                Inst::Match => matched = true,
                Inst::Jmp(x) => self.stack.push(*x),
                Inst::Split(x, y) => {
                    self.stack.push(*y);
                    self.stack.push(*x);
                }
                Inst::Save(_) | Inst::Mark(_) | Inst::Check(_) => self.stack.push(pc + 1),
                Inst::Look(l) => {
                    let ok = match l {
                        Look::LineStart | Look::BufStart => at_start,
                        _ => at_end,
                    };
                    if ok {
                        self.stack.push(pc + 1);
                    }
                }
                _ => set.push(pc),
            }
        }
        set.sort_unstable();
        (set, matched)
    }

    fn intern(&mut self, set: Vec<usize>) -> u32 {
        if let Some(&id) = self.ids.get(&set) {
            return id;
        }
        let id = self.sets.len() as u32;
        self.sets.push(set.clone());
        self.ids.insert(set, id);
        self.trans.extend(std::iter::repeat_n(UNKNOWN, 256));
        id
    }

    /// 状態 `state` からバイト `b` での遷移を求める。
    fn compute(&mut self, re: &Regex, state: u32, b: u8) -> u32 {
        let mut kernel: Vec<usize> = self.sets[state as usize]
            .iter()
            .filter(|&&pc| match &re.prog[pc] {
                Inst::Byte(c) => *c == b,
                Inst::Set(set) => set.contains(b),
                Inst::Any => b != 0,
                _ => false,
            })
            .map(|&pc| pc + 1)
            .collect();
        if !re.anchored {
            kernel.push(0);
        }
        let (set, mid) = self.closure(re, &kernel, false, false);
        let end = mid || self.closure(re, &kernel, false, true).1;
        let next = self.intern(set);
        let t = next << 2 | u32::from(end) << 1 | u32::from(mid);
        self.trans[state as usize * 256 + usize::from(b)] = t;
        t
    }

    /// `hay` の中に一致があるか。状態が多すぎて作り直しが続く場合は `None` (Pike VM に任せる)。
    fn search(&mut self, re: &Regex, hay: &[u8]) -> Option<bool> {
        if self.sets.len() > DFA_MAX_STATES {
            self.reset();
        }
        let empty = usize::from(hay.is_empty());
        let (mut state, matched) = match self.start[empty] {
            Some(s) => s,
            None => {
                let (set, m) = self.closure(re, &[0], true, hay.is_empty());
                let s = (self.intern(set), m);
                self.start[empty] = Some(s);
                s
            }
        };
        if matched || hay.is_empty() {
            return Some(matched);
        }
        let idle = match self.idle {
            Some(i) => i,
            None => {
                let (set, _) = self.closure(re, &[0], false, false);
                let i = self.intern(set);
                self.idle = Some(i);
                i
            }
        };
        let last = hay.len() - 1;
        let mut pos = 0;
        loop {
            let b = hay[pos];
            let mut t = self.trans[state as usize * 256 + usize::from(b)];
            if t == UNKNOWN {
                if self.sets.len() > DFA_MAX_STATES {
                    return None;
                }
                t = self.compute(re, state, b);
            }
            if pos == last {
                return Some(t & 2 != 0);
            }
            if t & 1 != 0 {
                return Some(true);
            }
            state = t >> 2;
            pos += 1;
            if state == idle {
                if re.anchored {
                    // 行頭に固定したパターンで進行中のものが無い (これ以上一致しない)
                    return Some(false);
                }
                if !re.can_be_empty && !re.first.contains(hay[pos]) {
                    // 何も進行していなければ、次の候補の位置まで飛ばす
                    match re.next_candidate(hay, pos) {
                        Some(p) => pos = p,
                        None => return Some(false),
                    }
                }
            }
        }
    }
}

/// 後方参照の無いパターンの照合 (Pike VM)。すべての開始位置を同時に進める。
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

    /// `hay` の中に一致があるか。
    fn search(&mut self, re: &Regex, hay: &[u8]) -> bool {
        for set in &mut self.sets {
            set.clear();
        }
        let mut pos = 0;
        if !re.can_be_empty && !re.anchored {
            match re.next_candidate(hay, 0) {
                Some(p) => pos = p,
                None => return false,
            }
        }
        loop {
            if re.can_start(hay, pos) && self.add(re, hay, pos % LOOKAHEAD, 0, pos) {
                return true;
            }
            let slot = pos % LOOKAHEAD;
            if !self.sets[slot].is_empty() {
                let cur = std::mem::replace(&mut self.sets[slot], SparseSet::new(0));
                let mut found = false;
                for &pc in cur.iter() {
                    if let Some(n) = re.step(&re.prog[pc], hay, pos) {
                        if self.add(re, hay, (pos + n) % LOOKAHEAD, pc + 1, pos + n) {
                            found = true;
                            break;
                        }
                    }
                }
                self.sets[slot] = cur;
                self.sets[slot].clear();
                if found {
                    return true;
                }
            }
            if pos >= hay.len() {
                return false;
            }
            pos += 1;
            // 進行中のスレッドが無ければ、次の候補の位置まで飛ばす
            if self.sets.iter().all(SparseSet::is_empty) {
                if re.anchored {
                    return false;
                }
                if !re.can_be_empty {
                    match re.next_candidate(hay, pos) {
                        Some(p) => pos = p,
                        None => return false,
                    }
                }
            }
        }
    }

    /// `pc` から空遷移で届く命令をすべて位置 `pos` の集合に加える。一致に届いたら真。
    fn add(&mut self, re: &Regex, hay: &[u8], slot: usize, pc: usize, pos: usize) -> bool {
        self.stack.clear();
        self.stack.push(pc);
        while let Some(pc) = self.stack.pop() {
            if !self.sets[slot].insert(pc) {
                continue;
            }
            match &re.prog[pc] {
                Inst::Match => return true,
                Inst::Jmp(x) => self.stack.push(*x),
                Inst::Split(x, y) => {
                    self.stack.push(*y);
                    self.stack.push(*x);
                }
                Inst::Save(_) | Inst::Mark(_) | Inst::Check(_) => self.stack.push(pc + 1),
                Inst::Look(l) if re.look(*l, hay, pos) => self.stack.push(pc + 1),
                _ => {}
            }
        }
        false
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

/// glibc の `OP_UTF8_PERIOD` の判定 (`RE_DOT_NOT_NULL`)。一致したときの長さを返す。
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
        Node::Repeat(n, min, max) => Node::Repeat(Box::new(to_char_mode(*n)), min, max),
        other => other,
    }
}

/// 単純なパターン (リテラルと行頭・行末のアンカーだけ) なら高速な照合の方法を返す。
fn fast_path(node: &Node) -> Option<Fast> {
    let mut items: &[Node] = match node {
        Node::Empty => return Some(Fast::Always),
        Node::Concat(v) => v,
        n => std::slice::from_ref(n),
    };
    let mut start = false;
    let mut end = false;
    // 行には改行が無いので、行のアンカーとバッファのアンカーは同じ
    if let [Node::Look(Look::LineStart | Look::BufStart), rest @ ..] = items {
        start = true;
        items = rest;
    }
    if let [rest @ .., Node::Look(Look::LineEnd | Look::BufEnd)] = items {
        end = true;
        items = rest;
    }
    let mut lit = Vec::with_capacity(items.len());
    for n in items {
        match n {
            Node::Byte(b) => lit.push(*b),
            // UTF-8 の多バイト文字のリテラル
            Node::Concat(v) => {
                for m in v {
                    match m {
                        Node::Byte(b) => lit.push(*b),
                        _ => return None,
                    }
                }
            }
            _ => return None,
        }
    }
    if lit.is_empty() && !start && !end {
        return Some(Fast::Always);
    }
    Some(Fast::Literal {
        finder: Box::new(memmem::Finder::new(&lit).into_owned()),
        start,
        end,
    })
}

struct Compiler {
    prog: Vec<Inst>,
    n_marks: usize,
}

impl Compiler {
    fn push(&mut self, inst: Inst) -> Result<(), Error> {
        if self.prog.len() >= MAX_PROGRAM {
            return Err(Error::Size);
        }
        self.prog.push(inst);
        Ok(())
    }

    fn compile(&mut self, node: &Node) -> Result<(), Error> {
        match node {
            Node::Empty => {}
            Node::Byte(b) => self.push(Inst::Byte(*b))?,
            Node::Set(set) => self.push(Inst::Set(*set))?,
            Node::Any => self.push(Inst::Any)?,
            Node::Class(c) => self.push(Inst::Class(c.clone()))?,
            Node::Look(l) => self.push(Inst::Look(*l))?,
            Node::Group(n, idx) => {
                self.push(Inst::Save(2 * idx))?;
                self.compile(n)?;
                self.push(Inst::Save(2 * idx + 1))?;
            }
            Node::Backref(idx) => self.push(Inst::Backref(*idx))?,
            Node::Concat(v) => {
                for n in v {
                    self.compile(n)?;
                }
            }
            Node::Alt(v) => {
                let mut jumps = Vec::new();
                for (i, n) in v.iter().enumerate() {
                    if i + 1 < v.len() {
                        let split = self.prog.len();
                        self.push(Inst::Split(split + 1, 0))?;
                        self.compile(n)?;
                        jumps.push(self.prog.len());
                        self.push(Inst::Jmp(0))?;
                        let next = self.prog.len();
                        self.prog[split] = Inst::Split(split + 1, next);
                    } else {
                        self.compile(n)?;
                    }
                }
                let end = self.prog.len();
                for j in jumps {
                    self.prog[j] = Inst::Jmp(end);
                }
            }
            Node::Repeat(n, min, max) => {
                for _ in 0..*min {
                    self.compile(n)?;
                }
                match max {
                    None => self.star(n)?,
                    Some(max) => {
                        // 残りの `<re>{0,k}` は (<re>(<re>...)?)? の形にする
                        let mut splits = Vec::new();
                        for _ in *min..*max {
                            splits.push(self.prog.len());
                            self.push(Inst::Split(0, 0))?;
                            self.compile(n)?;
                        }
                        let end = self.prog.len();
                        for s in splits {
                            self.prog[s] = Inst::Split(s + 1, end);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn star(&mut self, n: &Node) -> Result<(), Error> {
        let mark = self.n_marks;
        self.n_marks += 1;
        let split = self.prog.len();
        self.push(Inst::Split(split + 1, 0))?;
        self.push(Inst::Mark(mark))?;
        self.compile(n)?;
        self.push(Inst::Check(mark))?;
        self.push(Inst::Jmp(split))?;
        let end = self.prog.len();
        self.prog[split] = Inst::Split(split + 1, end);
        Ok(())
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
                    (1..=255u8).for_each(|b| all.insert(b));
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
            Inst::Save(_) | Inst::Mark(_) | Inst::Check(_) | Inst::Look(_) => stack.push(pc + 1),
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

/// 区間指定の数値の後ろの字句 (glibc の `fetch_number` が止まった字句)。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    End,
    Close,
    Comma,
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
}

impl ParserState<'_> {
    /// 位置 `self.pos` の字句と長さ。`caret_anchors` は `^` を常にアンカーとみなす位置か
    /// (`\(` と `\|` の直後。glibc の `RE_CARET_ANCHORS_HERE`)。
    fn peek(&self, caret_anchors: bool) -> (Token, usize) {
        let pos = self.pos;
        let Some(&c) = self.pat.get(pos) else {
            return (Token::End, 0);
        };
        if c == b'\\' {
            let Some(&c2) = self.pat.get(pos + 1) else {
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
            b'^' if pos == 0 || caret_anchors => Token::Anchor(Look::LineStart),
            b'$' if self.dollar_is_anchor(pos) => Token::Anchor(Look::LineEnd),
            _ => Token::Char(c),
        };
        (t, 1)
    }

    /// `$` がアンカーか (パターンの末尾か、直後が `\|` か `\)`)。
    fn dollar_is_anchor(&self, pos: usize) -> bool {
        match self.pat.get(pos + 1..pos + 3) {
            None => pos + 1 == self.pat.len(),
            Some(next) => next == b"\\|" || next == b"\\)",
        }
    }

    /// `\|` で区切られた並び。`caret_first` は最初の字句で `^` をアンカーとみなすか。
    fn parse_reg_exp(&mut self, nest: usize, caret_first: bool) -> Result<Node, Error> {
        let initial = self.completed;
        let mut branches = vec![self.parse_branch(nest, caret_first)?];
        while self.peek(false).0 == Token::Alt {
            self.pos += 2;
            let (t, _) = self.peek(true);
            let ends = t == Token::Alt || t == Token::End || (nest > 0 && t == Token::CloseGroup);
            branches.push(if ends {
                Node::Empty
            } else {
                // glibc と同じく、前の分岐で閉じたグループは後方参照できない
                // (選択の後では、すべての分岐で閉じたグループを参照できる)
                let accumulated = self.completed;
                self.completed = initial;
                let branch = self.parse_branch(nest, true)?;
                self.completed |= accumulated;
                branch
            });
        }
        Ok(if branches.len() == 1 {
            branches.pop().unwrap_or(Node::Empty)
        } else {
            Node::Alt(branches)
        })
    }

    /// 連接。`caret_first` は最初の字句で `^` をアンカーとみなすか。
    fn parse_branch(&mut self, nest: usize, caret_first: bool) -> Result<Node, Error> {
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let caret = caret_first && first;
            let (t, _) = self.peek(caret);
            if t == Token::End || t == Token::Alt || (nest > 0 && t == Token::CloseGroup) {
                break;
            }
            items.push(self.parse_expression(nest, caret)?);
            first = false;
        }
        Ok(match items.len() {
            0 => Node::Empty,
            1 => items.pop().unwrap_or(Node::Empty),
            _ => Node::Concat(items),
        })
    }

    /// 1 つの要素と後置演算子。
    fn parse_expression(&mut self, nest: usize, caret: bool) -> Result<Node, Error> {
        let (t, len) = self.peek(caret);
        let start = self.pos;
        self.pos += len;
        let mut node = match t {
            Token::End | Token::Alt => return Ok(Node::Empty),
            Token::TrailingBackslash => return Err(Error::Escape),
            Token::CloseGroup => return Err(Error::RParen),
            Token::Char(c) => self.literal(c, start + len - 1),
            // 式の先頭の繰り返し演算子はリテラル (RE_CONTEXT_INDEP_OPS 等が無い)
            Token::Star => Node::Byte(b'*'),
            Token::Plus => Node::Byte(b'+'),
            Token::Quest => Node::Byte(b'?'),
            Token::OpenDup => Node::Byte(b'{'),
            Token::CloseDup => Node::Byte(b'}'),
            Token::Period => Node::Any,
            Token::OpenBracket => self.parse_bracket()?,
            Token::OpenGroup => self.parse_sub_exp(nest + 1)?,
            Token::Backref(idx) => {
                if self.completed & (1 << idx) == 0 {
                    return Err(Error::Subreg);
                }
                self.has_backref = true;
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
            let (min, max) = match t {
                Token::Star => (0, None),
                Token::Plus => (1, None),
                Token::Quest => (0, Some(1)),
                Token::OpenDup => {
                    self.pos += len;
                    self.parse_interval()?
                }
                _ => break,
            };
            if t != Token::OpenDup {
                self.pos += len;
            }
            node = repeat(node, min, max);
        }
        Ok(node)
    }

    /// `\{` の後ろの区間指定 (glibc の `parse_dup_op`)。
    fn parse_interval(&mut self) -> Result<(u32, Option<u32>), Error> {
        let (mut start, mut stop) = self.fetch_number();
        if start == -1 {
            if stop == Stop::Comma {
                // `{,m}` は `{0,m}`
                start = 0;
            } else {
                // `{}` は不正
                return Err(Error::BadBr);
            }
        }
        let mut end = 0;
        if start != -2 {
            end = match stop {
                Stop::Close => start,
                Stop::Comma => {
                    let (n, s) = self.fetch_number();
                    stop = s;
                    n
                }
                Stop::End => -2,
            };
        }
        if start == -2 || end == -2 {
            return Err(if stop == Stop::End {
                Error::Brace
            } else {
                Error::BadBr
            });
        }
        if (end != -1 && start > end) || stop != Stop::Close {
            return Err(Error::BadBr);
        }
        if RE_DUP_MAX < if end == -1 { start } else { end } {
            return Err(Error::Size);
        }
        // ここでは 0..=RE_DUP_MAX (end は -1 なら上限なし)
        let start = u32::try_from(start).unwrap_or(0);
        let end = u32::try_from(end).ok();
        Ok((start, end))
    }

    /// glibc の `fetch_number`。数字が無ければ -1、不正なら -2。
    fn fetch_number(&mut self) -> (i64, Stop) {
        let mut num: i64 = -1;
        loop {
            let (t, len) = self.peek(false);
            if t == Token::End {
                return (-2, Stop::End);
            }
            // glibc の token->opr.c (エスケープなら `\` の次の文字)
            let c = self.pat[self.pos + len - 1];
            self.pos += len;
            if t == Token::CloseDup {
                return (num, Stop::Close);
            }
            if c == b',' {
                return (num, Stop::Comma);
            }
            num = if !matches!(t, Token::Char(_)) || !c.is_ascii_digit() || num == -2 {
                -2
            } else if num == -1 {
                i64::from(c - b'0')
            } else {
                (RE_DUP_MAX + 1).min(num * 10 + i64::from(c - b'0'))
            };
        }
    }

    /// `\(` の後ろのグループ (glibc の `parse_sub_exp`)。
    fn parse_sub_exp(&mut self, nest: usize) -> Result<Node, Error> {
        self.n_groups += 1;
        let idx = self.n_groups;
        let inner = if self.peek(true).0 == Token::CloseGroup {
            Node::Empty
        } else {
            let inner = self.parse_reg_exp(nest, true)?;
            if self.peek(false).0 != Token::CloseGroup {
                return Err(Error::Paren);
            }
            inner
        };
        self.pos += 2;
        if idx <= MAX_REF_GROUPS {
            self.completed |= 1 << idx;
        }
        Ok(Node::Group(Box::new(inner), idx))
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
                if pred.matches_byte(b) != negate {
                    set.insert(b);
                }
            }
            return Node::Set(set);
        }
        self.needs_chars = true;
        let mut ascii = ByteSet::default();
        for b in 0..0x80u8 {
            if pred.matches_byte(b) != negate {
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
        if self.pos >= self.pat.len() {
            return Err(Error::BadPat);
        }
        if self.pat[self.pos] == b'^' {
            negate = true;
            self.pos += 1;
            if self.pos >= self.pat.len() {
                return Err(Error::BadPat);
            }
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
            // 文字クラスと同値クラスの後ろの `-` は範囲にしない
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
                    if self.utf8 {
                        // C.UTF-8 (照合規則が無い) では多バイト文字や不正なバイトを範囲の端にできない
                        if lo >= 0x80 || hi >= 0x80 {
                            return Err(Error::Collate);
                        }
                        self.needs_chars = true;
                    }
                    for b in lo..=hi.min(255) {
                        bytes.insert(b as u8);
                    }
                }
                None => match start {
                    Elem::Byte(b) | Elem::Equiv(b) => {
                        if self.utf8 && b >= 0x80 {
                            // 不正なバイト (文字単位の方式ではどの入力にも一致しない)
                            self.needs_chars = true;
                        } else {
                            bytes.insert(b);
                        }
                    }
                    Elem::Char(c) => {
                        self.needs_chars = true;
                        ranges.push((c, c));
                    }
                    Elem::Class(p) => {
                        for b in 0..=255u8 {
                            if p.matches_byte(b) {
                                bytes.insert(b);
                            }
                        }
                        if self.utf8 {
                            self.needs_chars = true;
                            preds.push(p);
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
                    if i + 1 >= self.pat.len() || i - name_start >= 32 {
                        return Err(Error::Brack);
                    }
                    if self.pat[i] == delim && self.pat[i + 1] == b']' {
                        break;
                    }
                    i += 1;
                }
                let name = &self.pat[name_start..i];
                self.pos = i + 2;
                if delim == b':' {
                    return Pred::from_name(name).map(Elem::Class).ok_or(Error::Ctype);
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
                if n > 1 {
                    self.pos += n;
                    return Ok(Elem::Char(u32::from(ch)));
                }
            }
        }
        self.pos += 1;
        Ok(Elem::Byte(c))
    }
}

/// 繰り返しを付ける (glibc と同じく `{0}` と `{0,0}` は空になる)。
fn repeat(node: Node, min: u32, max: Option<u32>) -> Node {
    if matches!(node, Node::Empty) || (min == 0 && max == Some(0)) {
        return Node::Empty;
    }
    Node::Repeat(Box::new(node), min, max)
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
        Regex::new(pat.as_bytes(), false).unwrap().is_match(hay)
    }

    fn mu(pat: &str, hay: &[u8]) -> bool {
        Regex::new(pat.as_bytes(), true).unwrap().is_match(hay)
    }

    fn err(pat: &str) -> Error {
        Regex::new(pat.as_bytes(), false).unwrap_err()
    }

    #[test]
    fn literals_and_operators() {
        assert!(m("a", b"xax"));
        assert!(!m("a", b"xyz"));
        assert!(m("", b""));
        assert!(m("ab*c", b"xacx"));
        assert!(m("ab*c", b"abbbc"));
        assert!(!m("ab*c", b"abd"));
        // + と ? はリテラル、\+ と \? が演算子
        assert!(m("a+", b"a+"));
        assert!(!m("a+", b"aa"));
        assert!(m("^a\\+$", b"aaa"));
        assert!(m("^ab\\?c$", b"ac"));
        assert!(!m("^ab\\?c$", b"abbc"));
        // | はリテラル、\| が選択
        assert!(m("a|b", b"a|b"));
        assert!(!m("a|b", b"a"));
        assert!(m("x\\|y", b"y"));
        // 式の先頭の繰り返しはリテラル
        assert!(m("*a", b"*a"));
        assert!(!m("*a", b"a"));
        assert!(m("\\(*a\\)", b"*a"));
        assert!(m("a\\|*b", b"*b"));
        assert!(m("\\{1\\}a", b"{1}a"));
        assert!(m("a**", b"x"));
        assert!(m("x[ab]*y", b"zxababy"));
        assert!(!m("x[ab]*y", b"zxabcy"));
    }

    #[test]
    fn intervals() {
        assert!(m("^a\\{2\\}$", b"aa"));
        assert!(!m("^a\\{2\\}$", b"aaa"));
        assert!(m("^a\\{2,\\}$", b"aaaa"));
        assert!(m("^a\\{,2\\}$", b""));
        assert!(!m("^a\\{1,2\\}$", b"aaa"));
        assert!(m("^xa\\{0\\}y$", b"xy"));
        assert!(m("^a\\{1\\}\\{2\\}$", b"aa"));
        assert!(!m("^a\\{1\\}\\{2\\}$", b"a"));
        assert!(m("^\\(ab\\)\\{2\\}$", b"abab"));
        assert_eq!(err("a\\{2,1\\}"), Error::BadBr);
        assert_eq!(err("a\\{x\\}"), Error::BadBr);
        assert_eq!(err("a\\{\\}"), Error::BadBr);
        assert_eq!(err("a\\{1,2,3\\}"), Error::BadBr);
        assert_eq!(err("a\\{1"), Error::Brace);
        assert_eq!(err("a\\{1,"), Error::Brace);
        assert_eq!(err("a\\{99999\\}"), Error::Size);
        assert_eq!(err("a\\{32768\\}"), Error::Size);
    }

    #[test]
    fn anchors() {
        assert!(m("^a", b"ab"));
        assert!(!m("^a", b"ba"));
        assert!(m("a^", b"a^"));
        assert!(m("a$", b"ba"));
        assert!(!m("a$", b"ab"));
        assert!(m("a$b", b"a$b"));
        assert!(m("^*", b"*b"));
        assert!(!m("^*", b"a*"));
        assert!(m("\\(^a\\)", b"ab"));
        assert!(!m("\\(^a\\)", b"ba"));
        assert!(m("\\(a$\\)", b"ba"));
        assert!(m("x\\|^a", b"ab"));
        assert!(m("^$", b""));
        assert!(!m("^$", b"a"));
        assert!(m("\\<foo\\>", b"a foo b"));
        assert!(!m("\\<foo\\>", b"afoo"));
        assert!(m("\\bfoo", b"foo"));
        assert!(m("\\Boo", b"foo"));
        assert!(m("\\`a", b"ab"));
        assert!(m("b\\'", b"ab"));
    }

    #[test]
    fn backrefs() {
        assert!(m("\\(a\\)\\1", b"xaay"));
        assert!(!m("\\(a\\)\\1", b"xay"));
        assert!(m("^\\(.*\\)\\1$", b"abcabc"));
        assert!(!m("^\\(.*\\)\\1$", b"abcab"));
        assert_eq!(err("\\1"), Error::Subreg);
        assert_eq!(err("\\(a\\)\\2"), Error::Subreg);
        assert_eq!(err("\\(\\1\\)"), Error::Subreg);
        assert_eq!(err("\\(a\\)\\|\\1"), Error::Subreg);
    }

    #[test]
    fn brackets() {
        assert!(m("[]a]", b"x]"));
        assert!(m("[^a]", b"ab"));
        assert!(!m("[^a]", b"aa"));
        assert!(m("[a-]", b"-x"));
        assert!(m("[[.a.]-c]", b"b"));
        assert!(!m("[z-a]", b"za"));
        assert!(m("[[:digit:]]", b"x5"));
        assert!(!m("[[:digit:]]", b"xy"));
        assert!(m("^[[:alpha:][:space:]]*$", b"ab c"));
        assert!(m("[[=a=]b]", b"a"));
        assert!(!m("[[:alpha:]]", b"\xc3\xa9"));
        assert_eq!(err("[[.ab.]]"), Error::Collate);
        assert_eq!(err("[[:foo:]]"), Error::Ctype);
        assert_eq!(err("[[=a=]-c]"), Error::Range);
        assert_eq!(err("[[:alpha:]-z]"), Error::Range);
        assert_eq!(err("[a-c-e]"), Error::Range);
        assert_eq!(err("[]"), Error::Brack);
        assert_eq!(err("[a"), Error::Brack);
        assert_eq!(err("[[:alpha:]"), Error::Brack);
        assert_eq!(err("["), Error::BadPat);
        assert_eq!(err("[^"), Error::BadPat);
    }

    #[test]
    fn dot_and_nul() {
        assert!(!m(".", b"\0"));
        assert!(m(".", b"\0a"));
        assert!(m("[^a]", b"\0"));
        assert!(m("^.$", b"\xff"));
        assert!(!mu("^.$", b"\xff"));
        assert!(mu("^.$", "é".as_bytes()));
        assert!(!m("^.$", "é".as_bytes()));
    }

    #[test]
    fn utf8_classes() {
        assert!(mu("^[[:alpha:]]$", "é".as_bytes()));
        assert!(mu("^\\w$", "é".as_bytes()));
        assert!(!mu("[^a]", b"\xff"));
        assert!(mu("^[é]$", "é".as_bytes()));
        assert!(mu("^é*$", "éé".as_bytes()));
        assert_eq!(
            Regex::new("[a-é]".as_bytes(), true).unwrap_err(),
            Error::Collate
        );
    }

    #[test]
    fn errors() {
        assert_eq!(err("\\("), Error::Paren);
        assert_eq!(err("\\(a"), Error::Paren);
        assert_eq!(err("a\\)"), Error::RParen);
        assert_eq!(err("a\\"), Error::Escape);
    }
}
