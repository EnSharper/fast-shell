//! 2 つの入力を結合フィールドで突き合わせる処理 (GNU join の `join` 関数)。
//!
//! 行はコピーせず、入力ごとのバッファ ([`Reader`]) 内の位置 (ストリーム上の絶対位置) で扱う。
//! 同じキーが続く行の並び (GNU の `struct seq`) と順序の検査に使う直前の行がバッファに
//! 残るよう、補充のときはそれより前だけを捨てる。

use std::io::{self, Read, Write};

use crate::args::{CheckOrder, OutField};

/// 処理の設定。
pub struct Config<'a> {
    pub print_unpairables: [bool; 2],
    pub print_pairables: bool,
    pub empty_filler: Option<&'a [u8]>,
    pub ignore_case: bool,
    pub join_field: [usize; 2],
    pub outlist: &'a [OutField],
    pub autoformat: bool,
    /// フィールドの区切り。`None` なら空白の並び。
    pub tab: Option<u8>,
    pub eol: u8,
    pub check_order: CheckOrder,
    pub header: bool,
    /// 順序の警告に表示するファイル名 (GNU はクォートせずに表示する)。
    pub names: [&'a [u8]; 2],
}

/// 処理のエラー。
#[derive(Debug)]
pub enum Error {
    /// 読み込みエラー。
    Read(io::Error),
    /// 書き込みエラー。
    Write(io::Error),
    /// `--check-order` での順序の誤り (メッセージは表示済み)。
    Disorder,
}

/// 処理の結果 (エラーでない場合)。
pub struct Outcome {
    /// 順序の警告を出したか (GNU は最後に `input is not in sorted order` で終了コード 1)。
    pub disorder: bool,
}

/// 行の位置 (ストリーム上の絶対位置)。
#[derive(Clone, Copy, Debug)]
struct Line {
    /// 行の先頭。
    start: u64,
    /// 行の末尾 (区切りを含まない)。
    end: u64,
    /// 結合フィールドの位置。無ければ空の範囲。
    key_start: u64,
    key_end: u64,
}

/// 区切り `delim` の位置。
///
/// 短い行が多いので先頭の 16 バイトは 1 バイトずつ調べ、その先は 64 バイトごとに
/// 区切りを含むかを調べる (分岐の無い畳み込みにして自動ベクトル化させる)。
fn find_byte(hay: &[u8], delim: u8) -> Option<usize> {
    const HEAD: usize = 16;
    const LANES: usize = 64;
    let head = hay.len().min(HEAD);
    if let Some(i) = hay[..head].iter().position(|&b| b == delim) {
        return Some(i);
    }
    let mut base = head;
    let mut chunks = hay[head..].chunks_exact(LANES);
    for chunk in &mut chunks {
        let chunk: &[u8; LANES] = chunk.try_into().expect("chunks_exact の長さ");
        if chunk.iter().fold(false, |acc, &b| acc | (b == delim)) {
            return chunk.iter().position(|&b| b == delim).map(|i| base + i);
        }
        base += LANES;
    }
    chunks
        .remainder()
        .iter()
        .position(|&b| b == delim)
        .map(|i| base + i)
}

/// フィールドの区切りの空白 (GNU の `field_sep`。C・C.UTF-8 の `isblank` と改行)。
#[inline]
fn is_blank(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n')
}

/// 空白で区切った行が、先頭が空白でなく区切りがすべて 1 つの空白か
/// (フィールドを 1 つの空白でつなぎ直しても変わらないか)。
fn blanks_normalized(line: &[u8]) -> bool {
    let Some((&first, rest)) = line.split_first() else {
        return true;
    };
    if is_blank(first) {
        return false;
    }
    // 分岐の無い畳み込みにして自動ベクトル化させる
    let bad = line.iter().zip(rest).fold(false, |acc, (&a, &b)| {
        acc | (b == b'\t') | (b == b'\n') | ((a == b' ') & (b == b' '))
    });
    !bad
}

