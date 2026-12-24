//! glibc の `re_compile_pattern` + `re_search` / `re_match` 互換の正規表現 (GNU の tac・csplit・
//! nl・expr・ptx が使う BRE 系の構文)。
//!
//! 構文は [`Syntax`] のフラグで切り替える (glibc の `re_syntax_options` に当たる)。
//!
//! 照合の入口は次のとおり。
//!
//! - [`Regex::is_match`]: 改行を含まない 1 行の中に一致があるか (csplit・nl)。
//! - [`Regex::search_backward`]: 後ろから探した一致の範囲 (tac)。
//! - [`Regex::match_at`] / [`Regex::captures_at`]: 位置を指定した先頭に固定の照合 (glibc の
//!   `re_match`。expr・ptx)。
//! - [`Regex::search_forward`] / [`Regex::search_forward_captures`]: 前向きの探索 (glibc の
//!   `re_search` の `range` が 0 以上の場合。ptx)。
//!
//! グループの範囲 ([`Captures`]) が要らない呼び出しは、DFA 等の速い経路で一致の範囲だけを
//! 求める。`^` `$` が改行の前後にも一致するか ([`Regex::set_newline_anchor`]) と、英字の
//! 大文字・小文字の変換 ([`Regex::new_toupper`]) は glibc の `re_pattern_buffer` の
//! `newline_anchor`・`translate` に当たる。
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
//!   直前だけアンカー。既定では `newline_anchor` が立つので改行の前後にも一致する。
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
mod captures;
mod charset;
mod compile;
mod dfa;
mod parse;
mod pike;
#[cfg(test)]
mod tests;

use backtrack::{Backtrack, Searcher};
use charset::{decode, decode_before, is_ascii_word, is_char_boundary, is_word_code, ByteSet};
use compile::{Inst, Prefilter, Program};
use dfa::Dfa;
use parse::Look;
use pike::Pike;

/// 構文 (glibc の `re_syntax_options` のうち、tac・csplit・nl の違いに関わるフラグの組)。
///
/// GNU との比較で検証しているのは [`Syntax::EMACS`] と [`Syntax::POSIX_BASIC_LENIENT`] だけなので、
/// 公開するのはこの 2 つの組に限る (個々のフラグはクレートの中だけで使う)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Syntax(u32);

impl Syntax {
    /// `RE_BK_PLUS_QM`: `\+` `\?` が演算子 (無ければ `+` `?` が演算子)。
    pub(crate) const BK_PLUS_QM: Syntax = Syntax(1);
    /// `RE_CHAR_CLASSES`: 角括弧式の中の `[:alpha:]` 等。
    pub(crate) const CHAR_CLASSES: Syntax = Syntax(1 << 1);
    /// `RE_DOT_NEWLINE`: `.` が改行に一致する。
    pub(crate) const DOT_NEWLINE: Syntax = Syntax(1 << 2);
    /// `RE_DOT_NOT_NULL`: `.` が NUL に一致しない。
    pub(crate) const DOT_NOT_NULL: Syntax = Syntax(1 << 3);
    /// `RE_INTERVALS`: 区間指定 `\{m,n\}`。
    pub(crate) const INTERVALS: Syntax = Syntax(1 << 4);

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
    pub(crate) const fn union(self, other: Syntax) -> Syntax {
        Syntax(self.0 | other.0)
    }

    /// `other` のフラグをすべて含むか。
    pub(crate) const fn contains(self, other: Syntax) -> bool {
        self.0 & other.0 == other.0
    }
}

