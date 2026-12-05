//! 段落の整形 (GNU coreutils 9.4 の fmt.c の移植)。
//!
//! 入力の読み方 (段落・語・文末の判定、タブの桁)、改行位置の選び方 (`fmt_paragraph` の
//! 動的計画法とコスト)、長い段落の途中での書き出し (`flush_paragraph`)、出力 (空白をタブに
//! 戻す処理) は GNU と同じ手順・同じ固定長のバッファ (語 1000 個・5000 バイト) で行う。
//! 出力がバイト単位で一致するよう、GNU の大域変数は [`Fmt`] のフィールドに、ポインタは
//! バッファの添字にそのまま置き換えている。
//!
//! GNU は 1 バイトずつ `getc` で読む。本実装は読み込みバッファの上で、語の本体と段落に
//! 入らない行の残りをまとめて読み飛ばす ([`Fmt::scan_word`]・[`Fmt::copy_rest`])。
//!
//! GNU 9.4 の fmt はマルチバイト文字を扱わず、1 バイトを 1 桁と数える。空白は C ロケールの
//! `isspace`、句読点は `ispunct` (C・UTF-8 ロケールではどちらも ASCII の範囲だけ)。

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};

use crate::args::Options;
use crate::out::{Out, SLACK};

/// コスト (GNU の `COST`。64 ビットの `long int`)。
type Cost = i64;

const MAXCOST: Cost = Cost::MAX;

// コストの計算は、桁の差が極端に大きい入力 (数千万個のタブのインデント等) ではあふれる。
// GNU でも結果が定まらない (`SHORT_COST` の `(n) * 10` が `int` であふれる) 範囲なので、
// debug ビルドでもパニックしないよう、あふれは巻き戻す (`wrapping_*`)。

/// GNU の `EQUIV(n)`。
const fn equiv(n: i64) -> Cost {
    n.wrapping_mul(n)
}

/// 目標の幅より `n` 桁短い (長い) 行のコスト (GNU の `SHORT_COST`)。
const fn short_cost(n: i64) -> Cost {
    equiv(n.wrapping_mul(10))
}

/// 隣り合う行の長さの差のコスト (GNU の `RAGGED_COST`)。
const fn ragged_cost(n: i64) -> Cost {
    short_cost(n) / 2
}

/// 1 行あたりの基本のコスト。
const LINE_COST: Cost = equiv(70);

/// 長さ `n` の文の最初の語の後ろで改行するコスト。
const fn widow_cost(n: i64) -> Cost {
    equiv(200) / (n + 2)
}

/// 長さ `n` の文の最後の語の前で改行するコスト。
const fn orphan_cost(n: i64) -> Cost {
    equiv(150) / (n + 2)
}

/// 文末で改行するボーナス。
const SENTENCE_BONUS: Cost = equiv(50);
/// 文末でないピリオドの後ろで改行するコスト。
const NOBREAK_COST: Cost = equiv(600);
/// 開き括弧の前で改行するボーナス。
const PAREN_BONUS: Cost = equiv(40);
/// その他の句読点の後ろで改行するボーナス。
const PUNCT_BONUS: Cost = equiv(40);
/// 長い段落を 1 行後ろで分けることへの加点。
const LINE_CREDIT: Cost = equiv(3);

/// 段落のバッファの語数 (GNU の `MAXWORDS`)。
const MAXWORDS: usize = 1000;
/// 段落のバッファのバイト数 (GNU の `MAXCHARS`)。
const MAXCHARS: usize = 5000;

/// タブの間隔。
const TABWIDTH: i64 = 8;
/// 最初の行だけの段落で使う 2 行目のインデント (GNU の `DEF_INDENT`)。
const DEF_INDENT: i64 = 3;

/// 入力の終わり (`getc` の `EOF`)。
const EOF: i32 = -1;

/// 読み込みバッファの大きさ。
const BUF_SIZE: usize = fsh_common::IN_BUF_SIZE;

/// `c_isspace`。
#[inline(always)]
fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// [`is_space`] の `i32` 版 (`EOF` は偽)。
#[inline(always)]
fn is_space_c(c: i32) -> bool {
    (0..=255).contains(&c) && is_space(c as u8)
}

/// GNU の `isopen`。`strchr` は NUL を探すと文字列の終わりを返すため、NUL も含む。
fn is_open(c: u8) -> bool {
    matches!(c, b'(' | b'[' | b'\'' | b'`' | b'"' | 0)
}

