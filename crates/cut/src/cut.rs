//! 選択した部分の切り出し。
//!
//! GNU は 1 バイトずつ `getc` で読んで状態を進めるが、本実装は読み込んだブロックごとに
//! 行末や区切りを探し ([`fsh_common::scan`])、選択した部分を切り片のまま出力する。
//! ブロックの境界をまたぐ行やフィールドは状態を持ち越して続きから処理するため、
//! 行の長さによらずメモリの使用量は一定 (GNU と同じく、区切りの有無で出力が変わる
//! 先頭のフィールドだけは溜める)。
//!
//! - [`Bytes`]: `-b` / `-c`。
//! - [`Fields`]: `-f` (フィールドの区切りと行の区切りが異なる通常の場合)。
//! - [`OneRecord`]: `-f` でフィールドの区切りと行の区切りが同じ場合 (`-d $'\n'`、`-z -d ''`)。
//!   入力全体が 1 行になり、最後の区切りだけが行末として扱われる。

use crate::list::{Range, OPEN};
use crate::output::Out;
use fsh_common::scan::{find, PairScanner};

/// 入力を処理する状態機械。ファイルごとに [`Cutter::finish`] で状態を戻す。
pub enum Cutter<'a> {
    Bytes(Bytes<'a>),
    Fields(Fields<'a>),
    OneRecord(OneRecord<'a>),
}

/// 切り出しの設定。
pub struct Spec<'a> {
    /// 昇順・重なり無し・末尾に番兵。
    pub ranges: &'a [Range],
    pub line_delim: u8,
    pub delim: u8,
    /// 出力の区切り。`-b` では指定されたときだけ `Some`。`-f` では常に `Some`。
    pub output_delim: Option<&'a [u8]>,
    pub suppress: bool,
}

impl<'a> Cutter<'a> {
    pub fn new(spec: Spec<'a>, byte_mode: bool) -> Self {
        if byte_mode {
            Cutter::Bytes(Bytes::new(spec))
        } else if spec.delim == spec.line_delim {
            Cutter::OneRecord(OneRecord::new(spec))
        } else {
            Cutter::Fields(Fields::new(spec))
        }
    }

    /// 入力の続き `data` を処理する。
    pub fn chunk(&mut self, data: &[u8], out: &mut Out) {
        match self {
            Cutter::Bytes(c) => c.chunk(data, out),
            Cutter::Fields(c) => c.chunk(data, out),
            Cutter::OneRecord(c) => c.chunk(data, out),
        }
    }

    /// 入力の終わり (読み込みエラーを含む) の処理。次のファイルのために状態を戻す。
    pub fn finish(&mut self, out: &mut Out) {
        match self {
            Cutter::Bytes(c) => c.finish(out),
            Cutter::Fields(c) => c.finish(out),
            Cutter::OneRecord(c) => c.finish(out),
        }
    }
}

/// 選択されているかを判定する位置 (GNU の `current_rp` と `next_item`)。
#[derive(Clone, Copy)]
struct Cursor {
    /// 現在の位置 (1 から数える)。
    idx: u64,
    /// `idx` を含むか、`idx` より後ろで最初の範囲。
    rp: usize,
}

impl Cursor {
    const START: Cursor = Cursor { idx: 1, rp: 0 };

    #[inline]
    fn next(&mut self, ranges: &[Range]) {
        self.idx += 1;
        if self.idx > ranges[self.rp].hi {
            self.rp += 1;
        }
    }

    #[inline]
    fn selected(&self, ranges: &[Range]) -> bool {
        ranges[self.rp].lo <= self.idx
    }
}

/// `-b` / `-c`。
pub struct Bytes<'a> {
    ranges: &'a [Range],
    line_delim: u8,
    output_delim: Option<&'a [u8]>,
    /// 行内でこれまでに読んだバイト数。
    idx: u64,
    /// 次に出力しうる範囲。
    rp: usize,
    /// 行内で何か出力したか (範囲の間に出力の区切りを入れる)。
    printed: bool,
}

