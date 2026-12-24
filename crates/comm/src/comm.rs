//! 2 つのソート済み入力の突き合わせ (GNU comm の `compare_files`)。
//!
//! 入力ごとに大きなバッファに読み込み、行はバッファ内の位置で扱う (行ごとにコピーしない)。
//! 並びの検査に使う直前の 2 行 (GNU の 4 つの `linebuffer` の回転に当たる) は、
//! バッファを詰め直すときだけ別の領域にコピーする。最後の行が区切りで終わらなければ、
//! GNU (`readlinebuffer_delim`) と同じく区切りを補う。
//!
//! `comm - -` のように両方が標準入力の場合は、GNU と同じく 1 つの入力を共有し、
//! それぞれが必要になった順に行を取り出す。
//!
//! 行の比較は常にバイト列の大小 (`memcmp`) で行う。GNU は `LC_COLLATE` が C・POSIX
//! 以外なら `strcoll` を使うが、C.UTF-8 の照合順はバイト順と一致する。

use std::cmp::Ordering;
use std::io::{self, Read, Write};

use fsh_common::safeio::safe_read;
use fsh_common::scan::MaskFinder;
use fsh_common::{is_broken_pipe, IN_BUF_SIZE};

use crate::args::CheckOrder;

/// 突き合わせと出力の設定。
#[derive(Clone, Debug)]
pub struct Config {
    pub only_file_1: bool,
    pub only_file_2: bool,
    pub both: bool,
    pub check_order: CheckOrder,
    pub col_sep: Vec<u8>,
    pub delim: u8,
}

/// 処理を打ち切るエラー。
#[derive(Debug)]
pub enum Error {
    /// 入力 (0 または 1) の読み込みエラー。
    Read(usize, io::Error),
    /// 出力の書き込みエラー。
    Write(io::Error),
    /// 長い行のためのメモリを確保できない (GNU の `xalloc_die`)。
    NoMemory,
    /// `--check-order` で入力 (0 または 1) の並びが崩れていた。
    Disorder(usize),
}

/// 処理の結果。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// FILE1 だけ・FILE2 だけ・両方にある行の数。
    pub totals: [u64; 3],
    /// 並びが崩れている警告を出した。
    pub disorder: bool,
}

/// 1 行。区切りの 1 バイトが内容の直後に続く。
#[derive(Debug, Default)]
enum Line {
    /// 無い (ファイルの終わり、または保持する必要が無い)。
    #[default]
    None,
    /// 入力バッファ内の `start..start + len` (区切りは `start + len`)。
    Buf { start: usize, len: usize },
    /// バッファの詰め直しで別の領域にコピーした行 (末尾が区切り)。
    Own(Vec<u8>),
}

impl Line {
    fn is_none(&self) -> bool {
        matches!(self, Line::None)
    }
}

/// 入力のバッファ。
struct Reader<R> {
    src: R,
    buf: Vec<u8>,
    /// 次の行の開始位置。
    pos: usize,
    /// 読み込んだデータの終わり。`buf` の最後の 1 バイトは区切りを補うために空けておく。
    end: usize,
    /// `pos..scanned` に区切りが無いことを確認済み。
    scanned: usize,
    /// 区切りを探す (`buf[..end]` が変わったら `reset` する)。
    lines: MaskFinder<1>,
    eof: bool,
    /// 通常ファイル以外 (パイプ・端末)。読み込みを待つ前に出力を書き出す。
    interactive: bool,
}

/// 各ファイルの状態。
#[derive(Default)]
struct FileState {
    /// 読み込むバッファ (`readers` の添字)。
    reader: usize,
    /// 現在の行 (GNU の `thisline`)。`None` ならファイルの終わり。
    cur: Line,
    /// 直前の行と、その前の行 (並びの検査に使う)。
    prev: Line,
    prev2: Line,
    /// 並びが崩れている警告を出した (GNU の `issued_disorder_warning`)。
    warned: bool,
}

/// 出力。バッファ内で連続する、前置きの無い行をまとめて書き出す。
struct Out<W: Write> {
    w: W,
    /// 書き出していない入力バッファ内の範囲 (`readers` の添字, 開始, 終わり)。
    span: Option<(usize, usize, usize)>,
    /// 読み込み前の書き出しで起きた失敗 (GNU の `ferror` に当たる)。[`Comm::flush`]
    /// (終了前やエラーの表示の前) で報告する。GNU は読み込みの前に書き出さないため、
    /// 失敗し続ける場合でも、その後の行の書き込みではなく出力のバッファが溢れたときか
    /// 終了前にエラーになる点を合わせている。
    failed: Option<io::Error>,
}

