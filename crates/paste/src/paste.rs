//! 行の連結 (GNU の `paste_parallel` / `paste_serial`)。

use std::ffi::OsString;
use std::io;

use fsh_common::io_error_message;
use fsh_common::quote::{shell_quote_os, Style};

use crate::args::{Options, EMPTY_DELIM};
use crate::input::{self, Reader};
use fsh_common::out::Out;
use fsh_common::scan::MaskFinder;

/// 処理を打ち切るエラー。
#[derive(Debug)]
pub enum Fatal {
    /// 書き込みエラー。
    Write(io::Error),
    /// その他のエラー (メッセージを表示して終了コード 1 で終了する)。
    Exit(String),
}

impl From<io::Error> for Fatal {
    fn from(e: io::Error) -> Self {
        Fatal::Write(e)
    }
}

/// 1 ファイルの読み込みバッファの最大の大きさ。
const MAX_BUF: usize = fsh_common::IN_BUF_SIZE;
/// 並べて読むファイルの読み込みバッファの合計の目安。
const TOTAL_BUF: usize = 4 << 20;
/// 1 ファイルの読み込みバッファの最小の大きさ。
const MIN_BUF: usize = 16 << 10;

/// ファイル名を含むエラーメッセージ (GNU の `error (0, err, "%s", quotef (name))`)。
fn file_error(name: &OsString, e: &io::Error, utf8: bool) -> String {
    format!(
        "{}: {}",
        shell_quote_os(name, Style::IfNeeded, utf8),
        io_error_message(e)
    )
}

/// 区切りの並びを順に使う。
struct Delims<'a> {
    list: &'a [u8],
    next: usize,
}

impl<'a> Delims<'a> {
    fn new(list: &'a [u8]) -> Self {
        Delims { list, next: 0 }
    }

    /// 次の区切り ([`EMPTY_DELIM`] なら出力しない)。
    #[inline]
    fn take(&mut self) -> u8 {
        let d = self.list[self.next];
        self.next += 1;
        if self.next == self.list.len() {
            self.next = 0;
        }
        d
    }
}

/// 各ファイルの対応する行を並べる (GNU の `paste_parallel`)。全入力を正常に読めたら真。
pub fn parallel(opts: &Options, out: &mut Out, utf8: bool) -> Result<bool, Fatal> {
    let files = &opts.files;
    let nfiles = files.len();
    let buf_size = (TOTAL_BUF / nfiles).clamp(MIN_BUF, MAX_BUF);
    let line_delim = opts.line_delim;

    // 標準入力 (`-`) は 1 つの入力を共有し、指定した位置ごとに交互に読む
    let mut readers: Vec<Reader> = Vec::with_capacity(nfiles);
    let mut stdin_reader: Option<usize> = None;
    // ファイルごとの入力 (`None` は閉じた)
    let mut slots: Vec<Option<usize>> = Vec::with_capacity(nfiles);
    for name in files {
        if name == "-" {
            if stdin_reader.is_none() {
                let r = input::open(name, buf_size, line_delim)
                    .map_err(|e| Fatal::Exit(file_error(name, &e, utf8)))?;
                stdin_reader = Some(readers.len());
                readers.push(r);
            }
            slots.push(stdin_reader);
        } else {
            let r = input::open(name, buf_size, line_delim)
                .map_err(|e| Fatal::Exit(file_error(name, &e, utf8)))?;
            slots.push(Some(readers.len()));
            readers.push(r);
        }
    }
    // GNU は標準入力が閉じていて別のファイルが記述子 0 で開かれた場合に
    // `standard input is closed` とするが、fsh_common::stdfds が起動時に閉じた標準入力を
    // 逆向きの /dev/null で埋める (開けなければ std が abort する) ため、この状況にはならない

    let mut ok = true;
    let mut files_open = nfiles;
    // 閉じたファイルの位置の区切り (次にデータを出力するときにまとめて出力する)
    let mut saved: Vec<u8> = Vec::with_capacity(nfiles);
    // 各ファイルの行の後ろに書くバイト (最後のファイルは、最後の行に区切りが無くても
    // 行の区切りを書く)。行ごとに同じなので先に求めておく
    let mut delims = Delims::new(&opts.delims);
    let thens: Vec<Option<u8>> = (1..nfiles)
        .map(|_| Some(delims.take()).filter(|&d| d != EMPTY_DELIM))
        .chain([Some(line_delim)])
        .collect();
    // どの位置にも書く場合だけ `Some`
    let ends: Option<Vec<u8>> = thens.iter().copied().collect();
    while files_open > 0 {
        // この行の、次に出力するファイルの位置
        let mut first = 0;
        if files_open == nfiles {
            // 閉じたファイルが無い間は、読み込み済みの行をまとめて並べる
            first = match (&mut readers[..], &ends) {
                ([reader], Some(ends)) => single_input(reader, ends, line_delim, out)?,
                ([a, b], Some(ends)) if nfiles == 2 => {
                    input::copy_buffered_pairs(a, b, [ends[0], ends[1]], out)?;
                    buffered_lines(&mut readers, &slots, &thens, out)?
                }
                _ => buffered_lines(&mut readers, &slots, &thens, out)?,
            };
        }
        let mut somedone = first > 0;
        saved.clear();
        for (i, &then) in thens.iter().enumerate().skip(first) {
            if files_open == 0 {
                break;
            }
            if let Some(r) = slots[i] {
                let reader = &mut readers[r];
                if reader.fill(out)? {
                    if !saved.is_empty() {
                        out.write(&saved)?;
                        saved.clear();
                    }
                    somedone = true;
                    reader.copy_line(out, then)?;
                    continue;
                }
            }
            // 入力の終わり、読み込みエラー、または閉じたファイル
            if let Some(r) = slots[i].take() {
                let reader = &mut readers[r];
                if let Some(e) = reader.take_error() {
                    out.report_error(file_error(&files[i], &e, utf8));
                    ok = false;
                }
                if Some(r) == stdin_reader {
                    reader.clear_eof();
                }
                files_open -= 1;
            }
            if i + 1 == nfiles {
                if somedone {
                    if !saved.is_empty() {
                        out.write(&saved)?;
                        saved.clear();
                    }
                    out.push(line_delim)?;
                }
            } else {
                saved.extend(then);
            }
        }
    }
    Ok(ok)
}

