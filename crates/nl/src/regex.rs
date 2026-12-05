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
use std::collections::HashMap;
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
    /// 繰り返しの本体に入ったことを記録する (後方参照ありの探索で空の反復を止める)。
    Mark(usize),
    /// 繰り返しの本体が空でなかったことを確認する。空だった場合は、そこで得たグループの値を
    /// 保ったまま繰り返しの出口 (2 つ目) へ進む (glibc と同じく空の反復を 1 回だけ許す)。
    Check(usize, usize),
    /// 繰り返しを抜けたので、記録を消す (バックトラックの状態の数を減らす)。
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
    /// `first` の探し方 (コンパイル時に求めておく)。
    prefilter: Prefilter,
    /// 後方参照されるグループのビット集合。
    referenced: u32,
    /// 空文字列に一致しうるか (すべての位置が候補になる)。
    can_be_empty: bool,
    /// 一致は行頭からしか始まらない (パターンが `^` や `` \` `` で始まる)。
    anchored: bool,
    fast: Option<Fast>,
    pike: RefCell<Pike>,
    /// 後方参照の照合の作業領域 (行ごとに確保し直さない)。
    backtrack: RefCell<Backtrack>,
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
            referenced: 0,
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
            prefilter: Prefilter::new(&first),
            first,
            referenced: parser.referenced,
            can_be_empty,
            anchored,
            fast,
            pike: RefCell::new(Pike::new(n)),
            backtrack: RefCell::new(Backtrack::default()),
            dfa: dfa_eligible.then(|| RefCell::new(Dfa::new())),
        })
    }

    /// `hay` (改行を含まない 1 行) の中に一致する部分があるか (glibc の `re_search` が
    /// -1 以外を返すか)。後方参照の照合で調べる状態が多すぎる場合は [`SearchError`]
    /// (glibc の `re_search` が -2 を返す場合に当たる)。
    pub fn is_match(&self, hay: &[u8]) -> Result<bool, SearchError> {
        Ok(match &self.fast {
            Some(Fast::Always) => return Ok(true),
            Some(Fast::Literal { finder, start, end }) => {
                let needle = finder.needle();
                match (start, end) {
                    (false, false) => finder.find(hay).is_some(),
                    (true, false) => hay.starts_with(needle),
                    (false, true) => hay.ends_with(needle),
                    (true, true) => hay == needle,
                }
            }
            None => {
                if let Some(dfa) = &self.dfa {
                    if let Some(m) = dfa.borrow_mut().search(self, hay) {
                        return Ok(m);
                    }
                }
                let approx = self.pike.borrow_mut().search(self, hay);
                if !self.has_backref || !approx {
                    // 後方参照があっても、任意のバイト列とみなした照合 (本来の一致を必ず含む) で
                    // 一致しなければ一致しない
                    return Ok(approx);
                }
                return self.backtrack_search(hay);
            }
        })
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
        let found = match self.prefilter {
            Prefilter::One(a) => memchr::memchr(a, window),
            Prefilter::Two(a, b) => memchr::memchr2(a, b, window),
            Prefilter::Three(a, b, c) => memchr::memchr3(a, b, c, window),
            Prefilter::Set => window.iter().position(|&b| self.first.contains(b)),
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

    /// 後方参照を含む場合の照合 (すべての開始位置・経路を調べる)。
    ///
    /// 同じ状態 (命令・位置・後方参照されるグループの値・繰り返しの本体が空かどうか) から
    /// 一致に届くかは同じなので、一度調べた状態は記録しておき、たどり直さない
    /// (`\(a*\)*b\1` のように分け方が指数個ある繰り返しでも多項式時間で終わる)。
    /// 開始位置は状態に影響しないので、記録はすべての開始位置で共有する。
    ///
    /// 閉じたグループは、短ければ位置でなく中身の文字列で区別する (後方参照の結果は中身だけで
    /// 決まる)。`\(a\|b\).*\1$` のように開始位置ごとにグループの位置が違っても、中身が同じなら
    /// 状態を共有できるので、行の長さにほぼ比例する時間で終わる。
    fn backtrack_search(&self, hay: &[u8]) -> Result<bool, SearchError> {
        // 後方参照されるグループだけを、番号の小さい順に詰めて持つ
        let mut slot_of = [usize::MAX; MAX_REF_GROUPS + 1];
        let mut n_refs = 0;
        for (g, slot) in slot_of.iter_mut().enumerate().skip(1) {
            if self.referenced & (1 << g) != 0 {
                *slot = n_refs;
                n_refs += 1;
            }
        }
        let n_words = self.n_marks.div_ceil(64);
        // 1 つの経路の配置: [命令, 位置, 記録用のグループの値 (2 語ずつ), 印, グループの位置 (2 語ずつ)]。
        // 先頭から印までが状態の記録のキーになる。
        let keys_at = 2;
        let marks_at = keys_at + 2 * n_refs;
        let caps_at = marks_at + n_words;
        let width = caps_at + 2 * n_refs;
        let key_len = caps_at;
        let limit = backtrack_limit(hay.len());
        let mut scratch = self.backtrack.borrow_mut();
        let Backtrack {
            seen,
            stack,
            t,
            reps,
        } = &mut *scratch;
        seen.reset(key_len);
        // 調べ残した経路を `width` 語ずつ積む
        stack.clear();
        t.clear();
        t.resize(width, 0);
        // 短いグループの中身の代表 (位置と長さ)。番号は添字。多くなったら `contents` で引く。
        reps.clear();
        let mut contents: Option<HashMap<&[u8], u64>> = None;
        for s in 0..=hay.len() {
            if !self.can_start(hay, s) {
                continue;
            }
            // この開始位置で記録した状態の数
            let mut own = 0usize;
            t[0] = 0;
            t[1] = s as u64;
            t[keys_at..marks_at].fill(UNSET);
            // ビットが立っていれば「本体に入ってから進んだ」(または記録なし)
            t[marks_at..caps_at].fill(u64::MAX);
            t[caps_at..].fill(UNSET);
            stack.extend_from_slice(t);
            while !stack.is_empty() {
                let top = stack.len() - width;
                t.copy_from_slice(&stack[top..]);
                stack.truncate(top);
                loop {
                    let pc = t[0] as usize;
                    let pos = t[1] as usize;
                    match &self.prog[pc] {
                        Inst::Match => return Ok(true),
                        Inst::Jmp(x) => t[0] = *x as u64,
                        Inst::Split(x, y) => {
                            if seen.contains(&t[..key_len]) {
                                break;
                            }
                            if seen.len() >= limit
                                || seen.bytes() + stack.len() * 8 > MAX_BACKTRACK_BYTES
                            {
                                if own == seen.len() {
                                    // 1 つの開始位置だけで上限を超えた
                                    return Err(SearchError);
                                }
                                // 前の開始位置の記録を捨てて続ける (記録は高速化のためだけのもの)
                                seen.clear();
                                own = 0;
                            }
                            seen.insert(&t[..key_len]);
                            own += 1;
                            t[0] = *y as u64;
                            stack.extend_from_slice(t);
                            t[0] = *x as u64;
                        }
                        Inst::Save(slot) => {
                            // 後方参照されないグループの位置は結果に影響しないので記録しない
                            let i = slot_of.get(slot / 2).copied().unwrap_or(usize::MAX);
                            if i != usize::MAX {
                                let (k, c) = (keys_at + 2 * i, caps_at + 2 * i);
                                if slot % 2 == 0 {
                                    // グループを開く。閉じるまでは前の値を使わない
                                    // (開いたグループへの後方参照は構文エラーになる)
                                    t[c] = pos as u64;
                                    t[c + 1] = UNSET;
                                    t[k] = pos as u64;
                                    t[k + 1] = KEY_OPEN;
                                } else {
                                    let a = t[c] as usize;
                                    t[c + 1] = pos as u64;
                                    if pos - a <= MAX_CONTENT_KEY {
                                        t[k] = intern(hay, a, pos, reps, &mut contents);
                                        t[k + 1] = KEY_CONTENT;
                                    } else {
                                        t[k] = a as u64;
                                        t[k + 1] = pos as u64;
                                    }
                                }
                            }
                            t[0] += 1;
                        }
                        Inst::Mark(k) => {
                            t[marks_at + k / 64] &= !(1 << (k % 64));
                            t[0] += 1;
                        }
                        Inst::Unmark(k) => {
                            t[marks_at + k / 64] |= 1 << (k % 64);
                            t[0] += 1;
                        }
                        Inst::Check(k, exit) => {
                            if t[marks_at + k / 64] & (1 << (k % 64)) == 0 {
                                // 空の反復: 繰り返しを抜ける (グループの値は空のまま確定する)
                                t[0] = *exit as u64;
                            } else {
                                t[0] += 1;
                            }
                        }
                        Inst::Look(l) => {
                            if !self.look(*l, hay, pos) {
                                break;
                            }
                            t[0] += 1;
                        }
                        Inst::Backref(g) => {
                            let c = caps_at + 2 * slot_of[*g];
                            let (a, b) = (t[c], t[c + 1]);
                            if a == UNSET || b == UNSET {
                                break;
                            }
                            let (a, b) = (a as usize, b as usize);
                            let len = b - a;
                            if hay.len() - pos < len || hay[a..b] != hay[pos..pos + len] {
                                break;
                            }
                            if len > 0 {
                                t[marks_at..caps_at].fill(u64::MAX);
                            }
                            t[1] += len as u64;
                            t[0] += 1;
                        }
                        inst => match self.step(inst, hay, pos) {
                            Some(n) => {
                                t[marks_at..caps_at].fill(u64::MAX);
                                t[1] += n as u64;
                                t[0] += 1;
                            }
                            None => break,
                        },
                    }
                }
            }
        }
        Ok(false)
    }
}

/// 後方参照の照合の作業領域。
#[derive(Debug, Default)]
struct Backtrack {
    seen: StateSet,
    stack: Vec<u64>,
    t: Vec<u64>,
    reps: Vec<(usize, usize)>,
}

/// グループの中身 `hay[a..b]` の番号 (同じ中身には同じ番号を返す)。
///
/// 中身の種類が少ないうちは代表 `reps` と直接比べ、多くなったらハッシュ表 `map` を作って引く。
fn intern<'h>(
    hay: &'h [u8],
    a: usize,
    b: usize,
    reps: &mut Vec<(usize, usize)>,
    map: &mut Option<HashMap<&'h [u8], u64>>,
) -> u64 {
    let s = &hay[a..b];
    if let Some(map) = map {
        let next = map.len() as u64;
        return *map.entry(s).or_insert(next);
    }
    if let Some(i) = reps.iter().position(|&(x, y)| hay[x..y] == *s) {
        return i as u64;
    }
    reps.push((a, b));
    if reps.len() > INTERN_LINEAR {
        *map = Some(
            reps.iter()
                .enumerate()
                .map(|(i, &(x, y))| (&hay[x..y], i as u64))
                .collect(),
        );
    }
    (reps.len() - 1) as u64
}

