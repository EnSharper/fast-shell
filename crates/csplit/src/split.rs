//! 分割の本体 (GNU csplit の `split_file` 以下と同じ手順)。

use std::fs::File;
use std::io::{self, Write};

use fsh_common::io_error_message;
use fsh_common::osstr;
use fsh_common::out::Out;
use fsh_common::quote::{locale_quote_bytes, shell_quote, Style};
use fsh_common::regex::Regex;

use crate::format::Suffix;
use crate::input::{Input, LoadError};
use crate::signals::Tracker;
use crate::PROG;

/// 処理を終える理由。
#[derive(Debug)]
pub enum Exit {
    /// エラー (メッセージは表示済み)。出力ファイルを閉じて消してから終了コード 1 で終わる
    /// (GNU の `cleanup_fatal`)。
    Fatal,
    /// エラー (メッセージは表示済み)。出力ファイルを消さずに終了コード 1 で終わる
    /// (GNU の `error (EXIT_FAILURE, ...)`)。
    Die,
    /// `{*}` の繰り返しで入力が尽きた。終了コード 0 で終わる (GNU の `exit (EXIT_SUCCESS)`)。
    Success,
}

/// パターン 1 つ (GNU の `struct control`)。
pub struct Control {
    pub offset: i64,
    pub lines_required: u64,
    pub repeat: u64,
    pub repeat_forever: bool,
    /// `%REGEXP%` (出力しない)。
    pub ignore: bool,
    pub regex: Option<Regex>,
    /// エラーメッセージに出す引数。
    pub arg: Vec<u8>,
}

/// 出力ファイルの設定。
pub struct Naming {
    pub prefix: Vec<u8>,
    pub suffix: Suffix,
}

impl Naming {
    /// `num` 番目の出力ファイル名 (GNU の `make_filename`)。
    pub fn name(&self, num: u32) -> Vec<u8> {
        let mut name = self.prefix.clone();
        self.suffix.render(num, &mut name);
        name
    }
}

pub struct Splitter {
    pub input: Input,
    pub controls: Vec<Control>,
    pub naming: Naming,
    pub keep_files: bool,
    pub quiet: bool,
    pub elide_empty: bool,
    pub suppress_matched: bool,
    pub utf8: bool,
    pub stdout: Out,
    /// 調べている行の番号。
    current_line: u64,
    files_created: u32,
    /// 開いている出力ファイル。
    sink: Sink,
    /// 出力ファイルに保存したバイト数 (GNU の `bytes_written`)。
    bytes_written: u64,
    /// シグナルを受けたときに消すファイルの記録 (`-k` が無いときだけ)。
    tracker: Option<Tracker>,
}

/// GNU の stdio の出力ファイルのバッファの大きさ (`st_blksize`。通常のファイルシステムでは 4 KiB)。
const STDIO_BLOCK: u64 = 4096;

/// 開いている出力ファイルと、書き込みの状態。
#[derive(Default)]
struct Sink {
    /// 出力ファイルと名前。
    output: Option<(File, Vec<u8>)>,
    /// 実際に書き込んだバイト数。
    pos: u64,
    /// 書き込みに失敗した位置を含む stdio のブロックの終端と、そのエラー。
    failed: Option<(u64, io::Error)>,
}

impl Sink {
    /// `data` を書く。失敗したら記録して、以降の書き込みを捨てる (エラーの表示は
    /// [`Splitter::check_write`] で、GNU が気づくのと同じ時点で行う)。
    fn write(&mut self, data: &[u8]) -> Result<(), Exit> {
        if self.failed.is_some() {
            return Ok(());
        }
        let Some((file, _)) = self.output.as_mut() else {
            return Ok(());
        };
        let mut rest = data;
        while !rest.is_empty() {
            match file.write(rest) {
                Ok(0) => {
                    self.fail(io::Error::from(io::ErrorKind::WriteZero));
                    break;
                }
                Ok(n) => {
                    self.pos += n as u64;
                    rest = &rest[n..];
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    self.fail(e);
                    break;
                }
            }
        }
        Ok(())
    }