/// GNU の `isclose` (NUL を含む)。
fn is_close(c: u8) -> bool {
    matches!(c, b')' | b']' | b'\'' | b'"' | 0)
}

/// GNU の `isperiod` (NUL を含む)。
fn is_period(c: u8) -> bool {
    matches!(c, b'.' | b'?' | b'!' | 0)
}

/// 語 (GNU の `struct Word`)。
///
/// 改行位置の選択で段落の語を何度もたどるため、GNU と同じく 32 ビットの整数で持ち、
/// 1 語を 32 バイトにしている (語 1000 個が L1 キャッシュに収まる)。長さ・空白の幅・行の
/// 長さは GNU でも `int`。
#[derive(Clone, Copy, Default)]
struct Word {
    /// ここから始まる段落の最良のコスト。
    best_cost: Cost,
    /// 本文の段落のバッファでの位置。
    text: u32,
    length: i32,
    /// 後ろの空白の幅。
    space: i32,
    /// ここから始まる最良の行の長さ。
    line_length: i32,
    /// 最良のコストになる次の改行位置 (語の添字)。
    next_break: u32,
    /// 開き括弧で始まる。
    paren: bool,
    /// `[.?!][])"']*` で終わる。
    period: bool,
    /// 句読点で終わる。
    punct: bool,
    /// 文末。
    is_final: bool,
}

/// 空白 (`c_isspace`) の候補 (0x21 未満のバイト) がある 8 バイトの位置の最下位ビットが立つ
/// 値を返す。最初の候補より上位のビットは誤りを含みうるが、最下位のビットは正しい。
#[inline(always)]
fn below_0x21(x: u64) -> u64 {
    const ONES: u64 = 0x0101_0101_0101_0101;
    x.wrapping_sub(ONES * 0x21) & !x & (ONES * 0x80)
}

/// `src[..limit]` の空白でないバイトの並びを `dst` に写し、その長さを返す。
/// `src` と `dst` は `limit + SLACK` バイト以上あり、`dst` の `limit` より後ろは
/// 書き換えてよい。
#[inline(always)]
fn copy_word(src: &[u8], dst: &mut [u8], limit: usize) -> usize {
    let mut i = 0;
    // 8 バイトずつ写しながら、0x21 未満のバイトを探す
    while i + 8 <= limit {
        let chunk: [u8; 8] = src[i..i + 8].try_into().unwrap();
        dst[i..i + 8].copy_from_slice(&chunk);
        let m = below_0x21(u64::from_le_bytes(chunk));
        if m != 0 {
            let j = i + (m.trailing_zeros() / 8) as usize;
            if is_space(src[j]) {
                return j;
            }
            // 空白でない制御文字。そのバイトの次から続ける
            i = j + 1;
            continue;
        }
        i += 8;
    }
    while i < limit {
        let b = src[i];
        if is_space(b) {
            return i;
        }
        dst[i] = b;
        i += 1;
    }
    limit
}

/// 1 ファイルの結果。
pub enum Outcome {
    /// 正常に読めた。
    Ok,
    /// 開けなかった。
    Open(io::Error),
    /// 読み込みエラー (GNU は `read error` とだけ表示する)。
    Read,
}

/// 整形の状態 (GNU の大域変数)。ファイルをまたいで引き継ぐ。
pub struct Fmt<'a> {
    opts: &'a Options,
    /// 接頭辞の前後の空白を除いた長さ。
    prefix_length: i64,
    out: &'a mut Out,

    // 入力
    file: Option<File>,
    buf: Vec<u8>,
    pos: usize,
    end: usize,
    /// 入力の終わり (かエラー) に達した。
    at_end: bool,
    read_error: bool,
    /// 通常ファイル以外 (読む前に出力を書き出す)。
    interactive: bool,

    /// 最後に読んだ文字の開始桁。
    in_column: i64,
    /// 次に出力する文字の開始桁。
    out_column: i64,
    parabuf: Vec<u8>,
    /// `parabuf` の使っていない部分の先頭。
    wptr: usize,
    word: Vec<Word>,
    /// 最後の完全な語の次の位置。
    word_limit: usize,
    /// 入力にタブがあった (出力の空白をタブにできる)。
    tabs: bool,
    /// 段落の各行の接頭辞の前の空白。
    prefix_indent: i64,
    /// 段落の最初の行のインデント。
    first_indent: i64,
    /// 段落の 2 行目以降のインデント。
    other_indent: i64,
    /// 最後に読んだ文字。
    next_char: i32,
    /// 段落の次の行の接頭辞の前の空白。
    next_prefix_indent: i64,
    /// 0 でなければ、段落で最後に出力した行の長さ。
    last_line_length: i64,
}