/// グループの中身を代表と直接比べる種類の数の上限。
const INTERN_LINEAR: usize = 8;

/// 状態の集合のハッシュ表の最初の大きさ。
const STATE_SET_INITIAL: usize = 64;

/// 後方参照の照合で調べた状態の集合 (同じ長さの `u64` の列を並べて持つ開番地法のハッシュ表)。
///
/// 状態は数百万個になりうるので、1 個ずつ確保せずに 1 本の配列に詰める。
#[derive(Debug, Default)]
struct StateSet {
    /// 1 個の状態の語数。
    width: usize,
    /// 状態を `width` 語ずつ並べたもの。
    keys: Vec<u64>,
    /// ハッシュ表。0 は空き、それ以外は `keys` の中の番号 + 1。
    table: Vec<u32>,
    len: usize,
}

impl StateSet {
    /// 空にして、状態の語数を `width` にする。
    fn reset(&mut self, width: usize) {
        self.width = width;
        self.clear();
    }

    fn len(&self) -> usize {
        self.len
    }

    /// 使用中の大きさ (バイト)。
    fn bytes(&self) -> usize {
        self.keys.len() * 8 + self.table.len() * 4
    }

    fn clear(&mut self) {
        self.keys.clear();
        if self.table.len() != STATE_SET_INITIAL {
            self.table.clear();
            self.table.resize(STATE_SET_INITIAL, 0);
        } else if self.len > 0 {
            self.table.fill(0);
        }
        self.len = 0;
    }