/// パターンのエラー (glibc の `re_compile_pattern` のエラーコードと文言。表示は [`fmt::Display`])。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// `REG_BADPAT`: Invalid regular expression
    BadPat,
    /// `REG_ECOLLATE`: Invalid collation character
    Collate,
    /// `REG_ECTYPE`: Invalid character class name
    Ctype,
    /// `REG_EESCAPE`: Trailing backslash
    Escape,
    /// `REG_ESUBREG`: Invalid back reference
    Subreg,
    /// `REG_EBRACK`: Unmatched [, [^, [:, [., or [=
    Brack,
    /// `REG_EPAREN`: Unmatched ( or \(
    Paren,
    /// `REG_EBRACE`: Unmatched \{
    Brace,
    /// `REG_BADBR`: Invalid content of \{\}
    BadBr,
    /// `REG_ERANGE`: Invalid range end
    Range,
    /// `REG_ESIZE`: Regular expression too big
    Size,
    /// `REG_ERPAREN`: Unmatched ) or \)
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

/// 構文解析・コンパイルの再帰を深くしうる字句 (`\(` と後置演算子) の数がこれ以下のパターンは、
/// 呼び出したスレッドで構文解析・コンパイルする (1 MiB のスタック (Windows の既定) に十分
/// 収まる。字句 1 つあたりのスタックは、リリースビルドで最大 840 バイト程度、デバッグビルドで
/// 最大 3.8 KiB 程度)。
const INLINE_DEPTH_TOKENS: usize = if cfg!(debug_assertions) { 100 } else { 400 };

/// それより多いパターンの構文解析・コンパイルに使うスタックの大きさ: 基本の大きさ + 字句
/// 1 つあたりの大きさ (計測した最悪の場合の 2 倍以上)。字句の数は [`parse::MAX_DEPTH`] で
/// 頭打ちにする (それより深い構文木はエラーになる)。
const STACK_BASE: usize = 1 << 20;
const STACK_PER_TOKEN: usize = if cfg!(debug_assertions) { 8192 } else { 2048 };