    fn fail(&mut self, e: io::Error) {
        let block_end = (self.pos / STDIO_BLOCK + 1) * STDIO_BLOCK;
        self.failed = Some((block_end, e));
    }
}

impl Splitter {
    pub fn new(
        input: Input,
        controls: Vec<Control>,
        naming: Naming,
        stdout: Out,
        utf8: bool,
    ) -> Splitter {
        Splitter {
            input,
            controls,
            naming,
            keep_files: false,
            quiet: false,
            elide_empty: false,
            suppress_matched: false,
            utf8,
            stdout,
            current_line: 0,
            files_created: 0,
            sink: Sink::default(),
            bytes_written: 0,
            tracker: None,
        }
    }

    /// 入力を分割する (GNU の `split_file`)。
    pub fn run(&mut self) -> Result<(), Exit> {
        if !self.keep_files {
            self.tracker = Some(Tracker::install());
        }
        for i in 0..self.controls.len() {
            let mut j: u64 = 0;
            loop {
                let c = &self.controls[i];
                if !(c.repeat_forever || j <= c.repeat) {
                    break;
                }
                if c.regex.is_some() {
                    self.process_regexp(i, j)?;
                } else {
                    self.process_line_count(i, j)?;
                }
                j = j.wrapping_add(1);
                if j == 0 {
                    break;
                }
            }
        }
        self.create_output_file()?;
        self.dump_rest_of_file()?;
        self.close_output_file()
    }

    /// エラーのときの後始末 (GNU の `cleanup`)。
    pub fn cleanup(&mut self) {
        // 閉じるときのエラーは表示済み (GNU と同じく、続けて消す)
        let _ = self.close_output_file();
        self.delete_all_files();
    }

    /// 読み込みのエラーを表示する。
    fn load_error(&mut self, e: LoadError) -> Exit {
        if let Err(x) = self.flush_check() {
            return x;
        }
        match e {
            LoadError::Read(e) => {
                self.stdout
                    .report_error(format!("read error: {}", io_error_message(&e)));
                Exit::Fatal
            }
            LoadError::NoMemory => {
                // csplit.c の xalloc_die は cleanup_fatal を呼ぶ (出力ファイルを閉じて消す)
                self.stdout.report_error("memory exhausted");
                Exit::Fatal
            }
            LoadError::Exit(x) => x,
        }
    }

    fn out_file(&mut self) -> (&mut Input, &mut Sink) {
        (&mut self.input, &mut self.sink)
    }

    /// 出力ファイルへの書き込みの失敗を、GNU が気づく時点で報告する。
    ///
    /// GNU は stdio のバッファ (4 KiB) 単位で書き出す。失敗したブロックがいっぱいになって
    /// 書き出される (保存したバイト数がそのブロックの終端を超える) なら `fwrite` で気づいて
    /// `write error for 'xx00': ...`、ファイルを閉じるまでいっぱいにならなければ `fclose` で
    /// 気づいて `xx00: ...` になる。`closing` はファイルを閉じるところか。
    fn check_write(&mut self, closing: bool) -> Result<(), Exit> {
        let Some((block_end, _)) = &self.sink.failed else {
            return Ok(());
        };
        let in_fwrite = self.bytes_written > *block_end;
        if !in_fwrite && !closing {
            return Ok(());
        }
        let Some((_, e)) = self.sink.failed.take() else {
            return Ok(());
        };
        let Some((_, name)) = self.sink.output.take() else {
            return Ok(());
        };
        let msg = if in_fwrite {
            format!(
                "write error for {}: {}",
                shell_quote(&name, Style::Always, self.utf8),
                io_error_message(&e)
            )
        } else {
            name_error(&name, &e, self.utf8)
        };
        self.input.pending = None;
        self.stdout.report_error(msg);
        Err(Exit::Fatal)
    }