    fn hash(key: &[u64]) -> u64 {
        let mut h = 0u64;
        for &w in key {
            h = (h.rotate_left(5) ^ w).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
        }
        h ^ (h >> 29)
    }

    /// `key` の入るべき位置 (同じ状態があればその位置、無ければ空きの位置)。
    fn find(&self, key: &[u64]) -> usize {
        let mask = self.table.len() - 1;
        let mut i = Self::hash(key) as usize & mask;
        loop {
            let e = self.table[i] as usize;
            if e == 0 || self.keys[(e - 1) * self.width..e * self.width] == *key {
                return i;
            }
            i = (i + 1) & mask;
        }
    }

    fn contains(&self, key: &[u64]) -> bool {
        self.table[self.find(key)] != 0
    }

    /// 無い状態 `key` を加える。
    fn insert(&mut self, key: &[u64]) {
        if (self.len + 1) * 2 > self.table.len() {
            self.grow();
        }
        let i = self.find(key);
        self.keys.extend_from_slice(key);
        self.len += 1;
        self.table[i] = self.len as u32;
    }

    fn grow(&mut self) {
        let n = self.table.len() * 2;
        self.table.clear();
        self.table.resize(n, 0);
        for e in 1..=self.len {
            let key = &self.keys[(e - 1) * self.width..e * self.width];
            let mut i = Self::hash(key) as usize & (n - 1);
            while self.table[i] != 0 {
                i = (i + 1) & (n - 1);
            }
            self.table[i] = e as u32;
        }
    }
}