impl<'a> Fmt<'a> {
    pub fn new(opts: &'a Options, out: &'a mut Out) -> Self {
        Fmt {
            opts,
            prefix_length: opts.prefix.len() as i64,
            out,
            file: None,
            buf: vec![0; BUF_SIZE + SLACK],
            pos: 0,
            end: 0,
            at_end: false,
            read_error: false,
            interactive: false,
            in_column: 0,
            out_column: 0,
            parabuf: vec![0; MAXCHARS + SLACK],
            wptr: 0,
            word: vec![Word::default(); MAXWORDS],
            word_limit: 0,
            tabs: false,
            prefix_indent: 0,
            first_indent: 0,
            other_indent: 0,
            next_char: 0,
            next_prefix_indent: 0,
            last_line_length: 0,
        }
    }

    /// 書き込みエラーが起きたか。
    pub fn write_failed(&self) -> bool {
        self.out.failed()
    }

    /// エラーメッセージを表示する (溜めた出力を先に書き出す)。
    pub fn report_error(&mut self, msg: &str) {
        self.out.report_error(msg);
    }

    /// `name` (`-` は標準入力) を整形して出力する (GNU の `fmt`)。
    pub fn fmt_file(&mut self, name: &OsStr) -> Outcome {
        let file = match open(name) {
            Ok(f) => f,
            Err(e) => return Outcome::Open(e),
        };
        self.interactive = !file
            .as_ref()
            .is_some_and(|f| matches!(fsh_common::regular_file_metadata(f), Ok(Some(_))));
        self.read_error = file.is_none();
        self.at_end = file.is_none();
        self.file = file;
        self.pos = 0;
        self.end = 0;

        self.tabs = false;
        self.other_indent = 0;
        self.next_char = self.get_prefix();
        while self.get_paragraph() {
            self.fmt_paragraph();
            self.put_paragraph(self.word_limit);
        }
        self.file = None;
        if self.read_error {
            Outcome::Read
        } else {
            Outcome::Ok
        }
    }

    // ---- 入力 ----

    /// 1 バイト読む (GNU の `getc`)。
    #[inline(always)]
    fn getc(&mut self) -> i32 {
        if self.pos < self.end {
            let c = self.buf[self.pos];
            self.pos += 1;
            i32::from(c)
        } else {
            self.refill()
        }
    }

    /// バッファを読み足して 1 バイト読む。入力の終わり・読み込みエラー・書き込みエラーの
    /// 後は `EOF` を返す。
    #[cold]
    #[inline(never)]
    fn refill(&mut self) -> i32 {
        if !self.fill() {
            return EOF;
        }
        let c = self.buf[self.pos];
        self.pos += 1;
        i32::from(c)
    }