    fn find_line(&mut self, n: u64) -> Result<Option<(usize, usize)>, Exit> {
        let (input, out) = self.out_file();
        let r = input.find_line(n, &mut |d| out.write(d));
        r.map_err(|e| self.load_error(e))
    }

    /// 最初の行を取り出す。行番号を `current_line` に反映し、`(start, end)` を返す。
    fn remove_line(&mut self) -> Result<Option<(u64, u64)>, Exit> {
        let (input, out) = self.out_file();
        let r = input.remove_line(&mut |d| out.write(d));
        match r.map_err(|e| self.load_error(e))? {
            Some((n, s, e)) => {
                if self.current_line < n {
                    self.current_line = n;
                }
                Ok(Some((s, e)))
            }
            None => Ok(None),
        }
    }

    /// 取り出した行を出力ファイルに加える (GNU の `save_line_to_file`)。
    fn save_line(&mut self, (s, e): (u64, u64)) -> Result<(), Exit> {
        self.bytes_written += e - s;
        let (input, out) = self.out_file();
        input.save(s, e, &mut |d| out.write(d))?;
        self.check_write(false)
    }

    /// 溜めている書き込みを書き出し、GNU ならすでに `fwrite` で気づいている書き込みの失敗が
    /// あれば報告する。書き込みは大きな単位にまとめるので、ほかのエラーを表示する前に呼んで、
    /// GNU と同じく書き込みエラーのほうを先に (それだけを) 表示する。
    fn flush_check(&mut self) -> Result<(), Exit> {
        if self.sink.failed.is_none() {
            if let Some(data) = self.input.pending_data() {
                self.sink.write(data)?;
            }
            self.input.pending = None;
        }
        self.check_write(false)
    }

    /// 取り出していない最初の行の番号 (GNU の `get_first_line_in_buffer`)。
    fn first_line(&mut self) -> Result<u64, Exit> {
        let (input, out) = self.out_file();
        let r = input.first_line(&mut |d| out.write(d));
        match r.map_err(|e| self.load_error(e))? {
            Some(n) => Ok(n),
            None => {
                self.flush_check()?;
                self.stdout.report_error("input disappeared");
                Err(Exit::Die)
            }
        }
    }

    fn no_more_lines(&mut self) -> Result<bool, Exit> {
        Ok(self.find_line(self.current_line + 1)?.is_none())
    }

    /// `last_line` 行目の手前までを出力する (GNU の `write_to_file`)。
    fn write_to_file(&mut self, last_line: i64, ignore: bool, i: usize) -> Result<(), Exit> {
        let first_line = self.first_line()?;
        let out_of_range = |s: &mut Splitter| {
            s.flush_check()?;
            let msg = format!(
                "{}: line number out of range",
                locale_quote_bytes(&s.controls[i].arg, s.utf8)
            );
            s.stdout.report_error(msg);
            Err(Exit::Fatal)
        };
        if i128::from(first_line) > i128::from(last_line) {
            return out_of_range(self);
        }
        let lines = (last_line as u64) - first_line;
        for _ in 0..lines {
            match self.remove_line()? {
                None => return out_of_range(self),
                Some(line) if !ignore => self.save_line(line)?,
                Some(_) => {}
            }
        }
        Ok(())
    }

    fn dump_rest_of_file(&mut self) -> Result<(), Exit> {
        while let Some(line) = self.remove_line()? {
            self.save_line(line)?;
        }
        Ok(())
    }

    /// 行番号が入力の範囲外 (GNU の `handle_line_error`)。
    fn handle_line_error(&mut self, i: usize, repetition: u64) -> Exit {
        if let Err(x) = self.flush_check() {
            return x;
        }
        let n = self.controls[i].lines_required.to_string();
        let mut msg = format!(
            "{PROG}: {}: line number out of range",
            locale_quote_bytes(n.as_bytes(), self.utf8)
        );
        if repetition != 0 {
            msg.push_str(&format!(" on repetition {repetition}"));
        }
        msg.push('\n');
        // GNU は fprintf (stderr) で出す (標準出力を先に書き出さない)
        fsh_common::closeout::write_stderr(msg.as_bytes());
        Exit::Fatal
    }