impl<'a> Bytes<'a> {
    fn new(spec: Spec<'a>) -> Self {
        Bytes {
            ranges: spec.ranges,
            line_delim: spec.line_delim,
            output_delim: spec.output_delim,
            idx: 0,
            rp: 0,
            printed: false,
        }
    }

    fn chunk(&mut self, data: &[u8], out: &mut Out) {
        let mut sc = PairScanner::new(data, self.line_delim, self.line_delim);
        let mut start = 0;
        // 選択する最初の位置。これより短い行は改行だけを出力する
        let first = self.ranges[0].lo;
        let blank_run = [self.line_delim; 8];
        while let Some(p) = sc.next_pos() {
            // `idx` が 0 なら行頭で、ほかの状態も初期値になっている
            if self.idx == 0 && ((p - start) as u64) < first {
                if data[p..].starts_with(&blank_run) {
                    // 空行が続く部分はまとめて出力する
                    let blanks = data[p..].chunks_exact(8).take_while(|c| **c == blank_run);
                    start = p + 8 * blanks.count();
                    out.put(&data[p..start]);
                    sc.seek(start);
                } else {
                    out.byte(self.line_delim);
                    start = p + 1;
                }
                continue;
            }
            self.segment(data, start, p, out);
            out.byte(self.line_delim);
            self.idx = 0;
            self.rp = 0;
            self.printed = false;
            start = p + 1;
        }
        self.segment(data, start, data.len(), out);
    }

    /// 行の続き `data[from..to]` (位置 `idx + 1` から) のうち選択された部分を出力する。
    #[inline]
    fn segment(&mut self, data: &[u8], from: usize, to: usize, out: &mut Out) {
        if from == to {
            return;
        }
        let start = self.idx;
        let end = start + (to - from) as u64;
        while self.ranges[self.rp].lo <= end {
            let r = self.ranges[self.rp];
            // 不変条件: r.hi > start (前の範囲は読み終えている)
            let s = r.lo.max(start + 1);
            let e = r.hi.min(end);
            if let Some(od) = self.output_delim {
                if self.printed && s == r.lo {
                    out.put(od);
                }
                self.printed = true;
            }
            let at = |pos: u64| from + (pos - start) as usize;
            out.put_range(data, at(s - 1), at(e));
            if r.hi <= end {
                self.rp += 1;
            } else {
                break;
            }
        }
        self.idx = end;
    }

    fn finish(&mut self, out: &mut Out) {
        if self.idx > 0 {
            out.byte(self.line_delim);
        }
        self.idx = 0;
        self.rp = 0;
        self.printed = false;
    }
}

/// `-f` (フィールドの区切りと行の区切りが異なる場合)。
pub struct Fields<'a> {
    ranges: &'a [Range],
    delim: u8,
    line_delim: u8,
    output_delim: &'a [u8],
    /// 出力の区切りが入力の区切りと同じ (区切りごと切り片のまま出力できる)。
    same_delim: bool,
    suppress: bool,
    /// 先頭のフィールドを選択しているか。
    first_selected: bool,
    /// 行に区切りがあるとわかるまで先頭のフィールドを溜めるか
    /// (GNU の `buffer_first_field`。区切りの有無で出力が変わる場合)。
    buffer_first: bool,
    cur: Cursor,
    /// 行内で選択したフィールドがあったか (GNU の `found_any_selected_field`)。
    any: bool,
    /// 現在のフィールドの前の出力の区切りを処理済みか (2 番目以降のフィールド)。
    field_open: bool,
    /// 現在の行を読み始めているか (先頭のフィールドの途中)。
    in_line: bool,
    /// 溜めている先頭のフィールド。
    first: Vec<u8>,
    /// 溜めた先頭のフィールドの直後で、まだ何も読んでいない。
    /// この状態で入力が終わると GNU は (`-z` のとき) 行末を出力しない。
    after_buffered_first: bool,
}