impl<W: Write> Out<W> {
    /// 溜めている範囲を書き出す。
    fn flush_span<R>(&mut self, readers: &[Reader<R>]) -> io::Result<()> {
        if let Some((r, s, e)) = self.span.take() {
            self.w.write_all(&readers[r].buf[s..e])?;
        }
        Ok(())
    }

    /// 入力バッファ `r` の `start..end` (区切りを含む 1 行) を、前置き `prefix` を付けて書く。
    #[inline(always)]
    fn line<R>(
        &mut self,
        readers: &[Reader<R>],
        prefix: &[u8],
        (r, start, end): (usize, usize, usize),
    ) -> io::Result<()> {
        if prefix.is_empty() {
            // 前置きの無い行は、バッファ内で連続していればまとめて出力する
            match &mut self.span {
                Some((sr, _, se)) if *sr == r && *se == start => *se = end,
                _ => {
                    self.flush_span(readers)?;
                    self.span = Some((r, start, end));
                }
            }
            return Ok(());
        }
        self.flush_span(readers)?;
        self.w.write_all(prefix)?;
        self.w.write_all(&readers[r].buf[start..end])
    }
}

/// [`Comm::run_buffered`] での 1 つの入力の状態。行は入力バッファ内の (開始, 長さ) で表す。
struct Cursor<'a> {
    /// 読み込み済みのデータ。
    buf: &'a [u8],
    lines: MaskFinder<1>,
    /// 次の行の開始位置。
    pos: usize,
    cur: (usize, usize),
    prev: (usize, usize),
    prev2: (usize, usize),
    /// 進めた行の数。
    advanced: u64,
}

impl<'a> Cursor<'a> {
    /// 現在の行が入力バッファの中になければ `None`。
    fn new<R>(readers: &'a [Reader<R>], f: &FileState) -> Option<Self> {
        let Line::Buf { start, len } = f.cur else {
            return None;
        };
        let rd = &readers[f.reader];
        Some(Cursor {
            buf: &rd.buf[..rd.end],
            lines: rd.lines.clone(),
            pos: rd.pos,
            cur: (start, len),
            prev: (0, 0),
            prev2: (0, 0),
            advanced: 0,
        })
    }

    fn content(&self, (start, len): (usize, usize)) -> &'a [u8] {
        &self.buf[start..start + len]
    }

    /// 次の行。読み込みが要るなら `None`。
    #[inline(always)]
    fn peek(&mut self) -> Option<(usize, usize)> {
        let stop = self.lines.find_from(self.buf, self.pos)?;
        Some((self.pos, stop - self.pos))
    }

    /// [`Cursor::peek`] で得た行に進む。
    #[inline(always)]
    fn advance(&mut self, next: (usize, usize)) {
        self.prev2 = self.prev;
        self.prev = self.cur;
        self.cur = next;
        self.pos = next.0 + next.1 + 1;
        self.advanced += 1;
    }
}

/// 突き合わせの状態。
pub struct Comm<R, W: Write> {
    cfg: Config,
    readers: Vec<Reader<R>>,
    files: [FileState; 2],
    out: Out<W>,
    /// 対にならない行があった (GNU の `seen_unpairable`)。
    seen_unpairable: bool,
    /// 各列の行の前に付ける区切り。出力しない列は `None`。
    columns: [Option<Vec<u8>>; 3],
    summary: Summary,
    /// 入力バッファの初期サイズ。
    buf_size: usize,
}

fn content<'a, R>(readers: &'a [Reader<R>], reader: usize, line: &'a Line) -> &'a [u8] {
    match line {
        Line::None => &[],
        Line::Buf { start, len } => &readers[reader].buf[*start..*start + *len],
        Line::Own(v) => &v[..v.len() - 1],
    }
}