/// 行のフィールドの分け方。
#[derive(Clone, Copy)]
enum Split {
    /// 空白の並びで区切る (先頭の空白は無視し、末尾の空白の後ろには空のフィールドがある)。
    Blanks,
    /// 1 バイトで区切る。
    Byte(u8),
    /// 行全体が 1 つのフィールド (`-t ''`)。
    Whole,
}

impl Split {
    fn new(tab: Option<u8>) -> Self {
        match tab {
            None => Split::Blanks,
            Some(b'\n') => Split::Whole,
            Some(t) => Split::Byte(t),
        }
    }

    /// 行 (区切りを含まない) をフィールドに分けて `out` に追加する (GNU の `xfields`)。
    /// 空の行はフィールドを持たない。
    fn fields(self, line: &[u8], out: &mut Vec<(usize, usize)>) {
        if line.is_empty() {
            return;
        }
        match self {
            Split::Whole => out.push((0, line.len())),
            Split::Byte(t) => {
                let mut start = 0;
                while let Some(i) = find_byte(&line[start..], t) {
                    out.push((start, start + i));
                    start += i + 1;
                }
                out.push((start, line.len()));
            }
            Split::Blanks => {
                let n = line.len();
                let mut p = 0;
                while is_blank(line[p]) {
                    p += 1;
                    if p == n {
                        return;
                    }
                }
                loop {
                    let mut sep = p + 1;
                    while sep != n && !is_blank(line[sep]) {
                        sep += 1;
                    }
                    out.push((p, sep));
                    if sep == n {
                        return;
                    }
                    p = sep + 1;
                    while p != n && is_blank(line[p]) {
                        p += 1;
                    }
                    if p == n {
                        break;
                    }
                }
                out.push((n, n));
            }
        }
    }

    /// `k` 番目 (0 から) のフィールドの範囲。無ければ空の範囲。
    fn nth(self, line: &[u8], k: usize) -> (usize, usize) {
        let n = line.len();
        if n == 0 {
            return (0, 0);
        }
        match self {
            Split::Whole => {
                if k == 0 {
                    (0, n)
                } else {
                    (0, 0)
                }
            }
            Split::Byte(t) => {
                let mut start = 0;
                for _ in 0..k {
                    match find_byte(&line[start..], t) {
                        Some(i) => start += i + 1,
                        None => return (0, 0),
                    }
                }
                let end = find_byte(&line[start..], t).map_or(n, |i| start + i);
                (start, end)
            }
            Split::Blanks => {
                let mut p = 0;
                let mut idx = 0;
                loop {
                    while p < n && is_blank(line[p]) {
                        p += 1;
                    }
                    // 末尾の空白の後ろは空のフィールド (範囲は空)
                    if p == n {
                        return (0, 0);
                    }
                    let start = p;
                    while p < n && !is_blank(line[p]) {
                        p += 1;
                    }
                    if idx == k {
                        return (start, p);
                    }
                    idx += 1;
                }
            }
        }
    }

    /// フィールドの数。
    fn count(self, line: &[u8]) -> usize {
        let mut v = Vec::new();
        self.fields(line, &mut v);
        v.len()
    }
}

/// 入力の読み込み。バッファの先頭 `buf[0]` はストリーム上の位置 `base` に当たる。
struct Reader<R> {
    src: R,
    buf: Vec<u8>,
    base: u64,
    /// 有効なデータの長さ。
    len: usize,
    /// 次の行の先頭。
    pos: usize,
    /// `pos` 以降で区切りが無いと確認済みの位置。
    scanned: usize,
    eof: bool,
    eol: u8,
    split: Split,
    join_field: usize,
    /// これまでに読んだ行数。
    line_no: u64,
}

impl<R: Read> Reader<R> {
    fn new(src: R, eol: u8, split: Split, join_field: usize, capacity: usize) -> Self {
        Reader {
            src,
            buf: vec![0; capacity.max(1)],
            base: 0,
            len: 0,
            pos: 0,
            scanned: 0,
            eof: false,
            eol,
            split,
            join_field,
            line_no: 0,
        }
    }