    /// 行番号のパターン (GNU の `process_line_count`)。
    fn process_line_count(&mut self, i: usize, repetition: u64) -> Result<(), Exit> {
        // C (intmax_t) と同じく桁あふれは折り返す
        let last_line_to_save = (self.controls[i].lines_required as i64)
            .wrapping_mul((repetition as i64).wrapping_add(1));
        self.create_output_file()?;
        if self.suppress_matched && self.no_more_lines()? {
            return Err(self.handle_line_error(i, repetition));
        }
        let mut linenum = self.first_line()? as i64;
        while linenum < last_line_to_save {
            linenum += 1;
            match self.remove_line()? {
                Some(line) => self.save_line(line)?,
                None => return Err(self.handle_line_error(i, repetition)),
            }
        }
        self.close_output_file()?;
        if self.suppress_matched {
            self.remove_line()?;
        }
        if !self.suppress_matched && self.no_more_lines()? {
            return Err(self.handle_line_error(i, repetition));
        }
        Ok(())
    }

    /// 正規表現が見つからない (GNU の `regexp_error`)。
    fn regexp_error(&mut self, i: usize, repetition: u64, ignore: bool) -> Exit {
        if let Err(x) = self.flush_check() {
            return x;
        }
        let mut msg = format!(
            "{PROG}: {}: match not found",
            locale_quote_bytes(&self.controls[i].arg, self.utf8)
        );
        if repetition != 0 {
            msg.push_str(&format!(" on repetition {repetition}"));
        }
        msg.push('\n');
        fsh_common::closeout::write_stderr(msg.as_bytes());
        if !ignore {
            if let Err(e) = self.dump_rest_of_file() {
                return e;
            }
            if let Err(e) = self.close_output_file() {
                return e;
            }
        }
        Exit::Fatal
    }

    /// 正規表現のパターン (GNU の `process_regexp`)。
    fn process_regexp(&mut self, i: usize, repetition: u64) -> Result<(), Exit> {
        let ignore = self.controls[i].ignore;
        let offset = self.controls[i].offset;
        if !ignore {
            self.create_output_file()?;
        }
        loop {
            self.current_line += 1;
            let Some(line) = self.find_line(self.current_line)? else {
                if self.controls[i].repeat_forever {
                    if !ignore {
                        self.dump_rest_of_file()?;
                        self.close_output_file()?;
                    }
                    return Err(Exit::Success);
                }
                return Err(self.regexp_error(i, repetition, ignore));
            };
            let mut text = self.input.line(line);
            if let [rest @ .., b'\n'] = text {
                text = rest;
            }
            let re = self.controls[i].regex.as_ref();
            match re.map(|re| re.is_match(text)) {
                Some(Err(_)) => {
                    self.flush_check()?;
                    self.stdout
                        .report_error("error in regular expression search");
                    return Err(Exit::Fatal);
                }
                Some(Ok(true)) => break,
                _ => {
                    if offset >= 0 {
                        if let Some(line) = self.remove_line()? {
                            if !ignore {
                                self.save_line(line)?;
                            }
                        }
                    }
                }
            }
        }
        // C と同じく桁あふれは折り返す
        let break_line = (self.current_line as i64).wrapping_add(offset);
        self.write_to_file(break_line, ignore, i)?;
        if !ignore {
            self.close_output_file()?;
        }
        if offset > 0 {
            self.current_line = break_line as u64;
        }
        if self.suppress_matched {
            self.remove_line()?;
        }
        Ok(())
    }