/// バイト列の大小 (`memcmp` の後に長さで比べる。GNU の比較と同じ)。
///
/// 短い行が多いので、先頭から 8 バイトずつ整数として比べる (`memcmp` の呼び出しを避ける)。
/// 長い行は標準の比較 (`memcmp`) に任せる。
#[inline]
fn compare(a: &[u8], b: &[u8]) -> Ordering {
    const SHORT: usize = 64;
    let n = a.len().min(b.len());
    if n > SHORT {
        return a.cmp(b);
    }
    let mut i = 0;
    while i + 8 <= n {
        let x = u64::from_be_bytes(a[i..i + 8].try_into().expect("8 バイト"));
        let y = u64::from_be_bytes(b[i..i + 8].try_into().expect("8 バイト"));
        if x != y {
            return x.cmp(&y);
        }
        i += 8;
    }
    while i < n {
        if a[i] != b[i] {
            return a[i].cmp(&b[i]);
        }
        i += 1;
    }
    a.len().cmp(&b.len())
}

impl<R: Read, W: Write> Comm<R, W> {
    pub fn new(cfg: Config, out: W) -> Self {
        let sep = &cfg.col_sep;
        let prefix2 = if cfg.only_file_1 {
            sep.clone()
        } else {
            Vec::new()
        };
        let mut prefix3 = prefix2.clone();
        if cfg.only_file_2 {
            prefix3.extend_from_slice(sep);
        }
        let columns = [
            cfg.only_file_1.then(Vec::new),
            cfg.only_file_2.then_some(prefix2),
            cfg.both.then_some(prefix3),
        ];
        Comm {
            cfg,
            readers: Vec::with_capacity(2),
            files: Default::default(),
            out: Out {
                w: out,
                span: None,
                failed: None,
            },
            seen_unpairable: false,
            columns,
            summary: Summary::default(),
            buf_size: IN_BUF_SIZE,
        }
    }

    /// 入力 `i` に新しい入力 `src` を割り当て、最初の行を読む。
    pub fn open(&mut self, i: usize, src: R, interactive: bool) -> Result<(), Error> {
        self.readers.push(Reader {
            src,
            buf: vec![0; self.buf_size],
            pos: 0,
            end: 0,
            scanned: 0,
            lines: MaskFinder::new([self.cfg.delim]),
            eof: false,
            interactive,
        });
        self.files[i].reader = self.readers.len() - 1;
        self.files[i].cur = self.read_line(i)?;
        Ok(())
    }

    /// 入力 1 を入力 0 と同じ入力にし (`comm - -`)、最初の行を読む。
    pub fn share(&mut self) -> Result<(), Error> {
        self.files[1].reader = self.files[0].reader;
        self.files[1].cur = self.read_line(1)?;
        Ok(())
    }

    /// 出力を書き出す (エラーメッセージの前に呼ぶ。GNU の `error` と同じ)。
    pub fn flush(&mut self) -> io::Result<()> {
        if let Some(e) = self.out.failed.take() {
            return Err(e);
        }
        self.flush_span()?;
        self.out.w.flush()
    }

    fn flush_span(&mut self) -> io::Result<()> {
        self.out.flush_span(&self.readers)
    }

    /// 入力 `i` の次の行を読む。
    fn read_line(&mut self, i: usize) -> Result<Line, Error> {
        let r = self.files[i].reader;
        let delim = self.cfg.delim;
        loop {
            let rd = &mut self.readers[r];
            if let Some(stop) = rd.lines.find_from(&rd.buf[..rd.end], rd.scanned) {
                let start = rd.pos;
                rd.pos = stop + 1;
                rd.scanned = rd.pos;
                return Ok(Line::Buf {
                    start,
                    len: stop - start,
                });
            }
            rd.scanned = rd.end;
            if rd.eof {
                if rd.pos == rd.end {
                    return Ok(Line::None);
                }
                // 区切りで終わらない最後の行には区切りを補う (空けておいた 1 バイトに書く)
                let start = rd.pos;
                let len = rd.end - start;
                rd.lines.reset();
                rd.buf[rd.end] = delim;
                rd.end += 1;
                rd.pos = rd.end;
                rd.scanned = rd.end;
                return Ok(Line::Buf { start, len });
            }
            self.fill(r).map_err(|e| match e {
                FillError::Read(e) => Error::Read(i, e),
                FillError::Write(e) => Error::Write(e),
                FillError::NoMemory => Error::NoMemory,
            })?;
        }
    }