    #[inline]
    fn slice(&self, start: u64, end: u64) -> &[u8] {
        // 保持している行はバッファ内にある (`keep` より後ろは捨てない)
        let s = (start - self.base) as usize;
        let e = (end - self.base) as usize;
        &self.buf[s..e]
    }

    #[inline]
    fn content(&self, line: &Line) -> &[u8] {
        self.slice(line.start, line.end)
    }

    #[inline]
    fn key(&self, line: &Line) -> &[u8] {
        self.slice(line.key_start, line.key_end)
    }

    /// 次の行を読む。`keep` (ストリーム上の位置) より後ろのデータは捨てない。
    fn next_line(&mut self, keep: u64) -> io::Result<Option<Line>> {
        loop {
            if let Some(i) = find_byte(&self.buf[self.scanned..self.len], self.eol) {
                let end = self.scanned + i;
                let line = self.make_line(self.pos, end);
                self.pos = end + 1;
                self.scanned = self.pos;
                return Ok(Some(line));
            }
            self.scanned = self.len;
            if self.eof {
                if self.pos < self.len {
                    // 区切りで終わらない最後の行
                    let line = self.make_line(self.pos, self.len);
                    self.pos = self.len;
                    self.scanned = self.len;
                    return Ok(Some(line));
                }
                return Ok(None);
            }
            self.fill(keep)?;
        }
    }

    fn make_line(&mut self, start: usize, end: usize) -> Line {
        self.line_no += 1;
        let (ks, ke) = self.split.nth(&self.buf[start..end], self.join_field);
        let abs = self.base + start as u64;
        Line {
            start: abs,
            end: self.base + end as u64,
            key_start: abs + ks as u64,
            key_end: abs + ke as u64,
        }
    }