impl<'a> Fields<'a> {
    fn new(spec: Spec<'a>) -> Self {
        let output_delim = spec.output_delim.expect("-f の出力の区切り");
        let first_selected = Cursor::START.selected(spec.ranges);
        Fields {
            ranges: spec.ranges,
            delim: spec.delim,
            line_delim: spec.line_delim,
            output_delim,
            same_delim: output_delim == [spec.delim],
            suppress: spec.suppress,
            first_selected,
            buffer_first: spec.suppress ^ !first_selected,
            cur: Cursor::START,
            any: false,
            field_open: false,
            in_line: false,
            first: Vec::new(),
            after_buffered_first: false,
        }
    }

    fn chunk(&mut self, data: &[u8], out: &mut Out) {
        let mut sc = PairScanner::new(data, self.delim, self.line_delim);
        // 現在のフィールドのうち、まだ処理していない部分の先頭
        let mut start = 0;
        'events: loop {
            if self.cur.idx >= 2 && start < data.len() {
                let r = self.ranges[self.cur.rp];
                let skip = r.lo == OPEN;
                if skip || (r.lo <= self.cur.idx && r.hi == OPEN && self.same_delim) {
                    // 以降に選択するフィールドが無い (読み飛ばす) か、行末までのフィールドを
                    // すべて出力する (区切りごとそのまま出力できる) 場合は、行末まで一度に進む
                    self.after_buffered_first = false;
                    if !skip {
                        self.open_field(out);
                    }
                    let rest = &data[start..];
                    let Some(k) = find(self.line_delim, rest) else {
                        if !skip {
                            out.put(rest);
                        }
                        return;
                    };
                    if !skip {
                        out.put(&rest[..k]);
                    }
                    self.end_line(out);
                    start += k + 1;
                    sc.seek(start);
                    continue;
                }
            }
            let Some(mut p) = sc.next_pos() else {
                self.partial(&data[start..], out);
                return;
            };
            let delimited = data[p] == self.delim;
            if self.cur.idx == 1 {
                if p == start && !delimited && !self.in_line {
                    // 空行が続く部分はまとめて出力する (`-s` では読み飛ばす)
                    let n = 1 + data[p + 1..]
                        .iter()
                        .take_while(|&&b| b == self.line_delim)
                        .count();
                    start = p + n;
                    if !self.suppress {
                        out.put(&data[p..start]);
                    }
                    if n > 1 {
                        sc.seek(start);
                    }
                    continue;
                }
                self.first_field(data, start, p, delimited, out);
            } else {
                self.after_buffered_first = false;
                if self.cur.selected(self.ranges) {
                    self.open_field(out);
                    out.put_range(data, start, p);
                } else if delimited {
                    // 選択しないフィールドが続く間は区切りを数えるだけにする
                    let lo = self.ranges[self.cur.rp].lo;
                    while self.cur.idx + 1 < lo {
                        let Some(q) = sc.next_pos() else {
                            // 次の入力に続く。区切りの直後から再開する
                            self.cur.idx += 1;
                            self.partial(&data[p + 1..], out);
                            return;
                        };
                        if data[q] != self.delim {
                            self.end_line(out);
                            start = q + 1;
                            continue 'events;
                        }
                        self.cur.idx += 1;
                        p = q;
                    }
                }
                if delimited {
                    self.cur.next(self.ranges);
                    self.field_open = false;
                } else {
                    self.end_line(out);
                }
            }
            start = p + 1;
        }
    }

    /// 区切りか行末の手前までの `data[from..to]` (この入力の中で終わる部分)。
    fn first_field(&mut self, data: &[u8], from: usize, to: usize, delimited: bool, out: &mut Out) {
        let piece = &data[from..to];
        if !self.buffer_first {
            if self.first_selected {
                out.put_range(data, from, to);
            }
            self.end_first(delimited, &[], out);
        } else if self.first.is_empty() {
            self.end_first(delimited, piece, out);
        } else {
            let mut buf = std::mem::take(&mut self.first);
            out.append(&mut buf, piece);
            self.end_first(delimited, &buf, out);
            buf.clear();
            self.first = buf;
        }
    }

    /// 入力の終わりまでに区切りも行末も無い `piece`。
    fn partial(&mut self, piece: &[u8], out: &mut Out) {
        if piece.is_empty() {
            return;
        }
        if self.cur.idx == 1 {
            self.in_line = true;
            if self.buffer_first {
                out.append(&mut self.first, piece);
            } else if self.first_selected {
                out.put(piece);
            }
        } else {
            self.after_buffered_first = false;
            if self.cur.selected(self.ranges) {
                self.open_field(out);
                out.put(piece);
            }
        }
    }

    /// 先頭のフィールドの終わり。`buffered` は溜めていた先頭のフィールド。
    fn end_first(&mut self, delimited: bool, buffered: &[u8], out: &mut Out) {
        if delimited {
            if self.buffer_first {
                if self.first_selected {
                    out.put(buffered);
                }
                self.after_buffered_first = true;
            }
            self.any = self.first_selected;
            self.cur.next(self.ranges);
            self.field_open = false;
        } else {
            // 区切りを含まない行
            if !self.suppress {
                out.put(buffered);
                out.byte(self.line_delim);
            }
            self.in_line = false;
        }
    }

    /// 選択したフィールドの始まり。2 つ目以降なら前に出力の区切りを出す。
    #[inline]
    fn open_field(&mut self, out: &mut Out) {
        if !self.field_open {
            if self.any {
                out.put(self.output_delim);
            }
            self.any = true;
            self.field_open = true;
        }
    }

    /// 区切りを含む行の行末。
    fn end_line(&mut self, out: &mut Out) {
        out.byte(self.line_delim);
        self.reset();
    }

    fn reset(&mut self) {
        self.cur = Cursor::START;
        self.any = false;
        self.field_open = false;
        self.in_line = false;
        self.first.clear();
        self.after_buffered_first = false;
    }

    fn finish(&mut self, out: &mut Out) {
        if self.cur.idx == 1 {
            // 行末で終わらない、区切りを含まない行
            if self.in_line && !self.suppress {
                out.put(&self.first);
                out.byte(self.line_delim);
            }
        } else {
            // 行末で終わらない、区切りを含む行。区切りの直後で終わった場合も、GNU は空の
            // フィールドを始める (選択されていれば出力の区切りを出す)
            if self.cur.selected(self.ranges) {
                self.open_field(out);
            }
            // GNU は直前に読んだ文字が行の区切りでなければ行末を補うが、溜めた先頭の
            // フィールドの直後では直前の文字を NUL とみなすため、`-z` では補わない
            if !(self.after_buffered_first && self.line_delim == 0) {
                out.byte(self.line_delim);
            }
        }
        self.reset();
    }
}

