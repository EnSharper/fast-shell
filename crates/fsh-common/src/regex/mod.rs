//! glibc の `re_compile_pattern` + `re_search` 互換の正規表現 (GNU の tac・csplit・nl が使う
//! BRE 系の構文)。
//!
//! 構文は [`Syntax`] のフラグで切り替える (glibc の `re_syntax_options` に当たる)。
//!
//! - [`Syntax::EMACS`] (GNU tac は `re_syntax_options` を設定しないので値 0 の
//!   `RE_SYNTAX_EMACS`): `*` `+` `?` が後置演算子 (`\+` `\?` はリテラル)、区間指定・
//!   角括弧式の文字クラス (`[:alpha:]`) は無い。`.` は改行以外 (NUL を含む)。
//! - [`Syntax::POSIX_BASIC_LENIENT`] (GNU csplit・nl の
//!   `RE_SYNTAX_POSIX_BASIC & ~RE_CONTEXT_INVALID_DUP & ~RE_NO_EMPTY_RANGES`): `*` と GNU 拡張の
//!   `\+` `\?` が後置演算子 (`+` `?` はリテラル)、区間指定 `\{m,n\}` と文字クラスがある。
//!   `.` は NUL 以外 (改行を含む)。
//!
//! どちらの構文にも共通の規則は次のとおり。
//!
//! - 後置演算子は式の先頭 (パターンの先頭・`\(` や `\|` の直後・アンカーの直後) では
//!   リテラル (`\{` は `{`)。後置演算子は重ねられる (`a**`、`a\{2\}\{3\}`)。
//! - `\(` `\)` がグループ、`\|` が選択 (GNU 拡張)、`\1`〜`\9` が後方参照。
//!   `(` `)` `|` `{` `}` はリテラル。
//! - `^` はパターンの先頭・`\(` や `\|` の直後だけアンカー、`$` はパターンの末尾・`\)` や `\|` の
//!   直前だけアンカー。`newline_anchor` が立つので改行の前後にも一致する。
//! - 角括弧式では `[.x.]` と `[=x=]` が使え、`[z-a]` のような空の範囲もエラーにしない。
//!   `[^...]` は改行にも一致する。
//! - GNU 拡張の `\w` `\W` `\s` `\S` `\b` `\B` `\<` `\>` `` \` `` `\'`。
//! - 一致は POSIX の最長一致 (開始位置ごとに最も長いもの)。
//!
//! UTF-8 ロケールでは glibc と同じく 2 つの方式を使い分ける。
//!
//! - バイト単位 (glibc の `optimize_utf8`): パターンが ASCII だけの角括弧式・`.`・リテラル・
//!   行/バッファのアンカー等だけでできている場合。開始位置は任意のバイトで、`.` は正しい
//!   UTF-8 の 1 文字 (glibc の `OP_UTF8_PERIOD` と同じ判定) か ASCII の 1 文字に一致する。
//!   角括弧式の中の 0x80 以上の 1 バイトの要素は捨てる。
//! - 文字単位: 範囲・否定・非 ASCII・文字クラスを含む角括弧式、`\w` 等、単語のアンカーを
//!   含む場合。開始位置は文字の先頭だけで、`.` や角括弧式は 1 文字に一致し、不正なバイトには
//!   一致しない。
//!
//! 照合は、固定の文字列 (`memmem`)・遅延構築の DFA・Pike VM・状態を記録するバックトラック
//! (後方参照がある場合) を使い分ける。

use std::cell::RefCell;
use std::fmt;

use memchr::memmem;

mod backtrack;
mod charset;
mod compile;
mod dfa;
mod parse;
mod pike;
#[cfg(test)]
mod tests;

use backtrack::{Backtrack, Searcher};
use charset::{decode, decode_before, is_ascii_word, is_char_boundary, is_word_char, ByteSet};
use compile::{Inst, Prefilter};
use dfa::Dfa;
use parse::Look;
use pike::Pike;