    /// バッファを補充する。`keep` より前のデータは捨ててよい。
    fn fill(&mut self, keep: u64) -> io::Result<()> {
        let drop = usize::try_from(keep.saturating_sub(self.base))
            .unwrap_or(usize::MAX)
            .min(self.pos);
        if drop > 0 {
            self.buf.copy_within(drop..self.len, 0);
            self.len -= drop;
            self.pos -= drop;
            self.scanned -= drop;
            self.base += drop as u64;
        }
        if self.len == self.buf.len() {
            let new_len = self.buf.len() * 2;
            self.buf.resize(new_len, 0);
        }
        loop {
            match self.src.read(&mut self.buf[self.len..]) {
                Ok(0) => {
                    self.eof = true;
                    return Ok(());
                }
                Ok(n) => {
                    self.len += n;
                    return Ok(());
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}

/// 2 つのキーを比べる (GNU の `keycmp`)。
#[inline]
fn keycmp(a: &[u8], b: &[u8], ignore_case: bool) -> std::cmp::Ordering {
    if ignore_case {
        // memcasecmp: C・C.UTF-8 の toupper は ASCII だけを対象にする
        let n = a.len().min(b.len());
        for i in 0..n {
            let (x, y) = (a[i].to_ascii_uppercase(), b[i].to_ascii_uppercase());
            if x != y {
                return x.cmp(&y);
            }
        }
        a.len().cmp(&b.len())
    } else {
        // 空のキーは空でないキーより小さい (バイト列の順序と同じ)
        a.cmp(b)
    }
}

/// 出力の対象となる行。`None` は相手の無い側 (GNU の `uni_blank`)。
type Side<'a> = Option<&'a [u8]>;

/// 結合した行の出力 (GNU の `prjoin`)。
struct Printer<'a, W> {
    out: W,
    /// 出力する 1 行を組み立てる領域。
    buf: Vec<u8>,
    cfg: &'a Config<'a>,
    split: Split,
    sep: u8,
    autocount: [usize; 2],
    fields: [Vec<(usize, usize)>; 2],
    /// 既定の形式で、結合フィールドがどちらも先頭、`-e` も `-o auto` も無い。
    /// このとき出力は「FILE1 の行のフィールド」と「FILE2 の行の 2 つ目以降のフィールド」を
    /// 区切りでつないだものになる。
    simple: bool,
}

impl<W: Write> Printer<'_, W> {
    #[inline]
    fn filler(&mut self) -> io::Result<()> {
        if let Some(f) = self.cfg.empty_filler {
            self.buf.extend_from_slice(f);
        }
        Ok(())
    }

    /// `n` 番目のフィールドを出力する。無いか空なら `-e` の文字列 (GNU の `prfield`)。
    #[inline]
    fn field(&mut self, side: usize, line: &[u8], n: usize) -> io::Result<()> {
        match self.fields[side].get(n) {
            Some(&(s, e)) if s < e => {
                self.buf.extend_from_slice(&line[s..e]);
                Ok(())
            }
            _ => self.filler(),
        }
    }

    /// 結合フィールド以外のフィールドを出力する (GNU の `prfields`)。
    fn other_fields(&mut self, side: usize, line: &[u8]) -> io::Result<()> {
        let join_field = self.cfg.join_field[side];
        let nfields = if self.cfg.autoformat {
            self.autocount[side]
        } else {
            self.fields[side].len()
        };
        for i in (0..nfields).filter(|&i| i != join_field) {
            self.buf.push(self.sep);
            self.field(side, line, i)?;
        }
        Ok(())
    }

    /// 行のフィールドを区切りでつないで出力する (`skip_first` なら 2 つ目以降を、
    /// それぞれの前に区切りを付けて出力する)。区切りを正規化しても変わらない行は
    /// そのまま出力する。
    fn simple_fields(&mut self, line: &[u8], skip_first: bool) -> io::Result<()> {
        let unchanged = match self.split {
            Split::Byte(_) | Split::Whole => true,
            // 先頭が空白でなく、区切りがすべて 1 つの空白なら正規化しても同じ
            Split::Blanks => blanks_normalized(line),
        };
        if unchanged {
            let start = if skip_first {
                match self.split {
                    Split::Byte(t) => find_byte(line, t).unwrap_or(line.len()),
                    Split::Whole => line.len(),
                    Split::Blanks => find_byte(line, b' ').unwrap_or(line.len()),
                }
            } else {
                0
            };
            self.buf.extend_from_slice(&line[start..]);
            return Ok(());
        }
        self.fields[0].clear();
        self.split.fields(line, &mut self.fields[0]);
        for (i, &(s, e)) in self.fields[0].iter().enumerate() {
            if i == 0 && skip_first {
                continue;
            }
            if i > 0 {
                self.buf.push(self.sep);
            }
            self.buf.extend_from_slice(&line[s..e]);
        }
        Ok(())
    }

    fn print(&mut self, line1: Side<'_>, line2: Side<'_>) -> io::Result<()> {
        if self.simple {
            match (line1, line2) {
                (Some(l1), l2) => {
                    self.simple_fields(l1, false)?;
                    if let Some(l2) = l2 {
                        self.simple_fields(l2, true)?;
                    }
                }
                (None, Some(l2)) => self.simple_fields(l2, false)?,
                (None, None) => {}
            }
            return self.finish_line();
        }
        let l1 = line1.unwrap_or(b"");
        let l2 = line2.unwrap_or(b"");
        for (side, line) in [(0, line1), (1, line2)] {
            self.fields[side].clear();
            if let Some(line) = line {
                self.split.fields(line, &mut self.fields[side]);
            }
        }
        // 結合フィールドは FILE1 の側から (FILE1 の行が無ければ FILE2 から) 取る
        let (key_side, key_line) = if line1.is_none() { (1, l2) } else { (0, l1) };
        let outlist = self.cfg.outlist;
        if outlist.is_empty() {
            self.field(key_side, key_line, self.cfg.join_field[key_side])?;
            self.other_fields(0, l1)?;
            self.other_fields(1, l2)?;
        } else {
            for (i, o) in outlist.iter().enumerate() {
                if i > 0 {
                    self.buf.push(self.sep);
                }
                match o.file {
                    0 => self.field(key_side, key_line, self.cfg.join_field[key_side])?,
                    1 => self.field(0, l1, o.field)?,
                    _ => self.field(1, l2, o.field)?,
                }
            }
        }
        self.finish_line()
    }

    /// 組み立てた行に区切りを付けて書き出す。
    fn finish_line(&mut self) -> io::Result<()> {
        self.buf.push(self.cfg.eol);
        let r = self.out.write_all(&self.buf);
        self.buf.clear();
        r
    }
}

/// 1 つの入力の状態。
struct Input<R> {
    reader: Reader<R>,
    /// 同じキーの行の並び (GNU の `struct seq`)。
    seq: Vec<Line>,
    /// 直前に読んだ行 (順序の検査に使う)。
    prev: Option<Line>,
    /// 順序の警告を出したか。
    warned: bool,
}

impl<R: Read> Input<R> {
    /// 捨ててはいけないデータの先頭。
    fn keep(&self) -> u64 {
        let seq = self.seq.first().map_or(u64::MAX, |l| l.start);
        let prev = self.prev.map_or(u64::MAX, |l| l.start);
        seq.min(prev).min(self.reader.base + self.reader.pos as u64)
    }
}

/// 突き合わせの本体。
struct Joiner<'a, R, W> {
    cfg: &'a Config<'a>,
    /// 入力 (0 が FILE1)。
    inp: [Input<R>; 2],
    printer: Printer<'a, W>,
    seen_unpairable: bool,
}

/// 順序の警告・エラーの表示 (`FILE:N: is not sorted: LINE`)。
fn report_disorder(name: &[u8], line_no: u64, line: &[u8]) {
    // GNU は行末の改行を除いて `%.*s` で出力するため、NUL の手前までになる
    // (-z では区切りの NUL で止まり、行末の改行はそのまま出る)
    let text = match line.iter().position(|&b| b == 0) {
        Some(nul) => &line[..nul],
        None => line,
    };
    let mut msg = name.to_vec();
    msg.extend_from_slice(format!(":{line_no}: is not sorted: ").as_bytes());
    msg.extend_from_slice(text);
    fsh_common::report_error_bytes(crate::PROG, &msg);
}

impl<R: Read, W: Write> Joiner<'_, R, W> {
    fn flush(&mut self) -> Result<(), Error> {
        self.printer.out.flush().map_err(Error::Write)
    }

