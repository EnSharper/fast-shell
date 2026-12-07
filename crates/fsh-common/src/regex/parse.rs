//! パターンの構文解析 (glibc の `parse_reg_exp` 等)。

use super::charset::{decode, ByteSet, Class, Pred};
use super::{Error, Syntax};

/// 位置の条件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Look {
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

impl Look {
    /// 前後の文字 (単語の構成文字か) によって決まる条件か。
    pub(super) fn is_word(self) -> bool {
        matches!(
            self,
            Look::WordBoundary | Look::NotWordBoundary | Look::WordStart | Look::WordEnd
        )
    }
}

/// 構文木。
#[derive(Clone, Debug)]
pub(super) enum Node {
    Empty,
    Byte(u8),
    /// バイトの集合 (C ロケールの角括弧式・`.`・`\w` 等、または UTF-8 のバイト単位の方式の
    /// ASCII だけの角括弧式)。
    Set(ByteSet),
    /// UTF-8 の `.`。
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

/// 後方参照の対象にできるグループの数 (`\1`〜`\9`)。
pub(super) const MAX_REF_GROUPS: usize = 9;

/// glibc の `RE_DUP_MAX`。
const RE_DUP_MAX: i64 = 0x7fff;

/// グループの入れ子の上限 (構文解析の再帰の深さ)。GNU は 1 万数千段まで受け付け、2 万段では
/// スタックがあふれて異常終了する。
pub(super) const MAX_NEST: usize = 20_000;

/// 構文木の深さ (グループの段数と、まとめられない繰り返しを重ねた数を含む) の上限
/// (コンパイル・破棄の再帰の深さ)。
pub(super) const MAX_DEPTH: usize = 60_000;

/// 構文解析の結果。
pub(super) struct Parsed {
    pub(super) node: Node,
    /// UTF-8 で文字単位の方式が必要か。
    pub(super) needs_chars: bool,
    pub(super) has_backref: bool,
    /// 後方参照されるグループのビット集合。
    pub(super) referenced: u32,
    /// グループの数 (glibc の `re_nsub`)。
    pub(super) n_groups: usize,
}

/// `pattern` を構文解析する。
///
/// `fold` なら glibc の `translate` に `toupper` の表を与えた場合と同じく、エスケープしない文字と
/// 角括弧式の要素 (文字クラスの名前を除く) を ASCII の大文字にし、照合する対象の文字も大文字に
/// してから比べるものとして構文木を作る ([`fold_upper`])。
pub(super) fn parse(
    pattern: &[u8],
    syntax: Syntax,
    utf8: bool,
    fold: bool,
) -> Result<Parsed, Error> {
    let mut p = Parser {
        fold,
        pat: pattern,
        pos: 0,
        syntax,
        utf8,
        n_groups: 0,
        completed: 0,
        needs_chars: false,
        has_backref: false,
        referenced: 0,
        max_depth: MAX_DEPTH,
    };
    let node = p.parse_reg_exp(0, true)?;
    // 最上位の `\)` は parse_expression でエラーになるので、末尾まで読んでいる
    debug_assert_eq!(p.pos, pattern.len());
    Ok(Parsed {
        node,
        needs_chars: p.needs_chars,
        has_backref: p.has_backref,
        referenced: p.referenced,
        n_groups: p.n_groups,
    })
}

/// `.` が一致する 1 バイトの文字 (`RE_DOT_NEWLINE` が無ければ改行を、`RE_DOT_NOT_NULL` が
/// あれば NUL を除く)。
pub(super) fn dot_set(syntax: Syntax) -> ByteSet {
    let mut set = ByteSet::all();
    set.negate();
    for b in 0..=255u8 {
        let excluded = (b == b'\n' && !syntax.contains(Syntax::DOT_NEWLINE))
            || (b == 0 && syntax.contains(Syntax::DOT_NOT_NULL));
        if !excluded {
            set.insert(b);
        }
    }
    set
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
    Plus,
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

struct Parser<'a> {
    /// 大文字に変換する (glibc の `translate` が `toupper`)。
    fold: bool,
    pat: &'a [u8],
    pos: usize,
    syntax: Syntax,
    utf8: bool,
    n_groups: usize,
    /// 閉じたグループのビット集合 (後方参照の検査用)。
    completed: u32,
    needs_chars: bool,
    has_backref: bool,
    referenced: u32,
    max_depth: usize,
}

impl Parser<'_> {
    /// 位置 `self.pos` の字句と長さ。`caret_anchors` は `^` を常にアンカーとみなす位置か
    /// (`\(` と `\|` の直後。glibc の `RE_CARET_ANCHORS_HERE`)。
    fn peek(&self, caret_anchors: bool) -> (Token, usize) {
        let pos = self.pos;
        let Some(&c) = self.pat.get(pos) else {
            return (Token::End, 0);
        };
        let bk_plus_qm = self.syntax.contains(Syntax::BK_PLUS_QM);
        let intervals = self.syntax.contains(Syntax::INTERVALS);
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
                b'+' if bk_plus_qm => Token::Plus,
                b'?' if bk_plus_qm => Token::Quest,
                b'{' if intervals => Token::OpenDup,
                b'}' if intervals => Token::CloseDup,
                _ => Token::Char(c2),
            };
            return (t, 2);
        }
        let t = match c {
            b'*' => Token::Star,
            b'+' if !bk_plus_qm => Token::Plus,
            b'?' if !bk_plus_qm => Token::Quest,
            b'.' => Token::Period,
            b'[' => Token::OpenBracket,
            b'^' if pos == 0 || caret_anchors => Token::Anchor(Look::LineStart),
            b'$' if self.dollar_is_anchor(pos) => Token::Anchor(Look::LineEnd),
            _ => Token::Char(self.translate(c)),
        };
        (t, 1)
    }

    /// パターンの文字の変換 (glibc の `translate`)。
    fn translate(&self, c: u8) -> u8 {
        if self.fold {
            c.to_ascii_uppercase()
        } else {
            c
        }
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
            // 式の先頭の繰り返し演算子はリテラル (RE_CONTEXT_INDEP_OPS と
            // RE_CONTEXT_INVALID_DUP が無い)
            Token::Star => Node::Byte(b'*'),
            Token::Plus => Node::Byte(b'+'),
            Token::Quest => Node::Byte(b'?'),
            Token::OpenDup => Node::Byte(b'{'),
            Token::CloseDup => Node::Byte(b'}'),
            Token::Period => {
                if self.utf8 {
                    Node::Any
                } else {
                    Node::Set(dot_set(self.syntax))
                }
            }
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
                if look.is_word() {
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
        // 本体がグループを含むか (必要になったときに求める)
        let mut has_group = None;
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
            let has_group = *has_group.get_or_insert_with(|| contains_group(&node));
            node = match merge_repeat(node, min, max, has_group) {
                Ok(merged) => merged,
                Err(node) => {
                    let d = depth.get_or_insert_with(|| node_depth(&node));
                    *d += 1;
                    if *d > self.max_depth {
                        return Err(Error::Size);
                    }
                    repeat(node, min, max)
                }
            };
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
            // glibc の token->opr.c (エスケープなら `\` の次の文字。`\,` でも止まる)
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
            // 再帰が深くなりすぎないようにする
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
        // glibc の `build_charclass_op` と同じく、変換した文字の集合を作ってから否定する
        let top = if self.utf8 { 0x80 } else { 0x100 };
        let mut set = ByteSet::default();
        for b in 0..top {
            if pred.matches_byte(b as u8) {
                set.insert(self.translate(b as u8));
            }
        }
        if negate {
            set.negate();
        }
        if !self.utf8 {
            return Node::Set(set);
        }
        self.needs_chars = true;
        Node::Class(Box::new(Class {
            ascii: set.ascii_only(),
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
                    // C.UTF-8 (照合規則が無い) では多バイト文字を範囲の端にできない
                    // (不正なバイトの 1 バイトの要素は端にでき、その値の文字とみなす)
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
                                bytes.insert(self.translate(b as u8));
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
            let mut ascii = bytes;
            ascii.negate();
            bytes = ascii.ascii_only();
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
            let classes = self.syntax.contains(Syntax::CHAR_CLASSES);
            match self.pat.get(self.pos + 1) {
                Some(&delim @ (b'.' | b'=')) => return self.bracket_name(delim),
                Some(&delim @ b':') if classes => return self.bracket_name(delim),
                _ => {}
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
        Ok(Elem::Byte(self.translate(c)))
    }

    /// `[.x.]` `[=x=]` `[:name:]` (`self.pos` は `[` の位置)。
    fn bracket_name(&mut self, delim: u8) -> Result<Elem, Error> {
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
                .ok_or(Error::Ctype);
        }
        if name.len() != 1 {
            return Err(Error::Collate);
        }
        Ok(if delim == b'.' {
            Elem::Byte(self.translate(name[0]))
        } else {
            Elem::Equiv(self.translate(name[0]))
        })
    }
}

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

/// 上限の無い繰り返しに重ねた繰り返しを、意味を変えずに 1 つにまとめる (`a**` は `a*`、
/// `a\+*` は `a*`、`a*\{2\}` は `a*`、`a\+\{3\}` は `a\{3,\}`、`a\?*` は `a*`)。
///
/// 重ねた繰り返しの数だけ構文木が深くならないようにする (GNU は `a` の後ろに `*` が数千個
/// 続くパターンも受け付ける)。本体にグループがあると、空の反復でのグループの値が変わりうる
/// ので、まとめない (`has_group` は本体がグループを含むか)。まとめられなければ `Err(node)` を返す。
fn merge_repeat(node: Node, min: u32, max: Option<u32>, has_group: bool) -> Result<Node, Node> {
    if has_group || max == Some(0) {
        return Err(node);
    }
    let Node::Repeat(inner, a, b) = node else {
        return Err(node);
    };
    // (x{a,}){min,max} は、a が 0 か 1 なら x{a*min,} (max >= 1 なので上限は無いまま)。
    // (x?){min,} は x*。
    let merged_min = match (a, b) {
        (0 | 1, None) => a * min,
        (0, Some(1)) if max.is_none() => 0,
        _ => return Err(Node::Repeat(inner, a, b)),
    };
    Ok(Node::Repeat(inner, merged_min, None))
}

/// `node` がグループを含むか (再帰を使わずに調べる)。
fn contains_group(node: &Node) -> bool {
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        match n {
            Node::Group(..) => return true,
            Node::Repeat(inner, _, _) => stack.push(inner),
            Node::Concat(v) | Node::Alt(v) => stack.extend(v.iter()),
            _ => {}
        }
    }
    false
}

/// グループの範囲を求めるときに、glibc と同じ形に展開した命令列 ([`super::compile::compile`] の
/// `glibc_shape`) が要るか (2 回以上省略できる区間指定の本体がグループを含む場合。それ以外では
/// 展開の形によってグループの範囲は変わらない)。
pub(super) fn needs_glibc_shape(node: &Node) -> bool {
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        match n {
            Node::Repeat(inner, min, Some(max)) if max - min >= 2 && contains_group(inner) => {
                return true;
            }
            Node::Group(inner, _) | Node::Repeat(inner, _, _) => stack.push(inner),
            Node::Concat(v) | Node::Alt(v) => stack.extend(v.iter()),
            _ => {}
        }
    }
    false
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

/// 文字単位の方式に合わせて、バイト集合を文字の集合に直す
/// (ASCII だけの角括弧式も文字単位の方式では不正なバイトに一致しない)。
pub(super) fn to_char_mode(node: Node) -> Node {
    match node {
        Node::Set(set) => Node::Class(Box::new(Class {
            ascii: set.ascii_only(),
            ..Class::default()
        })),
        Node::Group(n, i) => Node::Group(Box::new(to_char_mode(*n)), i),
        Node::Concat(v) => Node::Concat(v.into_iter().map(to_char_mode).collect()),
        Node::Alt(v) => Node::Alt(v.into_iter().map(to_char_mode).collect()),
        Node::Repeat(n, min, max) => Node::Repeat(Box::new(to_char_mode(*n)), min, max),
        other => other,
    }
}

/// 照合する対象の文字を ASCII の大文字にしてから比べる場合 (glibc の `translate` が `toupper`)
/// と同じ結果になるよう、元の対象をそのまま照合する構文木に直す (1 バイトの照合を、変換した
/// バイトが一致するバイトの集合にする)。
///
/// 変換は ASCII の英字だけを変える (glibc の C・UTF-8 ロケールの `toupper` は 0x80 以上の
/// バイトを変えない) ので、非 ASCII の文字の照合と単語の構成文字の判定はそのまま。
pub(super) fn fold_upper(node: Node) -> Node {
    fn fold_set(set: &ByteSet, top: u16) -> ByteSet {
        let mut out = ByteSet::default();
        for b in 0..top {
            let b = b as u8;
            if set.contains(b.to_ascii_uppercase()) {
                out.insert(b);
            }
        }
        out
    }
    match node {
        Node::Byte(c) if c.is_ascii_alphabetic() => {
            let mut set = ByteSet::default();
            // 変換後の対象に小文字は無いので、エスケープした小文字 (`\a`) はどれにも一致しない
            if c.is_ascii_uppercase() {
                set.insert(c);
                set.insert(c.to_ascii_lowercase());
            }
            Node::Set(set)
        }
        Node::Set(set) => Node::Set(fold_set(&set, 0x100)),
        Node::Class(mut class) => {
            class.ascii = fold_set(&class.ascii, 0x80);
            Node::Class(class)
        }
        Node::Group(n, i) => Node::Group(Box::new(fold_upper(*n)), i),
        Node::Concat(v) => Node::Concat(v.into_iter().map(fold_upper).collect()),
        Node::Alt(v) => Node::Alt(v.into_iter().map(fold_upper).collect()),
        Node::Repeat(n, min, max) => Node::Repeat(Box::new(fold_upper(*n)), min, max),
        other => other,
    }
}

/// 最上位の連接の要素 (連接でなければその 1 つ)。
fn top_items(node: &Node) -> &[Node] {
    match node {
        Node::Concat(v) => v,
        n => std::slice::from_ref(n),
    }
}

/// リテラルの 1 文字 (UTF-8 の多バイト文字は `Concat` にまとめてある) のバイト列。
fn literal_bytes(node: &Node, out: &mut Vec<u8>) -> bool {
    match node {
        Node::Byte(b) => {
            out.push(*b);
            true
        }
        Node::Concat(v) if v.iter().all(|n| matches!(n, Node::Byte(_))) => {
            out.extend(v.iter().filter_map(|n| match n {
                Node::Byte(b) => Some(*b),
                _ => None,
            }));
            true
        }
        _ => false,
    }
}

/// 一致の最短の長さ (バイト。これより短い対象には一致しない)。
pub(super) fn min_len(node: &Node) -> usize {
    match node {
        Node::Empty | Node::Look(_) | Node::Backref(_) => 0,
        Node::Byte(_) | Node::Set(_) | Node::Any | Node::Class(_) => 1,
        Node::Group(inner, _) => min_len(inner),
        Node::Concat(v) => v.iter().fold(0, |n, m| n.saturating_add(min_len(m))),
        Node::Alt(v) => v.iter().map(min_len).min().unwrap_or(0),
        Node::Repeat(inner, min, _) => min_len(inner).saturating_mul(*min as usize),
    }
}

/// パターンが (行頭・行末のアンカー付きの) 固定の文字列なら、そのバイト列と、行頭・行末に
/// 固定するかを返す (改行を含まない 1 行での照合に使う)。
pub(super) fn literal_pattern(node: &Node) -> Option<(Vec<u8>, bool, bool)> {
    if matches!(node, Node::Empty) {
        return Some((Vec::new(), false, false));
    }
    let mut items = top_items(node);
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
        if !literal_bytes(n, &mut lit) {
            return None;
        }
    }
    Some((lit, start, end))
}

/// 一致に必ず含まれる、最も長い固定のバイト列 (最上位の連接の中で続くリテラル。2 バイト以上)。
pub(super) fn required_literal(node: &Node) -> Option<Vec<u8>> {
    let mut best: Vec<u8> = Vec::new();
    let mut cur: Vec<u8> = Vec::new();
    for item in top_items(node) {
        if !literal_bytes(item, &mut cur) {
            if cur.len() > best.len() {
                best = std::mem::take(&mut cur);
            }
            cur.clear();
        }
    }
    if cur.len() > best.len() {
        best = cur;
    }
    // 1 バイトだけなら DFA 等で直接調べるのと変わらない (ほとんどの行に含まれると損になる)
    (best.len() >= 2).then_some(best)
}