/// 区切りの後ろに入力が続くかどうかを待っている状態。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pending {
    None,
    /// フィールドの区切りを読んだ (入力の最後の 1 バイトなら行末として扱う)。
    Delim,
    /// 溜めた先頭のフィールドを区切りまで読んだ。
    BufferedFirst,
}

/// `-f` でフィールドの区切りと行の区切りが同じ場合 (GNU の `cut_fields` の
/// `delim == line_delim` の分岐)。入力全体を 1 行とし、最後の 1 バイトの区切りだけを
/// 行末として扱う。
pub struct OneRecord<'a> {
    ranges: &'a [Range],
    delim: u8,
    output_delim: &'a [u8],
    suppress: bool,
    first_selected: bool,
    buffer_first: bool,
    cur: Cursor,
    any: bool,
    field_open: bool,
    /// 何か読んだか。
    started: bool,
    /// 先頭のフィールドを溜めている途中。
    collecting_first: bool,
    first: Vec<u8>,
    pending: Pending,
}

impl<'a> OneRecord<'a> {
    fn new(spec: Spec<'a>) -> Self {
        let first_selected = Cursor::START.selected(spec.ranges);
        let buffer_first = spec.suppress ^ !first_selected;
        OneRecord {
            ranges: spec.ranges,
            delim: spec.delim,
            output_delim: spec.output_delim.expect("-f の出力の区切り"),
            suppress: spec.suppress,
            first_selected,
            buffer_first,
            cur: Cursor::START,
            any: false,
            field_open: false,
            started: false,
            collecting_first: buffer_first,
            first: Vec::new(),
            pending: Pending::None,
        }
    }