    /// 入力 `which` (0 か 1) の次の行を読み、順序を検査する (GNU の `get_line`)。
    fn get_line(&mut self, which: usize) -> Result<Option<Line>, Error> {
        let keep = self.inp[which].keep();
        let line = match self.inp[which].reader.next_line(keep) {
            Ok(Some(l)) => l,
            Ok(None) => return Ok(None),
            Err(e) => {
                // GNU の error() は表示の前に標準出力を書き出す
                self.flush()?;
                return Err(Error::Read(e));
            }
        };
        let check = self.cfg.check_order;
        let input = &self.inp[which];
        let disordered = match input.prev {
            Some(prev)
                if check != CheckOrder::Disabled
                    && (check == CheckOrder::Enabled || self.seen_unpairable)
                    && !input.warned =>
            {
                keycmp(
                    input.reader.key(&prev),
                    input.reader.key(&line),
                    self.cfg.ignore_case,
                )
                .is_gt()
            }
            _ => false,
        };
        if disordered {
            self.flush()?;
            let input = &mut self.inp[which];
            report_disorder(
                self.cfg.names[which],
                input.reader.line_no,
                input.reader.content(&line),
            );
            if check == CheckOrder::Enabled {
                return Err(Error::Disorder);
            }
            input.warned = true;
        }
        self.inp[which].prev = Some(line);
        Ok(Some(line))
    }