/// 構文解析・コンパイルの再帰を深くしうる字句の数の見積もり (多めに数える)。
fn depth_tokens(pattern: &[u8]) -> usize {
    let mut n = 0;
    let mut i = 0;
    while i < pattern.len() {
        match pattern[i] {
            b'*' | b'+' | b'?' => n += 1,
            b'\\' => {
                if matches!(pattern.get(i + 1), Some(b'(' | b'{' | b'+' | b'?')) {
                    n += 1;
                }
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    n
}

/// 前向きの探索で DFA が読んでよいバイト数 (探索した範囲の 1 バイトあたりの数と、基本の数)。
/// 超えたら (一致しない開始位置ごとに遠くまで読んでいる)、すべての開始位置を同時に進める
/// Pike VM に任せる (2 乗の時間にならないようにする)。
const DFA_READ_PER_BYTE: usize = 8;
const DFA_READ_BASE: usize = 4096;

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

/// 一致全体とグループの範囲 (glibc の `struct re_registers`)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Captures {
    /// 0 番は一致全体、1 番以降は各グループ (一致に加わらなかったものは `None`)。
    spans: Vec<Option<(usize, usize)>>,
}

impl Captures {
    /// 一致全体の範囲 `(開始, 終了)`。
    pub fn whole(&self) -> (usize, usize) {
        self.spans[0].unwrap_or_default()
    }

    /// `i` 番のグループ (0 は一致全体) の範囲 `(開始, 終了)`。グループが一致に加わらなかった
    /// 場合 (glibc で開始か終了が -1) と、`i` がグループの数より大きい場合は `None`。
    pub fn get(&self, i: usize) -> Option<(usize, usize)> {
        self.spans.get(i).copied().flatten()
    }

    /// グループの数 (一致全体を除く。[`Regex::group_count`] と同じ)。
    pub fn group_count(&self) -> usize {
        self.spans.len() - 1
    }
}

/// コンパイル済みの正規表現。
///
/// 照合の作業領域を内部に持つ (`RefCell`) ため `Sync` ではない。
#[derive(Debug)]
pub struct Regex {
    prog: Vec<Inst>,
    /// `Inst::Set` の集合。
    sets: Box<[ByteSet]>,
    mode: Mode,
    /// UTF-8 の `.` が一致する ASCII の文字。
    dot: ByteSet,
    has_backref: bool,
    n_marks: usize,
    /// グループの数 (glibc の `re_nsub`)。
    n_groups: usize,
    /// 省略できる繰り返しの本体そのものであるグループを閉じる `Save` の位置 (昇順)。
    opt_closes: Box<[usize]>,
    /// グループの範囲を求めるときに使う、区間指定を glibc と同じ形に展開した命令列 (形が
    /// `prog` と異なる場合だけ)。
    cap_program: Option<Box<Program>>,
    /// `^` `$` が改行の後・前にも一致するか (glibc の `newline_anchor`)。
    newline_anchor: bool,
    /// 英字の大文字・小文字を区別しない後方参照 ([`Regex::new_toupper`])。
    fold: bool,
    /// 後方参照されるグループのビット集合。
    referenced: u32,
    /// 一致の先頭になりうるバイト (glibc の fastmap)。
    first: ByteSet,
    /// `first` の探し方 (コンパイル時に求めておく)。
    prefilter: Prefilter,
    /// 空文字列に一致しうるか (すべての位置が候補になる)。
    can_be_empty: bool,
    /// 一致の最短の長さ (バイト)。
    min_len: usize,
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
    /// 先頭に固定した最長一致の遅延構築の DFA (使える場合だけ。前向きの照合と、後ろからの探索で
    /// 開始位置ごとに照合するときに使う)。
    anchored_dfa: Option<RefCell<Dfa>>,
    /// `^` か `$` を含むか (`newline_anchor` が立っていると `anchored_dfa` を使えない)。
    has_line_look: bool,
    /// 後方参照の照合で記録する状態の数の上限 (テストで小さくする。`None` は既定)。
    state_limit: Option<usize>,
}

impl Regex {
    /// `pattern` を構文 `syntax` でコンパイルする。`utf8` は LC_CTYPE が UTF-8 かどうか。
    ///
    /// 構文解析とコンパイルは構文木を再帰でたどるため、グループや後置演算子の多いパターン
    /// (深い入れ子がありうる) は、その数に応じた大きさのスタックを持つスレッドで行う (GNU と
    /// 同じく 1 万段を超えるグループの入れ子も受け付けるため。普通のパターンでは費用はかからない)。
    /// 字句の少ないパターンは呼び出したスレッドで処理するので、呼び出したスレッドには 1 MiB 程度の
    /// スタックの空きが要る。
    pub fn new(pattern: &[u8], syntax: Syntax, utf8: bool) -> Result<Regex, Error> {
        Self::with_fold(pattern, syntax, utf8, false)
    }

    /// [`Regex::new`] と同じだが、glibc の `re_pattern_buffer` の `translate` に `toupper` の表
    /// (ASCII の英小文字を大文字にする) を与えてコンパイルした場合と同じ照合をする (GNU ptx の
    /// `-f`)。
    ///
    /// glibc と同じく、パターンのエスケープしない文字と角括弧式の要素 (`[:lower:]` 等の文字
    /// クラスの名前を除く) を大文字にし、照合する対象の文字も大文字にしてから比べる (後方参照も
    /// 大文字にして比べる)。そのため `a` と `[a-z]` は英字の大文字・小文字の両方に一致し、
    /// エスケープした英小文字 (EMACS 構文の `\a` 等) はどの文字にも一致しない。非 ASCII の文字は
    /// 変えない。
    pub fn new_toupper(pattern: &[u8], syntax: Syntax, utf8: bool) -> Result<Regex, Error> {
        Self::with_fold(pattern, syntax, utf8, true)
    }

    /// [`Regex::new`] と [`Regex::new_toupper`] の本体。
    fn with_fold(pattern: &[u8], syntax: Syntax, utf8: bool, fold: bool) -> Result<Regex, Error> {
        let tokens = depth_tokens(pattern);
        if tokens <= INLINE_DEPTH_TOKENS {
            return Self::build(pattern, syntax, utf8, fold);
        }
        let stack = STACK_BASE + tokens.min(parse::MAX_DEPTH) * STACK_PER_TOKEN;
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(stack)
                .spawn_scoped(scope, || Self::build(pattern, syntax, utf8, fold))
                // スタックを確保できなければ、大きすぎるパターンとして扱う
                .map_or(Err(Error::Size), |handle| {
                    handle
                        .join()
                        .unwrap_or_else(|e| std::panic::resume_unwind(e))
                })
        })
    }

    /// [`Regex::new`] の本体。
    fn build(pattern: &[u8], syntax: Syntax, utf8: bool, fold: bool) -> Result<Regex, Error> {
        let mut parsed = parse::parse(pattern, syntax, utf8, fold)?;
        if fold {
            parsed.node = parse::fold_upper(parsed.node);
        }
        let mode = if !utf8 {
            Mode::Bytes
        } else if parsed.needs_chars || fold {
            // glibc は `translate` があるとバイト単位の方式 (`optimize_utf8`) を使わない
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
        let min_len = parse::min_len(&node);
        let program = compile::compile(&node, false)?;
        let cap_program = if parsed.n_groups > 0 && parse::needs_glibc_shape(&node) {
            Some(Box::new(compile::compile(&node, true)?))
        } else {
            None
        };
        drop(node);
        let (first, can_be_empty) = compile::first_bytes(&program.prog, &program.sets);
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
            n_groups: parsed.n_groups,
            opt_closes: program.opt_closes.into_boxed_slice(),
            cap_program,
            newline_anchor: true,
            fold,
            sets: program.sets.into_boxed_slice(),
            referenced: parsed.referenced,
            prefilter: Prefilter::new(&first),
            first,
            can_be_empty,
            min_len,
            anchored,
            fast,
            required,
            pike: RefCell::new(Pike::new(n, mode == Mode::Bytes)),
            backtrack: RefCell::new(Backtrack::default()),
            dfa: None,
            anchored_dfa: None,
            has_line_look: false,
            state_limit: None,
        };
        re.has_line_look = re
            .prog
            .iter()
            .any(|i| matches!(i, Inst::Look(Look::LineStart | Look::LineEnd)));
        re.dfa = Dfa::new(&re).map(RefCell::new);
        re.anchored_dfa = Dfa::new_anchored(&re).map(RefCell::new);
        Ok(re)
    }

    /// 改行を含まない 1 行 `line` の中に一致する部分があるか (glibc の
    /// `re_search (re, line, len, 0, len, NULL)` が -1 以外を返すか)。
    ///
    /// 行頭・行末のアンカーは `line` の先頭・末尾にだけ一致するものとして扱う。`line` は改行を
    /// 含んではならない (含むと結果は正しくない。デバッグビルドでは検査する)。改行を含む
    /// バッファには [`Regex::search_backward`] を使う。後方参照の照合で調べる状態が多すぎる場合は
    /// [`SearchError`] (glibc の `re_search` が -2 を返す場合に当たる)。
    #[inline]
    pub fn is_match(&self, line: &[u8]) -> Result<bool, SearchError> {
        debug_assert!(
            memchr::memchr(b'\n', line).is_none(),
            "Regex::is_match: line contains a newline"
        );
        match &self.fast {
            Some(fast) => Ok(fast.is_match(line)),
            None => self.is_match_general(line),
        }
    }

    /// 固定の文字列でないパターンの [`Regex::is_match`]。
    fn is_match_general(&self, hay: &[u8]) -> Result<bool, SearchError> {
        if hay.len() < self.min_len {
            return Ok(false);
        }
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
        if hay.len() < self.min_len {
            return Ok(None);
        }
        // 文字単位の方式では文字の途中から始めないので、一般の経路に任せる
        if self.mode != Mode::Utf8Chars {
            if let Some(Fast::Anywhere(finder)) = &self.fast {
                let lit = finder.needle();
                return Ok(memmem::rfind(hay, lit).map(|s| (s, s + lit.len())));
            }
        }
        let mut s = hay.len();
        if let Some(req) = &self.required {
            // 一致は必ずこの文字列を含むので、最後に現れる位置より後ろからは始まらない (後ろの
            // 開始位置ごとに末尾まで照合して、長さの 2 乗の時間がかかるのを避ける)
            match memmem::rfind(hay, req.needle()) {
                Some(p) => s = s.min(p + 1),
                None => return Ok(None),
            }
        }
        let mut searcher = self.has_backref.then(|| Searcher::new(self, hay));
        let mut dfa = self.forward_dfa().map(RefCell::borrow_mut);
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
            let found = match &mut dfa {
                Some(d) => match d.longest(self, hay, s).0 {
                    Some(found) => found,
                    None => {
                        // 状態が多すぎるので、以降は Pike VM に任せる
                        dfa = None;
                        self.pike.borrow_mut().run(self, hay, s)
                    }
                },
                None => self.pike.borrow_mut().run(self, hay, s),
            };
            let Some(end) = found else {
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

    /// グループ (`\(...\)`) の数 (glibc の `re_nsub`)。
    pub fn group_count(&self) -> usize {
        self.n_groups
    }

    /// `^` `$` が改行の後・前にも一致するかを設定する (glibc の `re_pattern_buffer` の
    /// `newline_anchor`。`re_compile_pattern` と同じく既定は真)。
    ///
    /// GNU expr は `re_compile_pattern` の後で偽にする (`^` `$` は対象の先頭・末尾にだけ一致する)。
    /// [`Regex::match_at`]・[`Regex::search_forward`] 等と [`Regex::search_backward`] はこの設定に
    /// 従う。[`Regex::is_match`] は改行を含まない 1 行を照合するので、この設定によらない。
    pub fn set_newline_anchor(&mut self, newline_anchor: bool) {
        self.newline_anchor = newline_anchor;
    }

    /// `hay` の位置 `start` から始まる一致 (先頭を `start` に固定した照合) の最長の終端
    /// (glibc の `re_match (re, hay, hay.len(), start, NULL)` が一致の長さ `end - start` を
    /// 返す場合の `end`)。
    ///
    /// `hay` は改行を含んでよい (`^` `$` の扱いは [`Regex::set_newline_anchor`] の設定による。
    /// `start` より前の文字も `^` や `\b` 等の判定に使う)。`start` が `hay.len()` より大きいか、
    /// UTF-8 の文字単位の方式で文字の途中なら一致しない。後方参照の照合で調べる状態が
    /// 多すぎる場合は [`SearchError`] (glibc が -2 を返す場合に当たる)。
    /// グループの範囲が要る場合は [`Regex::captures_at`] を使う。
    pub fn match_at(&self, hay: &[u8], start: usize) -> Result<Option<usize>, SearchError> {
        if start > hay.len() || hay.len() - start < self.min_len {
            return Ok(None);
        }
        if self.mode == Mode::Utf8Chars && !is_char_boundary(hay, start) {
            return Ok(None);
        }
        // 文字単位の方式 (`new_toupper` の UTF-8) では、固定の文字列も文字の境界で照合するので
        // 一般の経路に任せる
        let fast = self.fast.as_ref().filter(|_| self.mode != Mode::Utf8Chars);
        match fast {
            Some(Fast::Always) => return Ok(Some(start)),
            Some(Fast::Anywhere(finder)) => {
                let lit = finder.needle();
                return Ok(hay[start..].starts_with(lit).then(|| start + lit.len()));
            }
            _ => {}
        }
        if let Some(dfa) = self.forward_dfa() {
            if let (Some(end), _) = dfa.borrow_mut().longest(self, hay, start) {
                return Ok(end);
            }
        }
        let end = self.pike.borrow_mut().run(self, hay, start);
        if !self.has_backref || end.is_none() {
            return Ok(end);
        }
        // 後方参照を任意のバイト列とみなした照合で一致した場合だけ確かめる
        Searcher::new(self, hay).run(start, true)
    }

    /// [`Regex::match_at`] と同じ照合で、一致全体とグループの範囲を返す (glibc の
    /// `re_match (re, hay, hay.len(), start, &regs)`)。
    ///
    /// グループの範囲は glibc と同じ規則で決める (一致の終端に届く経路のうち、選択の左側・
    /// 繰り返しの本体に入る方を優先して最初に見つかるもの。繰り返したグループは最後の反復の
    /// 値)。glibc の癖も再現する: 空の分岐 (`\(\|a\)`) は後に試す、`\{m,n\}` は
    /// `((<re>?<re>)?<re>)?` の形に展開する、最後に文字を読んだ後に位置の条件 (`^` `\b` 等) を
    /// 通らない経路を優先する、省略できる繰り返しの本体そのものであるグループが空の反復で
    /// 閉じたら前の反復の値に戻す (`opt_subexp`)。
    ///
    /// glibc と異なる場合がある (glibc の誤りとみられる動作を再現していない) のは次のとき。
    /// 一致の有無・長さが異なることもある ([`Regex::match_at`] 等でも同じ)。
    ///
    /// - 位置の条件 (`^` `\`` `\b` 等) を含むグループを `\{m,n\}` や `\+` で繰り返す場合。glibc は
    ///   複製した位置の条件を正しく判定しないことがある (`\(\`b\)\{0,2\}` が `bbbb` の先頭で
    ///   一致しない、`\(.\b\B\)\{0,2\}[^a]` が長さ 2 で一致する等)。
    /// - 後方参照を含む場合。glibc は空になりうるグループを `\{0,n\}` 等で繰り返したものへの
    ///   後方参照で一致を見落とし (`\(\)\{0,2\}\1` が `A` に一致しない等)、繰り返しを重ねたものの後の
    ///   グループを後方参照すると、一致してもグループの範囲を未設定のままにすることがあり
    ///   (`a**\(a\)\1b` を `aab` に照合したときのグループ 1)、繰り返したグループへの
    ///   後方参照でグループの値が異なることがある (`\(a*\)*\1` を `aaaa` に照合すると glibc は
    ///   グループ 1 を 0〜2、本実装は 2〜3 とする)。
    /// - 空になりうるグループに繰り返しを重ねたもの (`\([é]?\)+*\B` 等) のごく一部。
    ///
    /// 調べる状態が多すぎる場合は [`SearchError`]。後方参照の無いパターンでは、一致の終端に
    /// 届くかを位置ごとに先に求めて状態を記録せずに探すので、その位置ごとの表と調べ残した経路の
    /// スタックを合わせた作業領域が 256 MiB を超えた場合だけ起きる (スタックは、選択や繰り返しの
    /// 両方の枝が一致に届く分岐ごとに経路を 1 つ積むので、そのような分岐の多い長い一致で大きく
    /// なる)。
    pub fn captures_at(&self, hay: &[u8], start: usize) -> Result<Option<Captures>, SearchError> {
        match self.match_at(hay, start)? {
            Some(end) => self.captures(hay, start, end).map(Some),
            None => Ok(None),
        }
    }

    /// `hay` の中で、開始位置を `start` から `start + range` (`hay.len()` で頭打ち) へ向かって
    /// 探し、最初に見つかった一致 (その開始位置での最長一致) の範囲を返す (glibc の
    /// `re_search (re, hay, hay.len(), start, range, NULL)`。`range` は 0 以上の場合だけ)。
    ///
    /// `hay` の扱いは [`Regex::match_at`] と同じ。UTF-8 の文字単位の方式では、文字の途中の
    /// 位置からは始めない。グループの範囲が要る場合は [`Regex::search_forward_captures`] を使う。
    pub fn search_forward(
        &self,
        hay: &[u8],
        start: usize,
        range: usize,
    ) -> Result<Option<(usize, usize)>, SearchError> {
        if start > hay.len() || hay.len() - start < self.min_len {
            return Ok(None);
        }
        let last = start.saturating_add(range).min(hay.len());
        let rest = &hay[start..];
        if let Some(req) = &self.required {
            if req.find(rest).is_none() {
                return Ok(None);
            }
        }
        // 文字単位の方式では文字の途中から始めないので、一般の経路に任せる
        let fast = self.fast.as_ref().filter(|_| self.mode != Mode::Utf8Chars);
        match fast {
            Some(Fast::Always) => return Ok(Some((start, start))),
            Some(Fast::Anywhere(finder)) => {
                // 一致は開始位置の範囲で始まるものだけなので、その範囲だけを探す
                let len = finder.needle().len();
                let window = &hay[start..last.saturating_add(len).min(hay.len())];
                return Ok(finder.find(window).map(|p| (start + p, start + p + len)));
            }
            _ => {}
        }
        let mut from = start;
        if let Some(dfa) = self.forward_dfa() {
            // 候補の開始位置ごとに DFA で最長一致を調べる。読んだバイト数が多すぎる
            // (一致しない開始位置ごとに遠くまで読む) か、状態が多すぎる場合は Pike VM に任せる
            let mut dfa = dfa.borrow_mut();
            let mut read = 0usize;
            let Some(mut s) = self.forward_candidate(hay, start, last) else {
                return Ok(None);
            };
            loop {
                let (found, n) = dfa.longest(self, hay, s);
                match found {
                    Some(Some(end)) => return Ok(Some((s, end))),
                    Some(None) => {}
                    None => break,
                }
                read += n;
                if s >= last {
                    return Ok(None);
                }
                s += 1;
                if read
                    > DFA_READ_PER_BYTE
                        .saturating_mul(s - start)
                        .saturating_add(DFA_READ_BASE)
                {
                    break;
                }
                match self.forward_candidate(hay, s, last) {
                    Some(next) => s = next,
                    None => return Ok(None),
                }
            }
            from = s;
        }
        // 開始位置をすべて同時に進めて、最も左の一致を探す
        let Some((first, end)) = self.pike.borrow_mut().leftmost(self, hay, from, last) else {
            return Ok(None);
        };
        if !self.has_backref {
            return Ok(Some((first, end)));
        }
        // 後方参照があれば、近似で一致した最も左の位置から順に確かめる
        let mut searcher = Searcher::new(self, hay);
        let mut s = first;
        loop {
            if self.pike.borrow_mut().run(self, hay, s).is_some() {
                if let Some(end) = searcher.run(s, true)? {
                    return Ok(Some((s, end)));
                }
            }
            if s >= last {
                return Ok(None);
            }
            match self.forward_candidate(hay, s + 1, last) {
                Some(next) => s = next,
                None => return Ok(None),
            }
        }
    }

    /// [`Regex::search_forward`] と同じ探索で、一致全体とグループの範囲を返す (glibc の
    /// `re_search (re, hay, hay.len(), start, range, &regs)`)。グループの範囲の規則は
    /// [`Regex::captures_at`] と同じ。
    pub fn search_forward_captures(
        &self,
        hay: &[u8],
        start: usize,
        range: usize,
    ) -> Result<Option<Captures>, SearchError> {
        match self.search_forward(hay, start, range)? {
            Some((s, e)) => self.captures(hay, s, e).map(Some),
            None => Ok(None),
        }
    }

    /// 範囲 `s..e` に一致することが分かっているときの、一致全体とグループの範囲。
    fn captures(&self, hay: &[u8], s: usize, e: usize) -> Result<Captures, SearchError> {
        let mut spans = Vec::with_capacity(self.n_groups + 1);
        spans.push(Some((s, e)));
        if self.n_groups == 0 {
            return Ok(Captures { spans });
        }
        match captures::find(self, hay, s, e)? {
            Some(caps) => spans.extend(caps.into_iter().map(|(a, b)| {
                (a != captures::UNSET && b != captures::UNSET).then_some((a as usize, b as usize))
            })),
            // 一致の範囲は求めてあるので、ここには来ない
            None => spans.resize(self.n_groups + 1, None),
        }
        Ok(Captures { spans })
    }

    /// 先頭に固定した最長一致の DFA (今の `newline_anchor` の設定で使える場合)。
    fn forward_dfa(&self) -> Option<&RefCell<Dfa>> {
        if self.newline_anchor && self.has_line_look {
            return None;
        }
        self.anchored_dfa.as_ref()
    }

    /// 前向きの探索で、位置 `pos` から一致を始められるか (行頭のアンカー・先頭のバイト・
    /// 文字の途中でないか)。
    fn can_start_forward(&self, hay: &[u8], pos: usize) -> bool {
        self.forward_candidate(hay, pos, pos) == Some(pos)
    }

    /// 前向きの探索で、`pos` 以上 `last` 以下の、一致を始められる最初の位置。
    fn forward_candidate(&self, hay: &[u8], mut pos: usize, last: usize) -> Option<usize> {
        loop {
            if pos > last || pos > hay.len() {
                return None;
            }
            match self.prog[0] {
                Inst::Look(Look::BufStart) if pos > 0 => return None,
                Inst::Look(Look::LineStart) if pos > 0 && hay[pos - 1] != b'\n' => {
                    if !self.newline_anchor {
                        return None;
                    }
                    pos += memchr::memchr(b'\n', &hay[pos..])? + 1;
                    continue;
                }
                _ => {}
            }
            if !self.can_be_empty {
                if pos >= hay.len() {
                    return None;
                }
                if !self.first.contains(hay[pos]) {
                    pos = self.next_candidate(hay, pos)?;
                    continue;
                }
            }
            if self.mode == Mode::Utf8Chars && !is_char_boundary(hay, pos) {
                pos += 1;
                continue;
            }
            return Some(pos);
        }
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

    /// 後方参照: `hay[a..b]` と同じ文字列が位置 `pos` から始まるか ([`Regex::new_toupper`] なら
    /// 英字の大文字・小文字を区別しない)。
    #[inline]
    fn backref_matches(&self, hay: &[u8], a: usize, b: usize, pos: usize) -> bool {
        let Some(at) = hay.get(pos..pos + (b - a)) else {
            return false;
        };
        if self.fold {
            hay[a..b].eq_ignore_ascii_case(at)
        } else {
            hay[a..b] == *at
        }
    }

    /// 消費する命令 `inst` が位置 `pos` で一致したときの長さ。
    #[inline]
    fn step(&self, inst: &Inst, hay: &[u8], pos: usize) -> Option<usize> {
        let b = *hay.get(pos)?;
        match inst {
            Inst::Byte(c) => (b == *c).then_some(1),
            Inst::Set(i) => self.sets[*i as usize].contains(b).then_some(1),
            Inst::Any => match self.mode {
                Mode::Utf8Chars => match decode(hay, pos) {
                    Some((c, n)) if c >= 0x80 || self.dot.contains(c as u8) => Some(n),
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
            Look::LineStart => pos == 0 || (self.newline_anchor && hay[pos - 1] == b'\n'),
            Look::LineEnd => pos == hay.len() || (self.newline_anchor && hay[pos] == b'\n'),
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
                is_word_code(decode(hay, pos).map_or(u32::from(hay[pos]), |(c, _)| c))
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
                is_word_code(decode_before(hay, pos).unwrap_or(u32::from(hay[pos - 1])))
            }
            _ => is_ascii_word(hay[pos - 1]),
        }
    }
}