    /// 溜めた先頭のフィールドの後ろに続きがあるか (`more`) がわかったときの処理。
    fn resolve_buffered_first(&mut self, more: bool, out: &mut Out) {
        // GNU は続きがあるときだけ先頭のフィールドを「選択済み」とする
        self.any = more && self.first_selected;
        self.cur.next(self.ranges);
        self.field_open = false;
        self.open_field(out);
    }

    /// フィールドの始まり。選択されていれば出力の区切りを出す。
    fn open_field(&mut self, out: &mut Out) {
        if !self.field_open {
            if self.cur.selected(self.ranges) {
                if self.any {
                    out.put(self.output_delim);
                }
                self.any = true;
            }
            self.field_open = true;
        }
    }

    fn chunk(&mut self, data: &[u8], out: &mut Out) {
        let mut pos = 0;
        while pos < data.len() {
            self.started = true;
            match self.pending {
                Pending::None => {}
                Pending::Delim => {
                    self.cur.next(self.ranges);
                    self.field_open = false;
                }
                Pending::BufferedFirst => self.resolve_buffered_first(true, out),
            }
            self.pending = Pending::None;
            let rest = &data[pos..];
            if self.collecting_first {
                let Some(k) = find(self.delim, rest) else {
                    out.append(&mut self.first, rest);
                    return;
                };
                if self.first_selected {
                    if self.first.is_empty() {
                        out.put(&rest[..k]);
                    } else {
                        out.append(&mut self.first, &rest[..k]);
                        out.put(&self.first);
                    }
                }
                self.first.clear();
                self.collecting_first = false;
                self.pending = Pending::BufferedFirst;
                pos += k + 1;
                continue;
            }
            self.open_field(out);
            let selected = self.cur.selected(self.ranges);
            let Some(k) = find(self.delim, rest) else {
                if selected {
                    out.put(rest);
                }
                return;
            };
            if selected {
                out.put(&rest[..k]);
            }
            self.pending = Pending::Delim;
            pos += k + 1;
        }
    }

    fn finish(&mut self, out: &mut Out) {
        if self.started {
            if self.collecting_first {
                // 区切りが無い
                if !self.suppress {
                    out.put(&self.first);
                    out.byte(self.delim);
                }
            } else {
                if self.pending == Pending::BufferedFirst {
                    self.resolve_buffered_first(false, out);
                }
                if self.any || !(self.suppress && self.cur.idx == 1) {
                    out.byte(self.delim);
                }
            }
        }
        self.cur = Cursor::START;
        self.any = false;
        self.field_open = false;
        self.started = false;
        self.collecting_first = self.buffer_first;
        self.first.clear();
        self.pending = Pending::None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::{self, Unit};

    /// GNU の cut_bytes / cut_fields をそのまま移植した参照実装 (1 バイトずつ処理する)。
    struct Stream<'a> {
        data: &'a [u8],
        pos: usize,
    }