    fn print(&mut self, l1: Option<Line>, l2: Option<Line>) -> Result<(), Error> {
        let s1 = l1.map(|l| self.inp[0].reader.content(&l));
        let s2 = l2.map(|l| self.inp[1].reader.content(&l));
        self.printer.print(s1, s2).map_err(Error::Write)
    }

    fn cmp_lines(&self, l1: &Line, l2: &Line) -> std::cmp::Ordering {
        keycmp(
            self.inp[0].reader.key(l1),
            self.inp[1].reader.key(l2),
            self.cfg.ignore_case,
        )
    }

    /// 入力 `which` の並びを次の 1 行にする (GNU の `advance_seq (.., true, ..)`)。
    fn restart_seq(&mut self, which: usize) -> Result<(), Error> {
        let line = self.get_line(which)?;
        let seq = &mut self.inp[which].seq;
        seq.clear();
        seq.extend(line);
        Ok(())
    }

    fn run(&mut self) -> Result<(), Error> {
        let cfg = self.cfg;
        let first1 = self.get_line(0)?;
        self.inp[0].seq.extend(first1);
        let first2 = self.get_line(1)?;
        self.inp[1].seq.extend(first2);

        if cfg.autoformat {
            self.printer.autocount = [
                first1.map_or(0, |l| {
                    self.printer.split.count(self.inp[0].reader.content(&l))
                }),
                first2.map_or(0, |l| {
                    self.printer.split.count(self.inp[1].reader.content(&l))
                }),
            ];
        }

        if cfg.header && (first1.is_some() || first2.is_some()) {
            self.print(first1, first2)?;
            self.inp[0].prev = None;
            self.inp[1].prev = None;
            if first1.is_some() {
                self.restart_seq(0)?;
            }
            if first2.is_some() {
                self.restart_seq(1)?;
            }
        }

        while let (Some(&head1), Some(&head2)) = (self.inp[0].seq.first(), self.inp[1].seq.first())
        {
            match self.cmp_lines(&head1, &head2) {
                std::cmp::Ordering::Less => {
                    if cfg.print_unpairables[0] {
                        self.print(Some(head1), None)?;
                    }
                    self.restart_seq(0)?;
                    self.seen_unpairable = true;
                    continue;
                }
                std::cmp::Ordering::Greater => {
                    if cfg.print_unpairables[1] {
                        self.print(None, Some(head2))?;
                    }
                    self.restart_seq(1)?;
                    self.seen_unpairable = true;
                    continue;
                }
                std::cmp::Ordering::Equal => {}
            }

            // FILE2 の現在の行と一致する限り FILE1 を読み進める
            let mut eof1 = false;
            loop {
                match self.get_line(0)? {
                    None => {
                        eof1 = true;
                        break;
                    }
                    Some(l) => {
                        self.inp[0].seq.push(l);
                        if self.cmp_lines(&l, &head2).is_ne() {
                            break;
                        }
                    }
                }
            }
            // FILE1 の先頭の行と一致する限り FILE2 を読み進める
            let mut eof2 = false;
            loop {
                match self.get_line(1)? {
                    None => {
                        eof2 = true;
                        break;
                    }
                    Some(l) => {
                        self.inp[1].seq.push(l);
                        if self.cmp_lines(&head1, &l).is_ne() {
                            break;
                        }
                    }
                }
            }

            let n1 = self.inp[0].seq.len() - usize::from(!eof1);
            let n2 = self.inp[1].seq.len() - usize::from(!eof2);
            if cfg.print_pairables {
                for i in 0..n1 {
                    for j in 0..n2 {
                        let (l1, l2) = (self.inp[0].seq[i], self.inp[1].seq[j]);
                        self.print(Some(l1), Some(l2))?;
                    }
                }
            }

            if eof1 {
                self.inp[0].seq.clear();
            } else {
                let last = self.inp[0].seq[n1];
                self.inp[0].seq.clear();
                self.inp[0].seq.push(last);
            }
            if eof2 {
                self.inp[1].seq.clear();
            } else {
                let last = self.inp[1].seq[n2];
                self.inp[1].seq.clear();
                self.inp[1].seq.push(last);
            }
        }

        // 残りの行を (対にならない行の出力か順序の検査のために) 読む
        let checktail =
            cfg.check_order != CheckOrder::Disabled && !(self.inp[0].warned && self.inp[1].warned);
        let pu = cfg.print_unpairables;
        // GNU は残りを読む間も並びの数を変えない (2 つ目の判定で FILE1 の並びの有無を見る)
        let had1 = !self.inp[0].seq.is_empty();
        if (pu[0] || checktail) && !self.inp[0].seq.is_empty() {
            if pu[0] {
                let l = self.inp[0].seq[0];
                self.print(Some(l), None)?;
            }
            if !self.inp[1].seq.is_empty() {
                self.seen_unpairable = true;
            }
            self.inp[0].seq.clear();
            while let Some(l) = self.get_line(0)? {
                if pu[0] {
                    self.print(Some(l), None)?;
                }
                if self.inp[0].warned && !pu[0] {
                    break;
                }
            }
        }
        if (pu[1] || checktail) && !self.inp[1].seq.is_empty() {
            if pu[1] {
                let l = self.inp[1].seq[0];
                self.print(None, Some(l))?;
            }
            if had1 {
                self.seen_unpairable = true;
            }
            self.inp[1].seq.clear();
            while let Some(l) = self.get_line(1)? {
                if pu[1] {
                    self.print(None, Some(l))?;
                }
                if self.inp[1].warned && !pu[1] {
                    break;
                }
            }
        }
        Ok(())
    }
}