/// 行の区切りまで読み込み済みのファイルが続く間、行を並べて出力する。
/// 読み込みが要るファイルの位置を返す (それより前のファイルの行は出力済み)。
///
/// すべてのファイルが開いている (`slots` がすべて `Some`) ときに呼ぶ。閉じたファイルの
/// 扱いが要らないので、短い行ではファイルごとの処理が [`parallel`] の本体より軽い。
#[inline(never)]
fn buffered_lines(
    readers: &mut [Reader],
    slots: &[Option<usize>],
    thens: &[Option<u8>],
    out: &mut Out,
) -> io::Result<usize> {
    loop {
        for (i, (&slot, &then)) in slots.iter().zip(thens).enumerate() {
            let Some(r) = slot else { return Ok(i) };
            if !readers[r].copy_buffered_line(out, then)? {
                return Ok(i);
            }
        }
    }
}

/// 入力が 1 つだけ (`paste - - -` など) で、どの位置にも区切りを書く場合に、行の区切りを
/// `ends` の文字で順に置き換えて、入力の終わり (かエラー) まで出力する。
///
/// 次に出力する位置を返す (それより前の位置の行は出力済み)。
#[inline(never)]
fn single_input(
    reader: &mut Reader,
    ends: &[u8],
    line_delim: u8,
    out: &mut Out,
) -> io::Result<usize> {
    let mut ends = Delims::new(ends);
    let mut partial = false;
    while reader.fill(out)? {
        let data = reader.data_mut();
        partial = data.last() != Some(&line_delim);
        replace_line_delims(data, line_delim, &mut ends);
        out.write(data)?;
        reader.consume_all();
    }
    if partial {
        // 最後の行に区切りが無くても付ける
        out.push(ends.take())?;
    }
    Ok(ends.next)
}

/// `data` の中の行の区切りを、`delims` の文字で順に置き換える。
fn replace_line_delims(data: &mut [u8], line_delim: u8, delims: &mut Delims) {
    let mut lines = MaskFinder::new([line_delim]);
    let mut pos = 0;
    while let Some(k) = lines.find_from(data, pos) {
        data[k] = delims.take();
        pos = k + 1;
    }
}

/// ファイルごとに全行を 1 行につなげる (GNU の `paste_serial`)。全入力を正常に読めたら真。
pub fn serial(opts: &Options, out: &mut Out, utf8: bool) -> Result<bool, Fatal> {
    let mut ok = true;
    let line_delim = opts.line_delim;
    // どの位置にも区切りを書くなら、行の区切りをその場で置き換えて書き出す
    let in_place = !opts.delims.contains(&EMPTY_DELIM);
    // 区切りがすべて同じ 1 文字なら、位置を探さずに全体を置き換えられる
    let single = match opts.delims.split_first() {
        Some((&d, rest)) if in_place && rest.iter().all(|&c| c == d) => Some(d),
        _ => None,
    };
    for name in &opts.files {
        let mut reader = match input::open(name, MAX_BUF, line_delim) {
            Ok(r) => r,
            Err(e) => {
                out.report_error(file_error(name, &e, utf8));
                ok = false;
                continue;
            }
        };
        let mut delims = Delims::new(&opts.delims);
        // 直前に読んだ行の区切り (後ろにデータが続けば区切りの並びの文字に置き換える。
        // ファイルの最後なら行の区切りのまま出力する)
        let mut pending = false;
        while reader.fill(out)? {
            let data = reader.data_mut();
            if in_place {
                if pending {
                    out.push(delims.take())?;
                }
                let hold = data.last() == Some(&line_delim);
                let body_len = data.len() - usize::from(hold);
                let body = &mut data[..body_len];
                if let Some(d) = single {
                    // 条件付きの代入にせず常に書くことで自動ベクトル化が効く
                    for c in body.iter_mut() {
                        *c = if *c == line_delim { d } else { *c };
                    }
                } else {
                    replace_line_delims(body, line_delim, &mut delims);
                }
                out.write(body)?;
                pending = hold;
            } else {
                let mut start = 0;
                let mut lines = MaskFinder::new([line_delim]);
                while let Some(k) = lines.find_from(data, start) {
                    if pending {
                        push_delim(out, delims.take())?;
                    }
                    out.write_range(data, start, k)?;
                    pending = true;
                    start = k + 1;
                }
                if start < data.len() {
                    if pending {
                        push_delim(out, delims.take())?;
                        pending = false;
                    }
                    out.write(&data[start..])?;
                }
            }
            reader.consume_all();
        }
        out.push(line_delim)?;
        if let Some(e) = reader.take_error() {
            out.report_error(file_error(name, &e, utf8));
            ok = false;
        }
    }
    Ok(ok)
}

#[inline]
fn push_delim(out: &mut Out, d: u8) -> io::Result<()> {
    if d == EMPTY_DELIM {
        Ok(())
    } else {
        out.push(d)
    }
}