    /// バッファ `r` に読み足す。空きが少なければ詰め直し、足りなければ広げる。
    fn fill(&mut self, r: usize) -> Result<(), FillError> {
        let chunk = self.buf_size;
        let (pos, end, len) = {
            let rd = &self.readers[r];
            (rd.pos, rd.end, rd.buf.len())
        };
        // 1 回に読む量の空きが無く、読み終えた部分が未処理の部分以上なら詰め直す
        if pos > 0 && end + 1 + chunk > len && pos >= end - pos {
            self.release(r)?;
            let rd = &mut self.readers[r];
            rd.buf.copy_within(pos..end, 0);
            rd.end -= pos;
            rd.scanned -= pos;
            rd.pos = 0;
        }
        // 長い行ではバッファを広げる。初期化 (ページの確保) は読み込む部分だけにする。
        // 最後の 1 バイトは区切りを補うために空けておく
        let rd = &mut self.readers[r];
        let want = rd.end + 1 + chunk;
        if rd.buf.len() < want {
            // 2 倍にできなければ必要な分だけ広げる
            let extra = want - rd.buf.len();
            rd.buf
                .try_reserve(extra)
                .or_else(|_| rd.buf.try_reserve_exact(extra))
                .map_err(|_| FillError::NoMemory)?;
            rd.buf.resize(want, 0);
        }
        if rd.interactive {
            // GNU は読み込みの前に書き出さないため、失敗 (EPIPE 以外) は覚えておき、
            // 終了前の書き出しのときに報告する (出力が欠けたまま成功させない)
            if let Err(e) = self.flush() {
                if is_broken_pipe(&e) {
                    return Err(FillError::Write(e));
                }
                self.out.failed.get_or_insert(e);
            }
        }
        let rd = &mut self.readers[r];
        rd.lines.reset();
        let limit = rd.buf.len() - 1;
        match safe_read(&mut rd.src, &mut rd.buf[rd.end..limit]) {
            Ok(0) => {
                rd.eof = true;
                Ok(())
            }
            Ok(n) => {
                rd.end += n;
                Ok(())
            }
            Err(e) => Err(FillError::Read(e)),
        }
    }

    /// バッファ `r` を詰め直す前に、その中を指している出力と行を移す。
    fn release(&mut self, r: usize) -> Result<(), FillError> {
        if self.out.span.is_some_and(|(sr, _, _)| sr == r) {
            self.flush_span().map_err(FillError::Write)?;
        }
        let readers = &self.readers;
        for f in self.files.iter_mut().filter(|f| f.reader == r) {
            for line in [&mut f.cur, &mut f.prev, &mut f.prev2] {
                if let Line::Buf { start, len } = *line {
                    let mut own = Vec::new();
                    own.try_reserve_exact(len + 1)
                        .map_err(|_| FillError::NoMemory)?;
                    own.extend_from_slice(&readers[r].buf[start..=start + len]);
                    *line = Line::Own(own);
                }
            }
        }
        Ok(())
    }

    /// 入力 `i` の現在の行を列 `class` (1・2・3) に出力する (GNU の `writeline`)。
    fn write_line(&mut self, i: usize, class: usize) -> io::Result<()> {
        let Some(prefix) = &self.columns[class - 1] else {
            return Ok(());
        };
        let r = self.files[i].reader;
        match &self.files[i].cur {
            Line::Buf { start, len } => {
                let span = (r, *start, *start + *len + 1);
                self.out.line(&self.readers, prefix, span)
            }
            Line::Own(v) => {
                self.out.flush_span(&self.readers)?;
                self.out.w.write_all(prefix)?;
                self.out.w.write_all(v)
            }
            Line::None => Ok(()),
        }
    }

    /// 並びの検査をするか (GNU の `check_order` の条件)。
    fn checks(&self, i: usize) -> bool {
        !self.files[i].warned && self.checks_when(self.seen_unpairable)
    }

    /// 対にならない行の有無が `seen_unpairable` のとき、並びの検査をするか。
    fn checks_when(&self, seen_unpairable: bool) -> bool {
        match self.cfg.check_order {
            CheckOrder::Disabled => false,
            CheckOrder::Enabled => true,
            CheckOrder::Default => seen_unpairable,
        }
    }

    /// 並びの検査に直前の行を使う可能性があるか。
    fn keeps_history(&self, i: usize) -> bool {
        !self.files[i].warned && self.cfg.check_order != CheckOrder::Disabled
    }