    /// バッファが空なら読み足す。読めるデータがあれば真。
    fn fill(&mut self) -> bool {
        if self.pos < self.end {
            return true;
        }
        if self.at_end || self.out.failed() {
            return false;
        }
        if self.interactive {
            self.out.flush();
        }
        let Some(file) = self.file.as_mut() else {
            return false;
        };
        loop {
            match file.read(&mut self.buf[..BUF_SIZE]) {
                Ok(0) => break,
                Ok(n) => {
                    self.pos = 0;
                    self.end = n;
                    return true;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => {
                    self.read_error = true;
                    break;
                }
            }
        }
        self.at_end = true;
        false
    }

    // ---- 段落の読み込み ----

    /// GNU の `set_other_indent`。
    fn set_other_indent(&mut self, same_paragraph: bool) {
        let o = self.opts;
        if o.split {
            self.other_indent = self.first_indent;
        } else if o.crown {
            self.other_indent = if same_paragraph {
                self.in_column
            } else {
                self.first_indent
            };
        } else if o.tagged {
            if same_paragraph && self.in_column != self.first_indent {
                self.other_indent = self.in_column;
            } else if self.other_indent == self.first_indent {
                self.other_indent = if self.first_indent == 0 {
                    DEF_INDENT
                } else {
                    0
                };
            }
        } else {
            self.other_indent = self.first_indent;
        }
    }

    /// 段落を 1 つ読む (GNU の `get_paragraph`)。段落の前に入力が終われば偽。
    fn get_paragraph(&mut self) -> bool {
        self.last_line_length = 0;
        let mut c = self.next_char;

        // 空行と接頭辞の無い行はそのまま出力する
        while c == i32::from(b'\n')
            || c == EOF
            || self.next_prefix_indent < self.opts.prefix_lead_space
            || self.in_column < self.next_prefix_indent + self.opts.prefix_full_length
        {
            c = self.copy_rest(c);
            if c == EOF {
                self.next_char = EOF;
                return false;
            }
            self.out.push(b'\n');
            c = self.get_prefix();
        }

        self.prefix_indent = self.next_prefix_indent;
        self.first_indent = self.in_column;
        self.wptr = 0;
        self.word_limit = 0;
        c = self.get_line(c);
        let same = self.same_para(c);
        self.set_other_indent(same);

        let o = self.opts;
        if o.split {
            // 1 行で 1 段落
        } else if o.crown {
            if self.same_para(c) {
                loop {
                    c = self.get_line(c);
                    if !(self.same_para(c) && self.in_column == self.other_indent) {
                        break;
                    }
                }
            }
        } else if o.tagged {
            if self.same_para(c) && self.in_column != self.first_indent {
                loop {
                    c = self.get_line(c);
                    if !(self.same_para(c) && self.in_column == self.other_indent) {
                        break;
                    }
                }
            }
        } else {
            while self.same_para(c) && self.in_column == self.other_indent {
                c = self.get_line(c);
            }
        }

        let last = &mut self.word[self.word_limit - 1];
        last.period = true;
        last.is_final = true;
        self.next_char = c;
        true
    }

    /// 接頭辞が合わない行か空行を出力する (GNU の `copy_rest`)。`c` は接頭辞と合わなかった
    /// 文字か、`\n` か `EOF`。行を終えた文字 (`\n` か `EOF`) を返す。
    fn copy_rest(&mut self, mut c: i32) -> i32 {
        self.out_column = 0;
        let nl = i32::from(b'\n');
        if self.in_column > self.next_prefix_indent || (c != nl && c != EOF) {
            self.put_space(self.next_prefix_indent);
            let opts = self.opts;
            let mut s = opts.prefix.iter();
            while self.out_column != self.in_column {
                let Some(&b) = s.next() else { break };
                self.out.push(b);
                self.out_column += 1;
            }
            if c != EOF && c != nl {
                self.put_space(self.in_column - self.out_column);
            }
            if c == EOF && self.in_column >= self.next_prefix_indent + self.prefix_length {
                self.out.push(b'\n');
            }
        }
        if c == nl || c == EOF {
            return c;
        }
        self.out.push(c as u8);
        // 行の残りをまとめて書き出す
        loop {
            if !self.fill() {
                return EOF;
            }
            let avail = &self.buf[self.pos..self.end];
            match avail.iter().position(|&b| b == b'\n') {
                Some(n) => {
                    self.out.write(&avail[..n]);
                    self.pos += n + 1;
                    c = nl;
                    return c;
                }
                None => {
                    self.out.write(avail);
                    self.pos = self.end;
                }
            }
        }
    }

    /// GNU の `same_para`。
    fn same_para(&self, c: i32) -> bool {
        self.next_prefix_indent == self.prefix_indent
            && self.in_column >= self.next_prefix_indent + self.opts.prefix_full_length
            && c != i32::from(b'\n')
            && c != EOF
    }

    /// 1 行を語に分ける (GNU の `get_line`)。`c` は接頭辞の後の最初の空白でない文字。
    /// 次の行の最初の空白でない文字を返す。
    fn get_line(&mut self, mut c: i32) -> i32 {
        let nl = i32::from(b'\n');
        let end_of_word = MAXWORDS - 2;
        loop {
            // 語
            let wl = self.word_limit;
            self.word[wl].text = self.wptr as u32;
            c = self.scan_word(c);
            // `flush_paragraph` で語の位置が変わっている場合がある
            let wl = self.word_limit;
            let length = self.wptr - self.word[wl].text as usize;
            self.word[wl].length = length as i32;
            self.in_column += length as i64;
            self.check_punctuation(wl);

            // 語の間の空白
            let start = self.in_column;
            c = self.get_space(c);
            let w = &mut self.word[wl];
            // GNU と同じく `int` に切り詰める (2^31 桁を超える空白は巻き戻る)
            w.space = (self.in_column - start) as i32;
            w.is_final = c == EOF || (w.period && (c == nl || w.space > 1));
            if c == nl || c == EOF || self.opts.uniform {
                w.space = if w.is_final { 2 } else { 1 };
            }
            if wl == end_of_word {
                self.set_other_indent(true);
                self.flush_paragraph();
            }
            self.word_limit += 1;
            if c == nl || c == EOF {
                break;
            }
        }
        self.get_prefix()
    }

    /// 語の本体を `parabuf` に読む。`c` は語の最初の文字。GNU の
    ///
    /// ```c
    /// do {
    ///     if (wptr == end_of_parabuf) { set_other_indent (true); flush_paragraph (); }
    ///     *wptr++ = c;
    ///     c = getc (f);
    /// } while (c != EOF && !c_isspace (c));
    /// ```
    ///
    /// と同じ結果になるよう、読み込みバッファの空白でないバイトの並びをまとめて写す。
    #[inline]
    fn scan_word(&mut self, c: i32) -> i32 {
        self.store_char(c as u8);
        loop {
            if self.pos == self.end {
                let c = self.refill();
                if c == EOF || is_space_c(c) {
                    return c;
                }
                self.store_char(c as u8);
                continue;
            }
            let room = MAXCHARS - self.wptr;
            let limit = (self.end - self.pos).min(room);
            let n = copy_word(
                &self.buf[self.pos..self.pos + limit + SLACK],
                &mut self.parabuf[self.wptr..self.wptr + limit + SLACK],
                limit,
            );
            self.wptr += n;
            self.pos += n;
            if n < limit {
                // 空白で語が終わった
                let c = self.buf[self.pos];
                self.pos += 1;
                return i32::from(c);
            }
            if n == room && self.pos < self.end {
                // `parabuf` が一杯で、語の続きがある
                let c = self.buf[self.pos];
                if is_space(c) {
                    self.pos += 1;
                    return i32::from(c);
                }
                self.pos += 1;
                self.store_char(c);
            }
        }
    }

    /// `parabuf` に 1 バイト加える。一杯なら段落の一部を書き出して場所を空ける。
    #[inline]
    fn store_char(&mut self, c: u8) {
        if self.wptr == MAXCHARS {
            self.set_other_indent(true);
            self.flush_paragraph();
        }
        self.parabuf[self.wptr] = c;
        self.wptr += 1;
    }

    /// 接頭辞を読む (GNU の `get_prefix`)。接頭辞と合わなかった最初の文字か、
    /// 接頭辞の後の最初の空白でない文字を返す。
    fn get_prefix(&mut self) -> i32 {
        self.in_column = 0;
        let c = self.getc();
        let mut c = self.get_space(c);
        if self.prefix_length == 0 {
            self.next_prefix_indent = self.opts.prefix_lead_space.min(self.in_column);
        } else {
            self.next_prefix_indent = self.in_column;
            let opts = self.opts;
            for &p in &opts.prefix {
                if c != i32::from(p) {
                    return c;
                }
                self.in_column += 1;
                c = self.getc();
            }
            c = self.get_space(c);
        }
        c
    }

    /// 空白とタブを読み飛ばして桁を進める (GNU の `get_space`)。
    #[inline]
    fn get_space(&mut self, mut c: i32) -> i32 {
        // よくある 1 個の空白の後に空白でない文字が続く場合
        if c == i32::from(b' ') && self.pos < self.end {
            let next = self.buf[self.pos];
            if next != b' ' && next != b'\t' {
                self.in_column += 1;
                self.pos += 1;
                return i32::from(next);
            }
        }
        loop {
            if c == i32::from(b' ') {
                self.in_column += 1;
            } else if c == i32::from(b'\t') {
                self.tabs = true;
                self.in_column = (self.in_column / TABWIDTH + 1) * TABWIDTH;
            } else {
                return c;
            }
            c = self.getc();
        }
    }

    /// 語の句読点の情報を設定する (GNU の `check_punctuation`)。
    fn check_punctuation(&mut self, wi: usize) {
        let w = &self.word[wi];
        let text = &self.parabuf[w.text as usize..w.text as usize + w.length as usize];
        let first = text[0];
        let mut finish = text.len() - 1;
        let fin = text[finish];
        let paren = is_open(first);
        let punct = fin.is_ascii_punctuation();
        while finish > 0 && is_close(text[finish]) {
            finish -= 1;
        }
        let period = is_period(text[finish]);
        let w = &mut self.word[wi];
        w.paren = paren;
        w.punct = punct;
        w.period = period;
    }

    /// 語数か文字数の上限に達したときに、段落の前の部分を書き出して場所を空ける
    /// (GNU の `flush_paragraph`)。
    fn flush_paragraph(&mut self) {
        // 1 語だけなら、その語の読んだ部分をそのまま書き出す
        if self.word_limit == 0 {
            self.out.write(&self.parabuf[..self.wptr]);
            self.wptr = 0;
            return;
        }

        self.fmt_paragraph();

        // 段落の終わりに近い、コストの低い改行位置を選ぶ
        let wl = self.word_limit;
        let mut split_point = wl;
        let mut best_break = MAXCOST;
        let mut w = self.word[0].next_break as usize;
        while w != wl {
            let next = self.word[w].next_break as usize;
            let diff = self.word[w]
                .best_cost
                .wrapping_sub(self.word[next].best_cost);
            if diff < best_break {
                split_point = w;
                best_break = diff;
            }
            if best_break <= MAXCOST - LINE_CREDIT {
                best_break += LINE_CREDIT;
            }
            w = next;
        }
        self.put_paragraph(split_point);

        // 残りの語をバッファの先頭に移す
        let shift = self.word[split_point].text;
        self.parabuf.copy_within(shift as usize..self.wptr, 0);
        self.wptr -= shift as usize;
        for w in &mut self.word[split_point..=wl] {
            w.text -= shift;
        }
        self.word.copy_within(split_point..=wl, 0);
        self.word_limit -= split_point;
    }

    // ---- 改行位置の選択 ----

    /// 段落全体の最良の改行位置を、短い末尾から順に求める (GNU の `fmt_paragraph`)。
    fn fmt_paragraph(&mut self) {
        let wl = self.word_limit;
        let max_width = self.opts.max_width;
        let goal_width = self.opts.goal_width;
        let last_line_length = self.last_line_length;
        let wl32 = wl as u32;
        self.word[wl].best_cost = 0;
        let saved_length = self.word[wl].length;
        self.word[wl].length = max_width as i32; // 番兵

        for start in (0..wl).rev() {
            let indent = if start == 0 {
                self.first_indent
            } else {
                self.other_indent
            };
            let ragged_first = start == 0 && last_line_length > 0;
            let mut best = MAXCOST;
            let mut best_break = start;
            let mut best_len = 0;

            // 長さによらず、1 行に少なくとも 1 語は入れる
            let mut len = indent + i64::from(self.word[start].length);
            let mut prev_space = i64::from(self.word[start].space);
            // w の前で改行する場合 (GNU の `line_cost (w, len) + w->best_cost`)。
            // 最後の語の後ろ (w == wl) より前の位置
            let mut reached_end = true;
            for (w, word) in self.word[..wl].iter().enumerate().skip(start + 1) {
                let mut wcost = word.best_cost.wrapping_add(short_cost(goal_width - len));
                // 次の行が段落の最後の行でなければ、長さの差のコストを加える
                if word.next_break != wl32 {
                    wcost = wcost.wrapping_add(ragged_cost(len - i64::from(word.line_length)));
                }
                if ragged_first {
                    wcost = wcost.wrapping_add(ragged_cost(len - last_line_length));
                }
                if wcost < best {
                    best = wcost;
                    best_break = w;
                    best_len = len;
                }

                len += prev_space + i64::from(word.length);
                prev_space = i64::from(word.space);
                if len >= max_width {
                    reached_end = false;
                    break;
                }
            }
            if reached_end {
                // 段落の終わり (`line_cost` は 0、`best_cost` も 0)
                let mut wcost = 0;
                if ragged_first {
                    wcost += ragged_cost(len - last_line_length);
                }
                if wcost < best {
                    best = wcost;
                    best_break = wl;
                    best_len = len;
                }
            }
            let base = self.base_cost(start);
            let s = &mut self.word[start];
            s.next_break = best_break as u32;
            // GNU と同じく `int` に切り詰める
            s.line_length = best_len as i32;
            s.best_cost = best.wrapping_add(base);
        }

        self.word[wl].length = saved_length;
    }

    /// 語 `this` の前で改行するコストのうち、行の長さによらない部分 (GNU の `base_cost`)。
    fn base_cost(&self, this: usize) -> Cost {
        let mut cost = LINE_COST;
        let w = &self.word;
        if this > 0 {
            let prev = &w[this - 1];
            if prev.period {
                if prev.is_final {
                    cost -= SENTENCE_BONUS;
                } else {
                    cost += NOBREAK_COST;
                }
            } else if prev.punct {
                cost -= PUNCT_BONUS;
            } else if this > 1 && w[this - 2].is_final {
                cost += widow_cost(i64::from(prev.length));
            }
        }
        if w[this].paren {
            cost -= PAREN_BONUS;
        } else if w[this].is_final {
            cost += orphan_cost(i64::from(w[this].length));
        }
        cost
    }

    // ---- 出力 ----

    /// 段落の最初の語から `finish` の前までを出力する (GNU の `put_paragraph`)。
    fn put_paragraph(&mut self, finish: usize) {
        self.put_line(0, self.first_indent);
        let mut w = self.word[0].next_break as usize;
        while w != finish {
            self.put_line(w, self.other_indent);
            w = self.word[w].next_break as usize;
        }
    }

    /// 語 `w` から始まる行を、接頭辞を付けて桁 `indent` から出力する (GNU の `put_line`)。
    fn put_line(&mut self, mut w: usize, indent: i64) {
        self.out_column = 0;
        self.put_space(self.prefix_indent);
        let opts = self.opts;
        self.out.write(&opts.prefix);
        self.out_column += self.prefix_length;
        self.put_space(indent - self.out_column);

        let endline = self.word[w].next_break as usize - 1;
        while w != endline {
            self.put_word(w);
            self.put_space(i64::from(self.word[w].space));
            w += 1;
        }
        self.put_word(w);
        self.last_line_length = self.out_column;
        self.out.push(b'\n');
    }

    /// 語を出力する (GNU の `put_word`)。
    #[inline]
    fn put_word(&mut self, w: usize) {
        let word = &self.word[w];
        let len = word.length as usize;
        self.out
            .write_padded(&self.parabuf[word.text as usize..], len);
        self.out_column += i64::from(word.length);
    }

    /// `space` 桁分の空白を出力する。入力にタブがあればタブも使う (GNU の `put_space`)。
    fn put_space(&mut self, space: i64) {
        let space_target = self.out_column + space;
        if self.tabs {
            let tab_target = space_target / TABWIDTH * TABWIDTH;
            if self.out_column + 1 < tab_target {
                while self.out_column < tab_target {
                    self.out.push(b'\t');
                    self.out_column = (self.out_column / TABWIDTH + 1) * TABWIDTH;
                }
            }
        }
        if self.out_column < space_target {
            self.out.spaces((space_target - self.out_column) as usize);
            self.out_column = space_target;
        }
    }
}

/// `name` (`-` は標準入力) を開く。Windows ではディレクトリを開くとアクセス拒否になるため、
/// Unix (開けるが読むと EISDIR) と同じく読み込みエラーになる入力 (`None`) にする。
fn open(name: &OsStr) -> io::Result<Option<File>> {
    let opened = if name == "-" {
        fsh_common::stdin_file()
    } else {
        File::open(name)
    };
    match opened {
        Ok(file) => Ok(Some(file)),
        Err(e)
            if cfg!(windows)
                && e.kind() == io::ErrorKind::PermissionDenied
                && fs::metadata(name).is_ok_and(|m| m.is_dir()) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_word_stops_at_space() {
        let cases: [&[u8]; 8] = [
            b"",
            b"abc def",
            b"abcdefghijklmnop qr",
            b"ab\x01cd\x1fef\x08gh\tij",
            b"\x80\xff\xa0\x85abcdefghij\x0bk",
            b"0123456\r89",
            b"01234567\x0c9",
            b"\0\0\0\0\0\0\0\0\0\0 x",
        ];
        for case in cases {
            let expected = case.iter().position(|&b| is_space(b)).unwrap_or(case.len());
            for limit in 0..=case.len() {
                let mut src = case.to_vec();
                src.resize(case.len() + SLACK, b'z');
                let mut dst = vec![b'?'; case.len() + SLACK];
                let n = copy_word(&src, &mut dst, limit);
                assert_eq!(n, expected.min(limit), "{case:?} limit={limit}");
                assert_eq!(&dst[..n], &case[..n]);
            }
        }
    }
}