/// `input1` と `input2` を突き合わせて `out` に書く。
pub fn join<R: Read, W: Write>(
    cfg: &Config<'_>,
    input1: R,
    input2: R,
    out: W,
) -> Result<Outcome, Error> {
    join_with_capacity(cfg, input1, input2, out, fsh_common::IN_BUF_SIZE)
}

/// 読み込みバッファの初期サイズを指定する [`join`] (テストで小さなバッファを試す)。
fn join_with_capacity<R: Read, W: Write>(
    cfg: &Config<'_>,
    input1: R,
    input2: R,
    out: W,
    capacity: usize,
) -> Result<Outcome, Error> {
    let split = Split::new(cfg.tab);
    let input = |r, which: usize| Input {
        reader: Reader::new(r, cfg.eol, split, cfg.join_field[which], capacity),
        seq: Vec::new(),
        prev: None,
        warned: false,
    };
    let mut j = Joiner {
        cfg,
        inp: [input(input1, 0), input(input2, 1)],
        printer: Printer {
            out,
            buf: Vec::new(),
            cfg,
            split,
            sep: cfg.tab.unwrap_or(b' '),
            autocount: [0, 0],
            fields: [Vec::new(), Vec::new()],
            simple: cfg.outlist.is_empty()
                && !cfg.autoformat
                && cfg.empty_filler.is_none()
                && cfg.join_field == [0, 0],
        },
        seen_unpairable: false,
    };
    j.run()?;
    j.flush()?;
    Ok(Outcome {
        disorder: j.inp[0].warned || j.inp[1].warned,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(split: Split, line: &[u8]) -> Vec<&[u8]> {
        let mut v = Vec::new();
        split.fields(line, &mut v);
        v.iter().map(|&(s, e)| &line[s..e]).collect()
    }

    #[test]
    fn blank_fields_match_gnu_xfields() {
        let b = Split::Blanks;
        assert!(fields(b, b"").is_empty());
        assert!(fields(b, b"  \t").is_empty());
        assert_eq!(fields(b, b"  a \t b"), [&b"a"[..], b"b"]);
        // 末尾の空白の後ろには空のフィールドがある
        assert_eq!(fields(b, b"a b "), [&b"a"[..], b"b", b""]);
        for (line, k, want) in [
            (&b"  a  b c"[..], 0, &b"a"[..]),
            (b"  a  b c", 2, b"c"),
            (b"a b ", 2, b""),
            (b"a", 3, b""),
        ] {
            let (s, e) = b.nth(line, k);
            assert_eq!(&line[s..e], want, "{line:?} {k}");
        }
        assert_eq!(b.count(b"a b "), 3);
    }

    #[test]
    fn byte_and_whole_fields() {
        let t = Split::Byte(b',');
        assert_eq!(fields(t, b",a,,"), [&b""[..], b"a", b"", b""]);
        assert!(fields(t, b"").is_empty());
        let (s, e) = t.nth(b"x,y", 1);
        assert_eq!((s, e), (2, 3));
        assert_eq!(t.nth(b"x,y", 2), (0, 0));
        assert_eq!(fields(Split::Whole, b"a b"), [&b"a b"[..]]);
    }

    #[test]
    fn normalized_lines() {
        assert!(blanks_normalized(b""));
        assert!(blanks_normalized(b"a b c "));
        assert!(!blanks_normalized(b" a"));
        assert!(!blanks_normalized(b"a  b"));
        assert!(!blanks_normalized(b"a\tb"));
    }

    #[test]
    fn keycmp_orders_like_gnu() {
        use std::cmp::Ordering::*;
        assert_eq!(keycmp(b"", b"a", false), Less);
        assert_eq!(keycmp(b"a", b"ab", false), Less);
        assert_eq!(keycmp(b"B", b"a", false), Less);
        assert_eq!(keycmp(b"B", b"a", true), Greater);
        assert_eq!(keycmp(b"aB", b"Ab", true), Equal);
        // 非 ASCII は大文字・小文字を区別する
        assert_eq!(keycmp("é".as_bytes(), "É".as_bytes(), true), Greater);
    }

    /// 1 回の read で数バイトずつしか返さない入力。
    struct Chunked<'a>(&'a [u8], usize);

    impl Read for Chunked<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.0.len().min(buf.len()).min(self.1);
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }

    fn cfg<'a>(outlist: &'a [OutField]) -> Config<'a> {
        Config {
            print_unpairables: [true, true],
            print_pairables: true,
            empty_filler: Some(b"-"),
            ignore_case: false,
            join_field: [0, 0],
            outlist,
            autoformat: false,
            tab: None,
            eol: b'\n',
            check_order: CheckOrder::Default,
            header: false,
            names: [b"a", b"b"],
        }
    }

    #[test]
    fn small_buffers_keep_sequences() {
        let mut f1 = Vec::new();
        let mut f2 = Vec::new();
        for k in 0..50u32 {
            for r in 0..(k % 4) {
                f1.extend_from_slice(
                    format!("k{k:03} left{r} {}\n", "x".repeat(k as usize)).as_bytes(),
                );
            }
            for r in 0..(k % 3) {
                f2.extend_from_slice(format!("k{k:03}  right{r}\n").as_bytes());
            }
        }
        let outlist = [
            OutField { file: 0, field: 0 },
            OutField { file: 2, field: 1 },
            OutField { file: 1, field: 1 },
        ];
        for c in [cfg(&[]), cfg(&outlist)] {
            let mut want = Vec::new();
            join(
                &c,
                Chunked(&f1, usize::MAX),
                Chunked(&f2, usize::MAX),
                &mut want,
            )
            .unwrap();
            assert!(!want.is_empty());
            for (cap, chunk) in [(1, 1), (3, 7), (16, 5)] {
                let mut got = Vec::new();
                join_with_capacity(&c, Chunked(&f1, chunk), Chunked(&f2, chunk), &mut got, cap)
                    .unwrap();
                assert_eq!(got, want, "cap={cap} chunk={chunk}");
            }
        }
    }
}