    /// 入力 `i` の `a` と `b` の並びを検査する (GNU の `check_order`)。
    fn check_order(&mut self, i: usize, a: &Line, b: &Line) -> Result<(), Error> {
        if !self.checks(i) {
            return Ok(());
        }
        let r = self.files[i].reader;
        if compare(content(&self.readers, r, a), content(&self.readers, r, b)) == Ordering::Greater
        {
            if self.cfg.check_order == CheckOrder::Enabled {
                // 出力の書き出しとエラーの表示は呼び出し側で行う
                return Err(Error::Disorder(i));
            }
            let flushed = self.flush();
            if let Err(e) = &flushed {
                if is_broken_pipe(e) {
                    return flushed.map_err(Error::Write);
                }
            }
            fsh_common::report_error(
                crate::PROG,
                format_args!("file {} is not in sorted order", i + 1),
            );
            // 書き出せなかった場合、GNU は警告の後の書き込みで `write error` になる
            flushed.map_err(Error::Write)?;
            self.files[i].warned = true;
            self.summary.disorder = true;
        }
        Ok(())
    }

    /// 入力 `i` を次の行に進める。
    fn advance(&mut self, i: usize) -> Result<(), Error> {
        let keep = self.keeps_history(i);
        let f = &mut self.files[i];
        let cur = std::mem::take(&mut f.cur);
        if keep {
            f.prev2 = std::mem::replace(&mut f.prev, cur);
        } else {
            f.prev = Line::None;
            f.prev2 = Line::None;
        }
        let next = self.read_line(i)?;
        if next.is_none() {
            // ファイルの終わりでは、対にならない行が後から見つかった場合に備えて
            // 最後の 2 行を検査し直す
            let f = &mut self.files[i];
            let (a, b) = (std::mem::take(&mut f.prev2), std::mem::take(&mut f.prev));
            if !a.is_none() {
                self.check_order(i, &a, &b)?;
            }
        } else {
            let prev = std::mem::take(&mut self.files[i].prev);
            if keep {
                self.check_order(i, &prev, &next)?;
            }
            self.files[i].prev = prev;
            self.files[i].cur = next;
        }
        Ok(())
    }

    /// 2 つの入力を突き合わせて出力する。出力の一部はバッファに残る ([`Comm::flush`])。
    pub fn run(&mut self) -> Result<Summary, Error> {
        self.run_inner()?;
        self.flush_span().map_err(Error::Write)?;
        Ok(std::mem::take(&mut self.summary))
    }

    /// 読み込みも並びの警告も要らない間、[`Comm::run_inner`] の本体と同じ突き合わせを進める。
    ///
    /// 行ごとに [`Line`] を入れ替えずに位置だけを進めるので、短い行ではこちらが速い。続きの
    /// 行がバッファに無い場合と並びが崩れている場合は、その行の処理を始める前に戻る。
    #[inline(never)]
    fn run_buffered(&mut self) -> Result<(), Error> {
        let [ra, rb] = [self.files[0].reader, self.files[1].reader];
        if ra == rb {
            return Ok(());
        }
        let (Some(mut a), Some(mut b)) = (
            Cursor::new(&self.readers, &self.files[0]),
            Cursor::new(&self.readers, &self.files[1]),
        ) else {
            return Ok(());
        };
        // 対にならない行が無い間・ある場合に、並びの検査をするか
        let checks = [self.checks_when(false), self.checks_when(true)];
        let (check_a, check_b) = (!self.files[0].warned, !self.files[1].warned);
        let mut seen = self.seen_unpairable;
        let mut totals = self.summary.totals;
        loop {
            let order = compare(a.content(a.cur), b.content(b.cur));
            let check = checks[usize::from(seen || order != Ordering::Equal)];
            let mut next_a = None;
            if order != Ordering::Greater {
                next_a = a.peek();
                let Some(next) = next_a else { break };
                if check
                    && check_a
                    && compare(a.content(a.cur), a.content(next)) == Ordering::Greater
                {
                    break;
                }
            }
            let mut next_b = None;
            if order != Ordering::Less {
                next_b = b.peek();
                let Some(next) = next_b else { break };
                if check
                    && check_b
                    && compare(b.content(b.cur), b.content(next)) == Ordering::Greater
                {
                    break;
                }
            }
            seen |= order != Ordering::Equal;
            let (column, r, (start, len)) = match order {
                Ordering::Less => (0, ra, a.cur),
                Ordering::Greater => (1, rb, b.cur),
                Ordering::Equal => (2, rb, b.cur),
            };
            totals[column] += 1;
            if let Some(prefix) = &self.columns[column] {
                self.out
                    .line(&self.readers, prefix, (r, start, start + len + 1))
                    .map_err(Error::Write)?;
            }
            if let Some(next) = next_a {
                a.advance(next);
            }
            if let Some(next) = next_b {
                b.advance(next);
            }
        }
        self.seen_unpairable = seen;
        self.summary.totals = totals;
        let ends = [a, b].map(|c| (c.pos, c.cur, c.prev, c.prev2, c.advanced));
        for (i, (pos, cur, prev, prev2, advanced)) in ends.into_iter().enumerate() {
            if advanced == 0 {
                continue;
            }
            let keep = self.keeps_history(i);
            let f = &mut self.files[i];
            let line = |(start, len)| Line::Buf { start, len };
            f.cur = line(cur);
            f.prev2 = match advanced {
                _ if !keep => Line::None,
                1 => std::mem::take(&mut f.prev),
                _ => line(prev2),
            };
            f.prev = if keep { line(prev) } else { Line::None };
            let rd = &mut self.readers[f.reader];
            rd.pos = pos;
            rd.scanned = pos;
        }
        Ok(())
    }