/// 構文のフラグ (glibc の `re_syntax_options` のうち、tac・csplit・nl の違いに関わるもの)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Syntax(u32);

impl Syntax {
    /// `RE_BK_PLUS_QM`: `\+` `\?` が演算子 (無ければ `+` `?` が演算子)。
    pub const BK_PLUS_QM: Syntax = Syntax(1);
    /// `RE_CHAR_CLASSES`: 角括弧式の中の `[:alpha:]` 等。
    pub const CHAR_CLASSES: Syntax = Syntax(1 << 1);
    /// `RE_DOT_NEWLINE`: `.` が改行に一致する。
    pub const DOT_NEWLINE: Syntax = Syntax(1 << 2);
    /// `RE_DOT_NOT_NULL`: `.` が NUL に一致しない。
    pub const DOT_NOT_NULL: Syntax = Syntax(1 << 3);
    /// `RE_INTERVALS`: 区間指定 `\{m,n\}`。
    pub const INTERVALS: Syntax = Syntax(1 << 4);

    /// glibc の `RE_SYNTAX_EMACS` (値 0。GNU tac)。
    pub const EMACS: Syntax = Syntax(0);
    /// glibc の `RE_SYNTAX_POSIX_BASIC & ~RE_CONTEXT_INVALID_DUP & ~RE_NO_EMPTY_RANGES`
    /// (GNU csplit・nl)。
    pub const POSIX_BASIC_LENIENT: Syntax = Syntax::BK_PLUS_QM
        .union(Syntax::CHAR_CLASSES)
        .union(Syntax::DOT_NEWLINE)
        .union(Syntax::DOT_NOT_NULL)
        .union(Syntax::INTERVALS);

    /// 両方のフラグを合わせたもの。
    pub const fn union(self, other: Syntax) -> Syntax {
        Syntax(self.0 | other.0)
    }

    /// `other` のフラグをすべて含むか。
    pub const fn contains(self, other: Syntax) -> bool {
        self.0 & other.0 == other.0
    }
}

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

impl std::error::Error for Error {}

/// 照合に必要な資源が多すぎる (glibc の `re_search` が -2 を返す場合に当たる)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchError;

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("error in regular expression search")
    }
}

impl std::error::Error for SearchError {}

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

/// 固定の文字列のパターン (改行を含まない 1 行の照合を `memmem` 等で行う)。
#[derive(Debug)]
enum Fast {
    /// 必ず一致する (空のパターン等)。
    Always,
    /// `abc`
    Anywhere(Box<memmem::Finder<'static>>),
    /// `^abc`
    Prefix(Box<[u8]>),
    /// `abc$`
    Suffix(Box<[u8]>),
    /// `^abc$`
    Whole(Box<[u8]>),
}

impl Fast {
    fn new(lit: Vec<u8>, start: bool, end: bool) -> Fast {
        match (start, end) {
            (false, false) if lit.is_empty() => Fast::Always,
            (false, false) => Fast::Anywhere(Box::new(memmem::Finder::new(&lit).into_owned())),
            (true, false) => Fast::Prefix(lit.into()),
            (false, true) => Fast::Suffix(lit.into()),
            (true, true) => Fast::Whole(lit.into()),
        }
    }