/// 長さ `len` の行の後方参照の照合で記録する状態の数の上限 (1 つの開始位置だけで超えたら
/// [`SearchError`] にする)。
///
/// 行の長さに比例させる (GNU が普通に処理する長い行を拒否しないため)。別に、作業領域の大きさを
/// [`MAX_BACKTRACK_BYTES`] で抑える。
fn backtrack_limit(len: usize) -> usize {
    len.saturating_mul(BACKTRACK_STATES_PER_BYTE)
        .max(MIN_BACKTRACK_STATES)
}

/// 状態の数の上限の下限。
const MIN_BACKTRACK_STATES: usize = 1 << 20;
/// 状態の数の上限の、行の 1 バイトあたりの数。
const BACKTRACK_STATES_PER_BYTE: usize = 8;
/// 後方参照の照合の作業領域 (状態の記録・ハッシュ表・調べ残した経路のスタック) の使用中の
/// 大きさの上限。`Vec` は倍々に確保するので、実際の確保はこの 2 倍程度まで (32 ビットの
/// Windows のユーザー空間 2 GiB にも収まる)。
const MAX_BACKTRACK_BYTES: usize = 256 << 20;
/// 閉じたグループを中身の文字列で区別する長さの上限 (長い中身は位置で区別する)。
const MAX_CONTENT_KEY: usize = 64;
/// 状態の記録で、グループが開いていることを表す値 (行の中の位置にはならない)。
const KEY_OPEN: u64 = u64::MAX - 1;
/// 状態の記録で、グループを中身の番号で表していることを表す値。
const KEY_CONTENT: u64 = u64::MAX - 2;