    impl Stream<'_> {
        fn getc(&mut self) -> Option<u8> {
            let c = self.data.get(self.pos).copied();
            if c.is_some() {
                self.pos += 1;
            }
            c
        }
        fn ungetc(&mut self) {
            self.pos -= 1;
        }
    }

    fn reference(spec: &Spec, byte_mode: bool, data: &[u8]) -> Vec<u8> {
        let ranges = spec.ranges;
        let line_delim = Some(spec.line_delim);
        let mut out = Vec::new();
        let mut s = Stream { data, pos: 0 };
        let mut rp = 0;
        let next_item = |idx: &mut u64, rp: &mut usize| {
            *idx += 1;
            if *idx > ranges[*rp].hi {
                *rp += 1;
            }
        };
        if byte_mode {
            let mut idx = 0u64;
            let mut print_delim = false;
            loop {
                let c = s.getc();
                if c == line_delim {
                    out.push(spec.line_delim);
                    idx = 0;
                    print_delim = false;
                    rp = 0;
                } else if let Some(c) = c {
                    next_item(&mut idx, &mut rp);
                    if ranges[rp].lo <= idx {
                        if let Some(od) = spec.output_delim {
                            if print_delim && idx == ranges[rp].lo {
                                out.extend_from_slice(od);
                            }
                            print_delim = true;
                        }
                        out.push(c);
                    }
                } else {
                    if idx > 0 {
                        out.push(spec.line_delim);
                    }
                    break;
                }
            }
            return out;
        }

        let delim = Some(spec.delim);
        let od = spec.output_delim.unwrap();
        let mut idx = 1u64;
        let mut found_any = false;
        if s.getc().is_none() {
            return out;
        }
        s.ungetc();
        // None を EOF とし、Some(0) を初期値の 0 とする
        let mut c: Option<u8> = Some(0);
        let buffer_first = spec.suppress ^ (ranges[0].lo > 1);
        loop {
            if idx == 1 && buffer_first {
                let mut buf = Vec::new();
                loop {
                    match s.getc() {
                        None => break,
                        Some(b) => {
                            buf.push(b);
                            if Some(b) == delim || Some(b) == line_delim {
                                break;
                            }
                        }
                    }
                }
                if buf.is_empty() {
                    break;
                }
                c = Some(0);
                let last = *buf.last().unwrap();
                if Some(last) != delim {
                    if !spec.suppress {
                        out.extend_from_slice(&buf);
                        if Some(last) != line_delim {
                            out.push(spec.line_delim);
                        }
                        c = line_delim;
                    }
                    continue;
                }
                if ranges[rp].lo <= 1 {
                    out.extend_from_slice(&buf[..buf.len() - 1]);
                    if delim == line_delim {
                        if s.getc().is_some() {
                            s.ungetc();
                            found_any = true;
                        }
                    } else {
                        found_any = true;
                    }
                }
                next_item(&mut idx, &mut rp);
            }
            let mut prev_c = c;
            if ranges[rp].lo <= idx {
                if found_any {
                    out.extend_from_slice(od);
                }
                found_any = true;
                loop {
                    c = s.getc();
                    if c == delim || c == line_delim || c.is_none() {
                        break;
                    }
                    out.push(c.unwrap());
                    prev_c = c;
                }
            } else {
                loop {
                    c = s.getc();
                    if c == delim || c == line_delim || c.is_none() {
                        break;
                    }
                    prev_c = c;
                }
            }
            if delim == line_delim && c == delim {
                if s.getc().is_some() {
                    s.ungetc();
                } else {
                    c = None;
                }
            }
            if c == delim {
                next_item(&mut idx, &mut rp);
            } else if c == line_delim || c.is_none() {
                if (found_any || !(spec.suppress && idx == 1))
                    && (c == line_delim || prev_c != line_delim || delim == line_delim)
                {
                    out.push(spec.line_delim);
                }
                if c.is_none() {
                    break;
                }
                idx = 1;
                rp = 0;
                found_any = false;
            }
        }
        out
    }

    /// 本実装で `data` を `chunk` バイトずつ処理した出力。
    fn actual(spec: Spec, byte_mode: bool, data: &[u8], chunk: usize) -> Vec<u8> {
        let mut c = Cutter::new(spec, byte_mode);
        let path = std::env::temp_dir().join(format!(
            "fsh-cut-unit-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let file = std::fs::File::create(&path).unwrap();
        let mut out = Out::new(file);
        for part in data.chunks(chunk.max(1)) {
            c.chunk(part, &mut out);
        }
        c.finish(&mut out);
        out.flush();
        assert!(!out.failed());
        drop(out);
        let result = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        result
    }

    /// 決定的な疑似乱数 (xorshift)。
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    const LISTS: [&str; 12] = [
        "1",
        "2",
        "3",
        "1,3",
        "2-",
        "1-2",
        "-2,4-",
        "2,4",
        "1-",
        "3-4,6",
        "1,2,3,4,5",
        "5-",
    ];

    #[test]
    fn matches_gnu_reference() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let alphabet = [b'a', b'b', b'\t', b':', b'\n', 0];
        for round in 0..3000 {
            let len = rng.below(if round % 4 == 0 { 300 } else { 40 }) as usize;
            let data: Vec<u8> = (0..len)
                .map(|_| alphabet[rng.below(alphabet.len() as u64) as usize])
                .collect();
            let list = LISTS[rng.below(LISTS.len() as u64) as usize];
            let complement = rng.below(4) == 0;
            for byte_mode in [false, true] {
                let unit = if byte_mode {
                    Unit::Position
                } else {
                    Unit::Field
                };
                let ranges = list::parse(list.as_bytes(), unit, complement, false).unwrap();
                let line_delim = if rng.below(3) == 0 { 0 } else { b'\n' };
                let delim = [b'\t', b':', b'\n', 0][rng.below(4) as usize];
                let od: Option<&[u8]> = match rng.below(3) {
                    0 => None,
                    1 => Some(b"|"),
                    _ => Some(b"<>"),
                };
                let suppress = !byte_mode && rng.below(2) == 0;
                let output_delim = if byte_mode {
                    od
                } else {
                    Some(od.unwrap_or(std::slice::from_ref(&delim)))
                };
                let spec = || Spec {
                    ranges: &ranges,
                    line_delim,
                    delim,
                    output_delim,
                    suppress,
                };
                let expected = reference(&spec(), byte_mode, &data);
                for chunk in [1, 3, 7, 64, 100, 1000] {
                    assert_eq!(
                        actual(spec(), byte_mode, &data, chunk),
                        expected,
                        "round {round} data {data:?} list {list} complement {complement} \
                         bytes {byte_mode} delim {delim} line {line_delim} od {od:?} \
                         s {suppress} chunk {chunk}"
                    );
                }
            }
        }
    }

    /// 短い部分を 32 バイト単位で写す処理の境界 (部分の長さと、入力の終わりまでの残り)。
    #[test]
    fn short_copies_match_gnu_reference() {
        const LENGTHS: [usize; 11] = [0, 1, 7, 8, 9, 31, 32, 33, 34, 63, 65];
        let text: Vec<u8> = (0..200).map(|i| b'a' + (i % 26) as u8).collect();
        for (byte_mode, lists) in [
            (false, ["1", "2", "1,3", "2-"]),
            (true, ["1-32", "2-33,35-", "1,3,5-8", "31-34"]),
        ] {
            for list in lists {
                let unit = if byte_mode {
                    Unit::Position
                } else {
                    Unit::Field
                };
                let ranges = list::parse(list.as_bytes(), unit, false, false).unwrap();
                let spec = || Spec {
                    ranges: &ranges,
                    line_delim: b'\n',
                    delim: b':',
                    output_delim: (!byte_mode).then_some(b":"),
                    suppress: false,
                };
                for a in LENGTHS {
                    for b in LENGTHS {
                        for end in [&b""[..], b"\n", b"\n\n\n", b":x"] {
                            // 2 番目の部分が入力の終わりに掛かる
                            let data = [
                                b"p:",
                                &text[..a],
                                b":",
                                &text[..b],
                                b"\n\n",
                                &text[..a],
                                end,
                            ]
                            .concat();
                            let want = reference(&spec(), byte_mode, &data);
                            // ちょうどの大きさの確保にして、後ろに余りを作らない
                            let data = data.into_boxed_slice();
                            for chunk in [data.len(), 40] {
                                let got = actual(spec(), byte_mode, &data, chunk);
                                assert_eq!(got, want, "{list} {a} {b} {end:?} {chunk}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn multiple_files_reset_state() {
        let ranges = list::parse(b"2", Unit::Field, false, false).unwrap();
        let spec = Spec {
            ranges: &ranges,
            line_delim: b'\n',
            delim: b':',
            output_delim: Some(b":"),
            suppress: false,
        };
        let mut c = Cutter::new(spec, false);
        let path = std::env::temp_dir().join(format!("fsh-cut-unit-multi-{}", std::process::id()));
        let mut out = Out::new(std::fs::File::create(&path).unwrap());
        c.chunk(b"a:b", &mut out);
        c.finish(&mut out);
        c.chunk(b"c:d\nx", &mut out);
        c.finish(&mut out);
        out.flush();
        drop(out);
        assert_eq!(std::fs::read(&path).unwrap(), b"b\nd\nx\n");
        let _ = std::fs::remove_file(&path);
    }
}