    /// 次の出力ファイルを作る (GNU の `create_output_file`)。
    fn create_output_file(&mut self) -> Result<(), Exit> {
        let name = self.naming.name(self.files_created);
        let opened = if self.files_created == i32::MAX as u32 {
            Err(io::Error::other(fsh_common::xstrtol::EOVERFLOW_MESSAGE))
        } else {
            // シグナルで消すファイルの記録と食い違わないよう、シグナルを止めて作る
            match self.tracker.as_mut() {
                Some(t) => t.critical(|t| {
                    let r = File::create(osstr::from_bytes(&name));
                    if r.is_ok() {
                        t.push(&name);
                    }
                    r
                }),
                None => File::create(osstr::from_bytes(&name)),
            }
        };
        match opened {
            Ok(f) => {
                self.files_created += 1;
                self.sink = Sink {
                    output: Some((f, name)),
                    pos: 0,
                    failed: None,
                };
                self.bytes_written = 0;
                Ok(())
            }
            Err(e) => {
                let msg = name_error(&name, &e, self.utf8);
                self.stdout.report_error(msg);
                Err(Exit::Fatal)
            }
        }
    }

    /// 出力ファイルを閉じてバイト数を表示する (GNU の `close_output_file`)。
    fn close_output_file(&mut self) -> Result<(), Exit> {
        if self.sink.output.is_none() {
            return Ok(());
        }
        if let Some(data) = self.input.pending_data() {
            self.sink.write(data)?;
            self.input.pending = None;
        }
        self.check_write(true)?;
        let Some((file, name)) = self.sink.output.take() else {
            return Ok(());
        };
        if let Err(e) = fsh_common::close_file(file) {
            let msg = name_error(&name, &e, self.utf8);
            self.stdout.report_error(msg);
            return Err(Exit::Fatal);
        }
        if self.bytes_written == 0 && self.elide_empty {
            let remove = || std::fs::remove_file(osstr::from_bytes(&name));
            let r = match self.tracker.as_mut() {
                Some(t) => t.critical(|t| {
                    let r = remove();
                    t.pop();
                    r
                }),
                None => remove(),
            };
            self.files_created -= 1;
            if let Err(e) = r {
                if e.kind() != io::ErrorKind::NotFound {
                    let msg = name_error(&name, &e, self.utf8);
                    self.stdout.report_error(msg);
                }
            }
        } else if !self.quiet {
            let _ = self
                .stdout
                .write(format!("{}\n", self.bytes_written).as_bytes());
        }
        Ok(())
    }

    /// 作った出力ファイルを消す (GNU の `delete_all_files`)。
    fn delete_all_files(&mut self) {
        if self.keep_files {
            return;
        }
        let mut tracker = self.tracker.take();
        match tracker.as_mut() {
            Some(t) => t.critical(|t| {
                self.delete_files();
                t.clear();
            }),
            None => self.delete_files(),
        }
        self.tracker = tracker;
    }

    fn delete_files(&mut self) {
        for i in (0..self.files_created).rev() {
            let name = self.naming.name(i);
            if let Err(e) = std::fs::remove_file(osstr::from_bytes(&name)) {
                if e.kind() != io::ErrorKind::NotFound {
                    let msg = name_error(&name, &e, self.utf8);
                    self.stdout.report_error(msg);
                }
            }
        }
        self.files_created = 0;
    }
}

/// GNU の `error (0, errno, "%s", quotef (name))` のメッセージ (プログラム名を除く)。
///
/// `-n` に巨大な桁数を指定すると名前が非常に長くなるため、64 KiB を超える名前は引用せずに
/// そのまま出す (引用の処理で大量のメモリを使わないようにする)。
fn name_error(name: &[u8], e: &io::Error, utf8: bool) -> String {
    let mut msg = if name.len() > 1 << 16 {
        String::from_utf8_lossy(name).into_owned()
    } else {
        shell_quote(name, Style::IfNeeded, utf8)
    };
    msg.push_str(": ");
    msg.push_str(&io_error_message(e));
    msg
}
