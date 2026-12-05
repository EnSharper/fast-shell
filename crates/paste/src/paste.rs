//! 行の連結 (GNU の `paste_parallel` / `paste_serial`)。

use std::ffi::OsString;
use std::io;

use fsh_common::io_error_message;
use fsh_common::quote::{shell_quote_os, Style};

use crate::args::{Options, EMPTY_DELIM};
use crate::input::{self, Reader};
use fsh_common::out::Out;
use fsh_common::scan;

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
                let r = input::open(name, buf_size)
                    .map_err(|e| Fatal::Exit(file_error(name, &e, utf8)))?;
                stdin_reader = Some(readers.len());
                readers.push(r);
            }
            slots.push(stdin_reader);
        } else {
            let r =
                input::open(name, buf_size).map_err(|e| Fatal::Exit(file_error(name, &e, utf8)))?;
            slots.push(Some(readers.len()));
            readers.push(r);
        }
    }
    // GNU は標準入力が閉じていて別のファイルが記述子 0 で開かれた場合に
    // `standard input is closed` とするが、Rust の起動処理は閉じた標準入力を
    // /dev/null で開き直すため、この状況にはならない

    let mut ok = true;
    let mut files_open = nfiles;
    // 閉じたファイルの位置の区切り (次にデータを出力するときにまとめて出力する)
    let mut saved: Vec<u8> = Vec::with_capacity(nfiles);
    while files_open > 0 {
        let mut somedone = false;
        let mut delims = Delims::new(&opts.delims);
        saved.clear();
        for i in 0..nfiles {
            if files_open == 0 {
                break;
            }
            let last = i + 1 == nfiles;
            let mut sometodo = false;
            if let Some(r) = slots[i] {
                let reader = &mut readers[r];
                if reader.fill(out)? {
                    if !saved.is_empty() {
                        out.write(&saved)?;
                        saved.clear();
                    }
                    sometodo = true;
                    reader.copy_line(out, line_delim)?;
                }
            }
            if sometodo {
                somedone = true;
                if last {
                    // 最後のファイルの最後の行に区切りが無くても付ける
                    out.push(line_delim)?;
                } else {
                    let d = delims.take();
                    if d != EMPTY_DELIM {
                        out.push(d)?;
                    }
                }
                continue;
            }
            // 入力の終わり、読み込みエラー、または閉じたファイル
            if let Some(r) = slots[i].take() {
                let reader = &mut readers[r];
                if let Some(e) = reader.take_error() {
                    out.report_error(crate::PROG, &file_error(&files[i], &e, utf8));
                    ok = false;
                }
                if Some(r) == stdin_reader {
                    reader.clear_eof();
                }
                files_open -= 1;
            }
            if last {
                if somedone {
                    if !saved.is_empty() {
                        out.write(&saved)?;
                        saved.clear();
                    }
                    out.push(line_delim)?;
                }
            } else {
                let d = delims.take();
                if d != EMPTY_DELIM {
                    saved.push(d);
                }
            }
        }
    }
    Ok(ok)
}

/// ファイルごとに全行を 1 行につなげる (GNU の `paste_serial`)。全入力を正常に読めたら真。
pub fn serial(opts: &Options, out: &mut Out, utf8: bool) -> Result<bool, Fatal> {
    let mut ok = true;
    let line_delim = opts.line_delim;
    // 区切りがすべて同じ 1 文字なら、行の区切りをその場で置き換えて書き出す
    let single = match opts.delims.split_first() {
        Some((&d, rest)) if d != EMPTY_DELIM && rest.iter().all(|&c| c == d) => Some(d),
        _ => None,
    };
    for name in &opts.files {
        let mut reader = match input::open(name, MAX_BUF) {
            Ok(r) => r,
            Err(e) => {
                out.report_error(crate::PROG, &file_error(name, &e, utf8));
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
            if let Some(d) = single {
                if pending {
                    out.push(d)?;
                }
                let hold = data.last() == Some(&line_delim);
                let body_len = data.len() - usize::from(hold);
                let body = &mut data[..body_len];
                // 条件付きの代入にせず常に書くことで自動ベクトル化が効く
                for c in body.iter_mut() {
                    *c = if *c == line_delim { d } else { *c };
                }
                out.write(body)?;
                pending = hold;
            } else {
                let mut start = 0;
                while let Some(k) = scan::find(line_delim, &data[start..]) {
                    if pending {
                        push_delim(out, delims.take())?;
                    }
                    out.write(&data[start..start + k])?;
                    pending = true;
                    start += k + 1;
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
            out.report_error(crate::PROG, &file_error(name, &e, utf8));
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