    fn run_inner(&mut self) -> Result<(), Error> {
        loop {
            self.run_buffered()?;
            let order = match (&self.files[0].cur, &self.files[1].cur) {
                (Line::None, Line::None) => return Ok(()),
                (Line::None, _) => Ordering::Greater,
                (_, Line::None) => Ordering::Less,
                (a, b) => {
                    let a = content(&self.readers, self.files[0].reader, a);
                    let b = content(&self.readers, self.files[1].reader, b);
                    compare(a, b)
                }
            };
            match order {
                Ordering::Equal => {
                    self.summary.totals[2] += 1;
                    self.write_line(1, 3).map_err(Error::Write)?;
                }
                Ordering::Less => {
                    self.seen_unpairable = true;
                    self.summary.totals[0] += 1;
                    self.write_line(0, 1).map_err(Error::Write)?;
                }
                Ordering::Greater => {
                    self.seen_unpairable = true;
                    self.summary.totals[1] += 1;
                    self.write_line(1, 2).map_err(Error::Write)?;
                }
            }
            if order != Ordering::Greater {
                self.advance(0)?;
            }
            if order != Ordering::Less {
                self.advance(1)?;
            }
        }
    }

    /// 書き込み先 (要約の出力に使う)。
    pub fn output(&mut self) -> &mut W {
        &mut self.out.w
    }
}