    #[inline]
    fn is_match(&self, hay: &[u8]) -> bool {
        match self {
            Fast::Always => true,
            Fast::Anywhere(finder) => finder.find(hay).is_some(),
            Fast::Prefix(lit) => hay.starts_with(lit),
            Fast::Suffix(lit) => hay.ends_with(lit),
            Fast::Whole(lit) => hay == &lit[..],
        }
    }
}

/// コンパイル済みの正規表現。
///
/// 照合の作業領域を内部に持つ (`RefCell`) ため `Sync` ではない。
#[derive(Debug)]
pub struct Regex {
    prog: Vec<Inst>,
    mode: Mode,
    /// UTF-8 の `.` が一致する ASCII の文字。
    dot: ByteSet,
    has_backref: bool,
    n_marks: usize,
    /// 後方参照されるグループのビット集合。
    referenced: u32,
    /// 一致の先頭になりうるバイト (glibc の fastmap)。
    first: ByteSet,
    /// `first` の探し方 (コンパイル時に求めておく)。
    prefilter: Prefilter,
    /// 空文字列に一致しうるか (すべての位置が候補になる)。
    can_be_empty: bool,
    /// 一致は行頭からしか始まらない (パターンが `^` や `` \` `` で始まる。1 行の照合用)。
    anchored: bool,
    /// 固定の文字列のパターン (1 行の照合用)。
    fast: Option<Fast>,
    /// 一致に必ず含まれる固定の文字列 (含まない行はすぐに不一致とする)。
    required: Option<Box<memmem::Finder<'static>>>,
    pike: RefCell<Pike>,
    /// 後方参照の照合の作業領域。
    backtrack: RefCell<Backtrack>,
    /// 遅延構築の DFA (使える場合だけ。1 行の照合用)。
    dfa: Option<RefCell<Dfa>>,
    /// 後方参照の照合で記録する状態の数の上限 (テストで小さくする。`None` は既定)。
    state_limit: Option<usize>,
}

impl Regex {
    /// `pattern` を構文 `syntax` でコンパイルする。`utf8` は LC_CTYPE が UTF-8 かどうか。
    pub fn new(pattern: &[u8], syntax: Syntax, utf8: bool) -> Result<Regex, Error> {
        let parsed = parse::parse(pattern, syntax, utf8)?;
        let mode = if !utf8 {
            Mode::Bytes
        } else if parsed.needs_chars {
            Mode::Utf8Chars
        } else {
            Mode::Utf8Bytes
        };
        let node = if mode == Mode::Utf8Chars {
            parse::to_char_mode(parsed.node)
        } else {
            parsed.node
        };
        let fast =
            parse::literal_pattern(&node).map(|(lit, start, end)| Fast::new(lit, start, end));
        let required = if fast.is_none() {
            parse::required_literal(&node).map(|r| Box::new(memmem::Finder::new(&r).into_owned()))
        } else {
            None
        };
        let program = compile::compile(&node)?;
        drop(node);
        let (first, can_be_empty) = compile::first_bytes(&program.prog);
        let n = program.prog.len();
        let anchored = matches!(
            program.prog[0],
            Inst::Look(Look::LineStart | Look::BufStart)
        );
        let mut re = Regex {
            prog: program.prog,
            mode,
            dot: parse::dot_set(syntax).ascii_only(),
            has_backref: parsed.has_backref,
            n_marks: program.n_marks,
            referenced: parsed.referenced,
            prefilter: Prefilter::new(&first),
            first,
            can_be_empty,
            anchored,
            fast,
            required,
            pike: RefCell::new(Pike::new(n)),
            backtrack: RefCell::new(Backtrack::default()),
            dfa: None,
            state_limit: None,
        };
        re.dfa = Dfa::new(&re).map(RefCell::new);
        Ok(re)
    }

    /// 改行を含まない 1 行 `line` の中に一致する部分があるか (glibc の
    /// `re_search (re, line, len, 0, len, NULL)` が -1 以外を返すか)。
    ///
    /// 行頭・行末のアンカーは `line` の先頭・末尾にだけ一致するものとして扱う
    /// (`line` に改行があると結果は正しくない)。後方参照の照合で調べる状態が多すぎる場合は
    /// [`SearchError`] (glibc の `re_search` が -2 を返す場合に当たる)。
    #[inline]
    pub fn is_match(&self, line: &[u8]) -> Result<bool, SearchError> {
        match &self.fast {
            Some(fast) => Ok(fast.is_match(line)),
            None => self.is_match_general(line),
        }
    }