/// 照合に必要な資源が多すぎる (glibc の `re_search` が -2 を返す場合に当たる)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchError;

/// 後方参照の照合で、グループの位置が未設定であることを表す値。
const UNSET: u64 = u64::MAX;

/// 開始位置の候補を探す方法 (一致の先頭になりうるバイトをコンパイル時に求めておく)。
#[derive(Clone, Copy, Debug)]
enum Prefilter {
    One(u8),
    Two(u8, u8),
    Three(u8, u8, u8),
    Set,
}

impl Prefilter {
    fn new(set: &ByteSet) -> Self {
        let bytes: Vec<u8> = set.iter().take(4).collect();
        match bytes[..] {
            [a] => Prefilter::One(a),
            [a, b] => Prefilter::Two(a, b),
            [a, b, c] => Prefilter::Three(a, b, c),
            _ => Prefilter::Set,
        }
    }
}

/// DFA の状態の数の上限 (超えたら作り直す)。
const DFA_MAX_STATES: usize = 2048;

/// DFA を作り直す回数の上限 (超えたらその正規表現では DFA を使わない)。
const DFA_MAX_RESETS: u32 = 4;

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
    /// 状態数の上限に達して作り直した回数。
    resets: u32,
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
            resets: 0,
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
                Inst::Save(_) | Inst::Mark(_) | Inst::Check(..) | Inst::Unmark(_) => {
                    self.stack.push(pc + 1)
                }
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
            if self.resets >= DFA_MAX_RESETS {
                // 作り直しが続くパターンでは DFA を使わない (Pike VM に任せる)
                return None;
            }
            self.resets += 1;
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
                    if let Inst::Backref(_) = re.prog[pc] {
                        // 後方参照は任意のバイト列とみなす: 1 バイト進めて同じ命令に留まる
                        // (先へ進む空遷移は `add` で加えてある)
                        if pos < hay.len() && self.add(re, hay, (pos + 1) % LOOKAHEAD, pc, pos + 1)
                        {
                            found = true;
                            break;
                        }
                        continue;
                    }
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
                Inst::Save(_) | Inst::Mark(_) | Inst::Check(..) | Inst::Unmark(_) => {
                    self.stack.push(pc + 1)
                }
                // 後方参照は任意のバイト列 (空を含む) とみなす。集合に残し、`search` で
                // 1 バイトずつ進めて同じ命令に留まる。ここでは空として先へ進む
                Inst::Backref(_) => self.stack.push(pc + 1),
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
        let check = self.prog.len();
        self.push(Inst::Check(mark, 0))?;
        self.push(Inst::Jmp(split))?;
        let end = self.prog.len();
        self.push(Inst::Unmark(mark))?;
        self.prog[split] = Inst::Split(split + 1, end);
        self.prog[check] = Inst::Check(mark, end);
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
    /// 後方参照されるグループのビット集合。
    referenced: u32,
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
        // 繰り返しを重ねた木の深さ (必要になったときに求める)
        let mut depth = None;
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
            let d = depth.get_or_insert_with(|| node_depth(&node));
            *d += 1;
            if *d > MAX_DEPTH {
                return Err(Error::Size);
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
        if nest > MAX_NEST {
            // 再帰が深くなりすぎないようにする (glibc は 1 万段程度まで受け付ける)
            return Err(Error::Size);
        }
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

/// グループの入れ子の上限 (構文解析の再帰の深さ)。
const MAX_NEST: usize = 500;

/// 繰り返しを重ねた構文木の深さの上限 (コンパイル・破棄の再帰の深さ)。
const MAX_DEPTH: usize = 1500;

/// 構文木の深さ (再帰を使わずに求める)。
fn node_depth(node: &Node) -> usize {
    let mut max = 0;
    let mut stack = vec![(node, 1)];
    while let Some((n, d)) = stack.pop() {
        max = max.max(d);
        match n {
            Node::Group(inner, _) | Node::Repeat(inner, _, _) => stack.push((inner, d + 1)),
            Node::Concat(v) | Node::Alt(v) => stack.extend(v.iter().map(|m| (m, d + 1))),
            _ => {}
        }
    }
    max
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
    fn empty_iteration_fixes_group() {
        // glibc は空の反復を 1 回だけ認め、そのときのグループの値 (空) を確定させる
        assert!(m("^\\(a*\\)*\\1x$", b"x"));
        assert!(m("\\(a*\\)*\\1x", b"x"));
        assert!(m("^\\(b*\\)*a\\1$", b"a"));
        assert!(m("^\\(a\\|\\)*\\1b", b"b"));
        assert!(m("^\\(a\\|\\)*\\1b", b"ab"));
        assert!(mu("^\\(a\\|\\)*\\1b", b"ab"));
    }

    #[test]
    fn backrefs_do_not_explode() {
        let a24 = vec![b'a'; 24];
        assert!(!m("\\(a*\\)*b\\1", &a24));
        assert!(!m("\\(a*\\)*\\(a*\\)*b\\1", &a24));
        let a2000 = vec![b'a'; 2000];
        assert!(!m("\\(a*\\)\\(a*\\)\\(a*\\)x\\1\\2\\3", &a2000));
        let mut hay = vec![b'a'; 30];
        hay.push(b'b');
        hay.extend_from_slice(&[b'a'; 10]);
        assert!(m("\\(a*\\)*b\\1", &hay));
    }

    #[test]
    fn approximation_keeps_long_backrefs() {
        // 近似の照合が 2 バイト以上の後方参照の一致を落とさない
        assert!(m("\\(ab\\)x\\1$", b"abxab"));
        assert!(!m("\\(ab\\)x\\1$", b"abxac"));
        assert!(m("\\(.*\\)x\\1$", b"abxab"));
        assert!(m("\\(.*\\)x\\1$", b"bbaxbba"));
        assert!(m("^\\([ab]*\\)x\\1$", b"abbabaxabbaba"));
        assert!(!m("^\\([ab]*\\)x\\1$", b"abbabaxabbab"));
        assert!(mu("\\(.*\\)x\\1$", "éaxéa".as_bytes()));
    }

    #[test]
    fn backrefs_on_long_lines() {
        // 開始位置ごとに状態を作り直さず、長い行でも上限に届かない (GNU は正常に処理する)
        let words = [
            "alpha", "beta", "gamma", "delta", "foo", "bar", "lorem", "ipsum",
        ];
        let line = |n: usize, last: &str| {
            let mut v = Vec::new();
            let mut i = 0;
            while v.len() < n {
                v.extend_from_slice(words[i].as_bytes());
                v.push(b' ');
                i = (i * 5 + 3) % words.len();
            }
            v.extend_from_slice(last.as_bytes());
            v
        };
        for n in [5_000, 1_000_000] {
            assert!(!m("\\(a\\|b\\).*\\1$", &line(n, "foo")), "{n}");
            assert!(m("\\(a\\|b\\).*\\1$", &line(n, "delta")), "{n}");
        }
    }

    #[test]
    fn deep_nesting_is_rejected() {
        assert_eq!(err(&"\\(".repeat(MAX_NEST + 1)), Error::Size);
        let stars = format!("a{}", "*".repeat(MAX_DEPTH + 1));
        assert_eq!(err(&stars), Error::Size);
        assert!(Regex::new(b"a**\\{2\\}", false).is_ok());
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