enum FillError {
    Read(io::Error),
    Write(io::Error),
    NoMemory,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 指定した長さずつしか返さない入力。
    struct Chunked<'a> {
        data: &'a [u8],
        chunk: usize,
    }

    impl Read for Chunked<'_> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let n = self.data.len().min(self.chunk).min(out.len());
            out[..n].copy_from_slice(&self.data[..n]);
            self.data = &self.data[n..];
            Ok(n)
        }
    }

    fn cfg() -> Config {
        Config {
            only_file_1: true,
            only_file_2: true,
            both: true,
            check_order: CheckOrder::Default,
            col_sep: b"\t".to_vec(),
            delim: b'\n',
        }
    }

    fn run(
        c: &Config,
        a: &[u8],
        b: Option<&[u8]>,
        chunk: usize,
        buf: usize,
    ) -> (Vec<u8>, Result<Summary, String>) {
        let mut comm = Comm::new(c.clone(), Vec::new());
        comm.buf_size = buf;
        let mut res = comm.open(0, Chunked { data: a, chunk }, false);
        if res.is_ok() {
            res = match b {
                Some(b) => comm.open(1, Chunked { data: b, chunk }, false),
                None => comm.share(),
            };
        }
        let res = res.and_then(|()| comm.run());
        comm.flush().unwrap();
        (comm.out.w, res.map_err(|e| format!("{e:?}")))
    }

    /// 単純な実装 (並びの検査は除く)。
    fn naive(c: &Config, a: &[u8], b: &[u8]) -> Vec<u8> {
        let split = |d: &[u8]| -> Vec<Vec<u8>> {
            let mut v: Vec<Vec<u8>> = d.split(|&x| x == c.delim).map(<[u8]>::to_vec).collect();
            if v.last().is_some_and(Vec::is_empty) {
                v.pop();
            }
            v
        };
        let (a, b) = (split(a), split(b));
        let (mut i, mut j) = (0, 0);
        let mut out = Vec::new();
        while i < a.len() || j < b.len() {
            let order = if i == a.len() {
                Ordering::Greater
            } else if j == b.len() {
                Ordering::Less
            } else {
                a[i].cmp(&b[j])
            };
            let (line, prefix, show) = match order {
                Ordering::Less => (&a[i], 0, c.only_file_1),
                Ordering::Greater => (&b[j], usize::from(c.only_file_1), c.only_file_2),
                Ordering::Equal => (
                    &b[j],
                    usize::from(c.only_file_1) + usize::from(c.only_file_2),
                    c.both,
                ),
            };
            if show {
                for _ in 0..prefix {
                    out.extend_from_slice(&c.col_sep);
                }
                out.extend_from_slice(line);
                out.push(c.delim);
            }
            if order != Ordering::Greater {
                i += 1;
            }
            if order != Ordering::Less {
                j += 1;
            }
        }
        out
    }

    /// 疑似乱数でソート済みの入力を作る。
    fn sorted_input(seed: &mut u64, n: usize, long: bool) -> Vec<u8> {
        let mut lines: Vec<Vec<u8>> = (0..n)
            .map(|_| {
                *seed ^= *seed << 13;
                *seed ^= *seed >> 7;
                *seed ^= *seed << 17;
                let len = if long { *seed % 40 } else { *seed % 4 } as usize;
                (0..len)
                    .map(|k| b"ab\0c"[(seed.rotate_right(k as u32 * 2) % 4) as usize])
                    .collect()
            })
            .collect();
        lines.sort();
        lines.dedup();
        let mut data = lines.join(&b'\n');
        if *seed % 2 == 0 {
            data.push(b'\n');
        }
        data
    }

    #[test]
    fn small_buffers_match_naive() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        for round in 0..200 {
            let long = round % 3 == 0;
            let a = sorted_input(&mut seed, 30, long);
            let b = sorted_input(&mut seed, 30, long);
            let mut c = cfg();
            c.only_file_1 = round % 2 == 0;
            c.both = round % 5 != 0;
            c.col_sep = if round % 7 == 0 {
                Vec::new()
            } else {
                b"::".to_vec()
            };
            let expected = naive(&c, &a, &b);
            for (chunk, buf) in [(1, 2), (3, 4), (7, 16), (1000, 64), (1 << 20, IN_BUF_SIZE)] {
                let (out, res) = run(&c, &a, Some(&b), chunk, buf);
                assert!(res.is_ok(), "{res:?}");
                assert_eq!(out, expected, "{round} {chunk} {buf}");
            }
        }
    }

    #[test]
    fn compare_matches_slice_order() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        for _ in 0..20000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let len_a = (seed % 80) as usize;
            let len_b = ((seed >> 8) % 80) as usize;
            let a: Vec<u8> = (0..len_a)
                .map(|k| [0, b'a', 0xff][(k * 7 + 1) % 3])
                .collect();
            let mut b: Vec<u8> = a
                .iter()
                .copied()
                .chain(std::iter::repeat(b'a'))
                .take(len_b)
                .collect();
            if len_b > 0 && seed % 3 == 0 {
                let k = ((seed >> 16) as usize) % len_b;
                b[k] = (seed >> 24) as u8;
            }
            assert_eq!(compare(&a, &b), a.cmp(&b), "{a:?} {b:?}");
            assert_eq!(compare(&b, &a), b.cmp(&a), "{a:?} {b:?}");
        }
    }

    /// `fail_at` 回目の `write` だけ失敗する出力。
    struct FailOnce {
        data: Vec<u8>,
        calls: usize,
        fail_at: usize,
    }

    impl Write for FailOnce {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.calls += 1;
            if self.calls == self.fail_at {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            self.data.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn write_failure_before_read_is_not_lost() {
        // 長い行を含む入力をパイプから読む (読み込みの前に書き出す)
        let mut a = Vec::new();
        for k in 0..40 {
            a.extend(std::iter::repeat_n(b'a' + (k % 26) as u8, 1000 * k + 1));
            a.push(b'\n');
        }
        let mut lines: Vec<&[u8]> = a.split(|&c| c == b'\n').filter(|l| !l.is_empty()).collect();
        lines.sort();
        let a = lines.iter().fold(Vec::new(), |mut v, l| {
            v.extend_from_slice(l);
            v.push(b'\n');
            v
        });
        let mut failures = 0;
        for fail_at in 1..30 {
            let out = FailOnce {
                data: Vec::new(),
                calls: 0,
                fail_at,
            };
            let mut c = cfg();
            c.check_order = CheckOrder::Disabled;
            let mut comm = Comm::new(c, io::BufWriter::with_capacity(4096, out));
            comm.buf_size = 7000;
            let res = comm
                .open(
                    0,
                    Chunked {
                        data: &a,
                        chunk: 7000,
                    },
                    true,
                )
                .and_then(|()| {
                    comm.open(
                        1,
                        Chunked {
                            data: b"",
                            chunk: 1,
                        },
                        true,
                    )
                })
                .and_then(|()| comm.run().map(|_| ()))
                .and_then(|()| comm.flush().map_err(Error::Write));
            let written = comm.out.w.get_ref().data.len();
            // 失敗した場合はエラーになり、成功した場合は出力が欠けない
            match res {
                Err(Error::Write(e)) => {
                    assert_eq!(e.kind(), io::ErrorKind::WouldBlock);
                    if written < a.len() {
                        failures += 1;
                    }
                }
                Ok(()) => assert_eq!(written, a.len(), "{fail_at}"),
                Err(e) => panic!("{e:?}"),
            }
        }
        // 出力が欠けてエラーになる場合を含んでいる
        assert!(failures > 0);
    }

    #[test]
    fn shared_input_takes_lines_in_turn() {
        let c = cfg();
        for (chunk, buf) in [(1, 2), (3, 8), (1 << 20, IN_BUF_SIZE)] {
            let (out, res) = run(&c, b"1\n2\n3\n4\n5", None, chunk, buf);
            assert_eq!(out, b"1\n\t2\n3\n\t4\n5\n");
            assert_eq!(res.unwrap().totals, [3, 2, 0]);
        }
    }

    #[test]
    fn disorder_is_reported_once_per_file() {
        let mut c = cfg();
        // 対になる行だけなら既定では検査しない
        let (_, res) = run(&c, b"b\na\n", Some(b"b\na\n"), 1, 2);
        assert!(!res.unwrap().disorder);
        // 対にならない行が後から見つかった場合も、ファイルの終わりで最後の 2 行を検査する
        let (out, res) = run(&c, b"b\na\n", Some(b"b\nz\n"), 1, 2);
        assert_eq!(out, b"\t\tb\na\n\tz\n");
        assert!(res.unwrap().disorder);
        c.check_order = CheckOrder::Enabled;
        let (out, res) = run(&c, b"a\nc\nb\n", Some(b"a\nc\nb\n"), 3, 4);
        assert_eq!(out, b"\t\ta\n\t\tc\n");
        assert_eq!(res.unwrap_err(), "Disorder(0)");
        c.check_order = CheckOrder::Disabled;
        let (_, res) = run(&c, b"b\na\n", Some(b"c\n"), 1, 2);
        assert!(!res.unwrap().disorder);
    }

    /// 並びが崩れた入力でも、バッファの大きさ (`run_buffered` で進む範囲) によらず同じ結果に
    /// なる。`chunk` と `buf` が最小のときは常に 1 行ずつ処理する。
    #[test]
    fn unsorted_inputs_do_not_depend_on_buffering() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut disorders = 0;
        for round in 0..300 {
            let mut a = sorted_input(&mut seed, 40, round % 3 == 0);
            let mut b = sorted_input(&mut seed, 40, round % 3 == 0);
            if round % 4 != 0 {
                a.extend_from_slice(b"\nb\na");
            }
            if round % 5 != 0 {
                b.extend_from_slice(b"\nc\nb\nb\n");
            }
            for check_order in [
                CheckOrder::Default,
                CheckOrder::Enabled,
                CheckOrder::Disabled,
            ] {
                let mut c = cfg();
                c.check_order = check_order;
                c.both = round % 2 == 0;
                let want = run(&c, &a, Some(&b), 1, 2);
                disorders += usize::from(!matches!(&want.1, Ok(s) if !s.disorder));
                for (chunk, buf) in [(7, 16), (1000, 64), (1 << 20, IN_BUF_SIZE)] {
                    assert_eq!(run(&c, &a, Some(&b), chunk, buf), want, "{round} {buf}");
                }
            }
        }
        assert!(disorders > 100);
    }

    #[test]
    fn zero_terminated_and_missing_final_delimiter() {
        let mut c = cfg();
        c.delim = 0;
        c.only_file_2 = false;
        let (out, res) = run(&c, b"a\0b\nc\0d", Some(b"b\nc\0d\0"), 1, 2);
        assert_eq!(out, b"a\0\tb\nc\0\td\0");
        assert_eq!(res.unwrap().totals, [1, 0, 2]);
    }
}