    /// 固定の文字列でないパターンの [`Regex::is_match`]。
    fn is_match_general(&self, hay: &[u8]) -> Result<bool, SearchError> {
        if let Some(req) = &self.required {
            if req.find(hay).is_none() {
                return Ok(false);
            }
        }
        let mut maybe = None;
        if let Some(dfa) = &self.dfa {
            maybe = dfa.borrow_mut().search(self, hay);
        }
        let maybe = match maybe {
            Some(m) => m,
            // DFA が使えないか、状態が多すぎた
            None => self.pike.borrow_mut().search(self, hay),
        };
        // 後方参照があっても、任意のバイト列とみなした照合 (本来の一致を必ず含む) で
        // 一致しなければ一致しない
        if !self.has_backref || !maybe {
            return Ok(maybe);
        }
        let mut searcher = Searcher::new(self, hay);
        for s in 0..=hay.len() {
            if self.can_start(hay, s) && searcher.run(s, false)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `hay` (glibc の `re_search` に渡すバッファ。改行を含んでよい) の中で、開始位置を
    /// `hay.len() - 1` から 0 へ向かって探し、最初に見つかった一致 (その開始位置での最長一致)
    /// の範囲を返す (GNU tac の `re_search (re, buf, len, len - 1, -(len - 1), regs)`)。
    pub fn search_backward(&self, hay: &[u8]) -> Result<Option<(usize, usize)>, SearchError> {
        let mut searcher = self.has_backref.then(|| Searcher::new(self, hay));
        let mut s = hay.len();
        while s > 0 {
            s -= 1;
            if !self.can_be_empty {
                match self.prev_candidate(hay, s) {
                    Some(c) => s = c,
                    None => return Ok(None),
                }
            }
            if self.mode == Mode::Utf8Chars && !is_char_boundary(hay, s) {
                continue;
            }
            let Some(end) = self.pike.borrow_mut().run(self, hay, s) else {
                continue;
            };
            let end = match &mut searcher {
                // 後方参照を任意のバイト列とみなした照合 (本来の一致を必ず含む) で一致した
                // 開始位置だけを確かめる (glibc が DFA で候補を絞るのと同じ考え方)
                Some(searcher) => match searcher.run(s, true)? {
                    Some(end) => end,
                    None => continue,
                },
                None => end,
            };
            return Ok(Some((s, end)));
        }
        Ok(None)
    }

    /// 1 行の照合で、位置 `pos` から一致を始められるか (文字の途中でなく、先頭のバイトが
    /// 候補か)。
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
        let window = hay.get(pos..)?;
        let found = match self.prefilter {
            Prefilter::One(a) => memchr::memchr(a, window),
            Prefilter::Two(a, b) => memchr::memchr2(a, b, window),
            Prefilter::Three(a, b, c) => memchr::memchr3(a, b, c, window),
            Prefilter::Set => window.iter().position(|&b| self.first.contains(b)),
        };
        found.map(|k| pos + k)
    }

    /// `s` 以下で先頭のバイトが一致しうる最大の位置。
    fn prev_candidate(&self, hay: &[u8], s: usize) -> Option<usize> {
        let window = &hay[..=s];
        match self.prefilter {
            Prefilter::One(a) => memchr::memrchr(a, window),
            Prefilter::Two(a, b) => memchr::memrchr2(a, b, window),
            Prefilter::Three(a, b, c) => memchr::memrchr3(a, b, c, window),
            Prefilter::Set => window.iter().rposition(|&b| self.first.contains(b)),
        }
    }

    /// 消費する命令 `inst` が位置 `pos` で一致したときの長さ。
    #[inline]
    fn step(&self, inst: &Inst, hay: &[u8], pos: usize) -> Option<usize> {
        let b = *hay.get(pos)?;
        match inst {
            Inst::Byte(c) => (b == *c).then_some(1),
            Inst::Set(set) => set.contains(b).then_some(1),
            Inst::Any => match self.mode {
                Mode::Utf8Chars => match decode(hay, pos) {
                    Some((c, n)) if !c.is_ascii() || self.dot.contains(c as u8) => Some(n),
                    _ => None,
                },
                _ => charset::utf8_period(hay, pos, &self.dot),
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
}
