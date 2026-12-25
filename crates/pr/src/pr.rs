//! ページ付けと段組みの本体 (GNU coreutils 9.4 の pr.c の移植)。
//!
//! GNU の大域変数と関数をほぼそのまま [`Pr`] のフィールドとメソッドにしている。関数の
//! 呼び出し順・状態の更新の順序も GNU と同じにして、ヘッダー・段の揃え・改ページ
//! (`\f`) の扱いなどの細かい挙動を一致させる。GNU 9.4 の pr はバイト単位で動く
//! (マルチバイト文字を 1 文字として扱わない。`isprint` が偽のバイトは幅 0)。
//!
//! 高速化として、[`Pr::read_line`] と [`Pr::print_stored`] では、幅の計算が単純なバイト
//! (空白以外の表示可能な ASCII) の並びをまとめて処理する。結果は 1 バイトずつの処理と同じ。

use std::ffi::OsString;
use std::io;
use std::rc::Rc;

use fsh_common::out::Out;
use fsh_common::quote::{shell_quote, Style};
use fsh_common::{io_error_message, osstr, scan, InFile};

use crate::args::Options;
use crate::reader::{Reader, EOF};
use fsh_common::datetime::{self, Timespec};
use fsh_common::strftime::{self, Time};
use fsh_common::width::mbswidth;

/// 処理を止める理由。
#[derive(Debug)]
pub enum Stop {
    /// 書き込みエラー。
    Write(io::Error),
    /// 続けられないエラー (出力を書き出してからメッセージを表示し、終了コード 1 で終了する)。
    Fatal(Vec<u8>),
}

impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Self {
        Stop::Write(e)
    }
}

type Result<T> = std::result::Result<T, Stop>;

const NL: i32 = b'\n' as i32;
const FF: i32 = 0x0c;

/// `start_position` が「どこから書き始めてもよい」ことを表す値。
const ANYWHERE: i32 = 0;

const LINES_PER_HEADER: i32 = 5;
const LINES_PER_FOOTER: i32 = 5;

/// 段の入力の状態。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Status {
    #[default]
    Open,
    /// 段を蓄える場合に改ページを読んだ (ヘッダーの後で `OnHold` になる)。
    FfFound,
    /// 改ページを読んだ (次のページまで読まない)。
    OnHold,
    Closed,
}

/// 1 つの段 (GNU の `struct COLUMN`)。
#[derive(Clone, Debug, Default)]
struct Column {
    /// 入力 ([`Pr::readers`] の添字)。
    fp: usize,
    /// エラーメッセージに使う名前 (段の間で共有する)。
    name: Rc<[u8]>,
    status: Status,
    /// 段を蓄えるか (`char_func == store_char`、`print_func == print_stored`)。
    stored: bool,
    current_line: usize,
    lines_stored: i32,
    lines_to_print: i32,
    start_position: i32,
    numbered: bool,
    full_page_printed: bool,
}

/// 1 バイトを変換した結果 (GNU の `clump_buff` の内容)。
#[derive(Clone, Copy)]
enum Clump {
    /// 出力しない (行頭のバックスペース)。
    Empty,
    /// 空白 `n` 個 (展開したタブ)。
    Spaces(i32),
    /// 1 バイト。
    One(u8),
    /// 表記 (`^G`、`\007`)。
    Seq([u8; 4], u8),
}

/// C ロケールの `isprint`。
#[inline(always)]
fn isprint(c: u8) -> bool {
    (0x20..0x7f).contains(&c)
}

/// タブ幅 `c` で位置 `h` からタブを出力したときの幅 (`TAB_WIDTH`)。
#[inline(always)]
fn tab_width(c: i32, h: i32) -> i32 {
    c.wrapping_sub(h % c)
}

/// pr の状態。
pub struct Pr {
    o: Options,
    out: Out,
    utf8: bool,
    /// 入力。0 番は標準入力 (ファイルをまたいで共有する)。
    readers: Vec<Option<Reader>>,
    cols: Vec<Column>,
    buff: Vec<u8>,
    line_vector: Vec<usize>,
    end_vector: Vec<i32>,

    align_empty_cols: bool,
    empty_line: bool,
    ff_only: bool,
    print_a_ff: bool,
    print_a_header: bool,
    lines_per_body: i32,
    chars_per_column: i32,
    spaces_not_printed: i32,
    output_position: i32,
    input_position: i32,
    failed_opens: bool,
    files_ready_to_read: i32,
    page_number: u64,
    line_number: i32,
    line_count: i32,
    number_width: i32,
    col_sep_length: i32,
    separators_not_printed: i32,
    padding_not_printed: i32,
    pad_vertically: bool,
    total_files: i32,
    date_text: Vec<u8>,
    file_text: Vec<u8>,
    header_width_available: i32,
    last_line: bool,
    /// 最初に取得した現在時刻 (標準入力と `-m` のヘッダーに使う)。
    now: Option<Timespec>,
}

impl Pr {
    pub fn new(o: Options, out: Out, utf8: bool) -> Self {
        let col_sep_length = o.col_sep_string.len().min(i32::MAX as usize) as i32;
        // 地方時を初期化する (TZ を読み込む)
        #[cfg(unix)]
        datetime::tzset();
        Pr {
            o,
            out,
            utf8,
            readers: vec![None],
            cols: Vec::new(),
            buff: Vec::new(),
            line_vector: Vec::new(),
            end_vector: Vec::new(),
            align_empty_cols: false,
            empty_line: false,
            ff_only: false,
            print_a_ff: false,
            print_a_header: false,
            lines_per_body: 0,
            chars_per_column: 0,
            spaces_not_printed: 0,
            output_position: 0,
            input_position: 0,
            failed_opens: false,
            files_ready_to_read: 0,
            page_number: 0,
            line_number: 0,
            line_count: 1,
            number_width: 0,
            col_sep_length,
            separators_not_printed: 0,
            padding_not_printed: 0,
            pad_vertically: false,
            total_files: 0,
            date_text: Vec::new(),
            file_text: Vec::new(),
            header_width_available: 0,
            last_line: false,
            now: None,
        }
    }

    /// 標準出力。
    pub fn out(&mut self) -> &mut Out {
        &mut self.out
    }

    /// すべてのファイルを処理する (GNU の `main` の後半)。ファイルを開けなかったら偽。
    pub fn run(&mut self) -> Result<bool> {
        let files = std::mem::take(&mut self.o.files);
        if files.is_empty() {
            self.print_files(&[])?;
        } else if self.o.parallel_files {
            self.print_files(&files)?;
        } else {
            for f in &files {
                self.print_files(std::slice::from_ref(f))?;
            }
        }
        Ok(!self.failed_opens)
    }

    // ---- 入力 ----

    #[inline(always)]
    fn reader(&mut self, fp: usize) -> &mut Reader {
        self.readers[fp].as_mut().expect("reader")
    }

    #[inline(always)]
    fn getc(&mut self, fp: usize) -> Result<i32> {
        let r = self.readers[fp].as_mut().expect("reader");
        if !r.buffered().is_empty() {
            return Ok(r.getc());
        }
        self.getc_slow(fp)
    }

    #[cold]
    fn getc_slow(&mut self, fp: usize) -> Result<i32> {
        // 端末やパイプから読んで待つ前に、それまでの出力を書き出す
        if self.readers[fp].as_ref().is_some_and(|r| r.interactive) {
            self.out.flush()?;
        }
        Ok(self.reader(fp).getc())
    }

    #[inline(always)]
    fn ungetc(&mut self, fp: usize, c: i32) {
        self.reader(fp).ungetc(c);
    }

    fn quotef(&self, name: &[u8]) -> String {
        shell_quote(name, Style::IfNeeded, self.utf8)
    }

    // ---- 初期化 ----

    /// GNU の `print_files`。
    fn print_files(&mut self, files: &[OsString]) -> Result<()> {
        self.init_parameters(files.len())?;
        if !self.init_fps(files)? {
            return Ok(());
        }
        if self.o.storing_columns {
            self.init_store_cols()?;
        }
        if self.o.first_page_number > 1 {
            if !self.skip_to_page(self.o.first_page_number)? {
                return Ok(());
            }
            self.page_number = self.o.first_page_number;
        } else {
            self.page_number = 1;
        }
        self.init_funcs();
        self.line_number = self.line_count;
        while self.print_page()? {}
        Ok(())
    }

    /// GNU の `init_parameters`。
    fn init_parameters(&mut self, number_of_files: usize) -> Result<()> {
        let mut chars_used_by_number = 0;
        let o = &mut self.o;

        self.lines_per_body = o.lines_per_page - LINES_PER_HEADER - LINES_PER_FOOTER;
        if self.lines_per_body <= 0 {
            o.extremities = false;
            o.keep_ff = true;
        }
        if !o.extremities {
            self.lines_per_body = o.lines_per_page;
        }
        if o.double_space {
            self.lines_per_body = (self.lines_per_body / 2).max(1);
        }
        if number_of_files == 0 {
            o.parallel_files = false;
        }
        if o.parallel_files {
            o.columns = number_of_files.min(i32::MAX as usize) as i32;
        }
        if o.storing_columns {
            o.balance_columns = true;
        }

        if o.columns > 1 {
            if !o.use_col_separator {
                o.col_sep_string = if o.join_lines {
                    b"\t".to_vec()
                } else {
                    b" ".to_vec()
                };
                self.col_sep_length = 1;
                o.use_col_separator = true;
            } else if !o.join_lines && self.col_sep_length == 1 && o.col_sep_string[0] == b'\t' {
                // 桁を揃える場合にタブの区切りは意味が無い
                o.col_sep_string = b" ".to_vec();
            }
            o.truncate_lines = true;
            if !(self.col_sep_length == 1 && o.col_sep_string[0] == b'\t') {
                o.untabify_input = true;
            }
            o.tabify_output = true;
        } else {
            o.storing_columns = false;
        }

        if o.join_lines {
            o.truncate_lines = false;
        }

        if o.numbered_lines {
            self.line_count = o.start_line_num;
            self.number_width = if o.number_separator == b'\t' {
                o.chars_per_number
                    .wrapping_add(tab_width(8, o.chars_per_number))
            } else {
                o.chars_per_number.wrapping_add(1)
            };
            if o.parallel_files {
                chars_used_by_number = self.number_width;
            }
        }

        let sep_chars = (o.columns - 1)
            .checked_mul(self.col_sep_length)
            .unwrap_or(i32::MAX);
        let useful_chars = o
            .chars_per_line
            .wrapping_sub(chars_used_by_number)
            .checked_sub(sep_chars)
            .unwrap_or(0);
        self.chars_per_column = useful_chars / o.columns;
        if self.chars_per_column < 1 {
            return Err(Stop::Fatal(b"page width too narrow".to_vec()));
        }
        Ok(())
    }

    /// GNU の `init_fps`。
    fn init_fps(&mut self, files: &[OsString]) -> Result<bool> {
        self.total_files = 0;
        self.readers.truncate(1);
        let columns = self.o.columns.max(0) as usize;
        // GNU と同じく段の配列を先に確保する (確保できなければ `memory exhausted`)。
        // 中身を書くのは、段を蓄える場合の大きさの検査 (`integer overflow`) の後にする
        self.cols = Vec::new();
        self.cols
            .try_reserve_exact(columns)
            .map_err(|_| memory_exhausted())?;

        if self.o.parallel_files {
            self.cols.resize(columns, Column::default());
            let mut p = 0;
            for name in files {
                if self.open_file(name, p)? {
                    p += 1;
                } else {
                    self.o.columns -= 1;
                }
            }
            if self.o.columns == 0 {
                return Ok(false);
            }
            self.init_header(b"", None);
        } else {
            self.cols.push(Column::default());
            if let Some(name) = files.first() {
                if !self.open_file(name, 0)? {
                    return Ok(false);
                }
                let fp = self.cols[0].fp;
                let meta = self.readers[fp]
                    .as_ref()
                    .and_then(|r| r.file())
                    .and_then(|f| f.metadata().ok());
                let bytes = osstr::to_bytes(name).into_owned();
                self.init_header(&bytes, Some(meta));
            } else {
                self.open_stdin(0);
                self.init_header(b"", None);
            }
            self.cols[0].lines_stored = 0;
            if self.o.storing_columns {
                self.store_cols_sizes()?;
            }
            let template = Column {
                name: Rc::clone(&self.cols[0].name),
                fp: self.cols[0].fp,
                status: Status::Open,
                full_page_printed: false,
                lines_stored: 0,
                ..Column::default()
            };
            self.cols.resize(columns, template);
        }
        self.files_ready_to_read = self.total_files;
        Ok(true)
    }

    /// 標準入力を段 `p` の入力にする。
    fn open_stdin(&mut self, p: usize) {
        if self.readers[0].is_none() {
            let reader = match fsh_common::stdin_file() {
                Ok(f) => Reader::new(Some(f)),
                Err(e) => Reader::with_error(e),
            };
            self.readers[0] = Some(reader);
        }
        let col = &mut self.cols[p];
        col.name = Rc::from(&b"standard input"[..]);
        col.fp = 0;
        col.status = Status::Open;
        col.full_page_printed = false;
        self.total_files += 1;
    }

    /// GNU の `open_file`。
    fn open_file(&mut self, name: &OsString, p: usize) -> Result<bool> {
        if name == "-" {
            self.open_stdin(p);
            return Ok(true);
        }
        let file = match InFile::open(name) {
            Ok(f) => Some(f),
            Err(e)
                if cfg!(windows)
                    && e.kind() == io::ErrorKind::PermissionDenied
                    && std::fs::metadata(name).is_ok_and(|m| m.is_dir()) =>
            {
                None
            }
            Err(e) => {
                self.failed_opens = true;
                if !self.o.ignore_failed_opens {
                    let msg = format!(
                        "{}: {}",
                        self.quotef(&osstr::to_bytes(name)),
                        io_error_message(&e)
                    );
                    self.out.report_error(msg);
                }
                return Ok(false);
            }
        };
        self.readers.push(Some(Reader::new(file)));
        let fp = self.readers.len() - 1;
        let col = &mut self.cols[p];
        col.name = Rc::from(&*osstr::to_bytes(name));
        col.fp = fp;
        col.status = Status::Open;
        col.full_page_printed = false;
        self.total_files += 1;
        Ok(true)
    }

    /// GNU の `init_funcs`。
    fn init_funcs(&mut self) {
        let mut h = self.o.chars_per_margin;
        let mut h_next = if !self.o.truncate_lines {
            ANYWHERE
        } else if self.o.parallel_files && self.o.numbered_lines {
            h.wrapping_add(self.chars_per_column)
                .wrapping_add(self.number_width)
        } else {
            h.wrapping_add(self.chars_per_column)
        };
        h = h.wrapping_add(self.col_sep_length);

        let columns = self.o.columns as usize;
        for i in 1..=columns {
            let last = i == columns;
            let p = &mut self.cols[i - 1];
            p.stored = if last {
                self.o.storing_columns && self.o.balance_columns
            } else {
                self.o.storing_columns
            };
            p.numbered = self.o.numbered_lines && (!self.o.parallel_files || i == 1);
            p.start_position = h;
            if last {
                break;
            }
            if !self.o.truncate_lines {
                h = ANYWHERE;
                h_next = ANYWHERE;
            } else {
                h = h_next.wrapping_add(self.col_sep_length);
                h_next = h.wrapping_add(self.chars_per_column);
            }
        }
    }

    /// GNU の `init_header`。`meta` はファイルのメタデータ (標準入力・`-m` では `None`)。
    fn init_header(&mut self, filename: &[u8], meta: Option<Option<std::fs::Metadata>>) {
        let desc = if filename == b"-" { None } else { meta };
        let t = match desc
            .as_ref()
            .and_then(|m| m.as_ref())
            .and_then(|m| Timespec::mtime(m).ok())
        {
            Some(t) => t,
            None => *self.now.get_or_insert_with(datetime::gettime),
        };
        self.date_text = match datetime::localtime_os(t.sec) {
            Some(tm) => {
                let mut text = Vec::new();
                strftime::fprintftime(
                    &mut text,
                    &self.o.date_format,
                    &Time {
                        tm: &tm,
                        ns: t.nsec,
                        tz: None,
                        secs: Some(t.sec),
                    },
                );
                text
            }
            None => format!("{}.{:09}", t.sec, t.nsec).into_bytes(),
        };
        self.file_text = match &self.o.custom_header {
            Some(h) => h.clone(),
            None if desc.is_none() => Vec::new(),
            None => filename.to_vec(),
        };
        self.header_width_available = self
            .o
            .chars_per_line
            .wrapping_sub(mbswidth(&self.date_text, self.utf8))
            .wrapping_sub(mbswidth(&self.file_text, self.utf8));
    }

    /// GNU の `init_store_cols` の大きさの計算 (`total_lines` と `chars_if_truncate`)。
    /// `int` に収まらなければ `integer overflow`。
    fn store_cols_sizes(&self) -> Result<(i32, i32)> {
        let overflow = || Stop::Fatal(b"integer overflow".to_vec());
        let total_lines = self
            .lines_per_body
            .checked_mul(self.o.columns)
            .ok_or_else(overflow)?;
        total_lines.checked_add(1).ok_or_else(overflow)?;
        let chars_per_column_1 = self.chars_per_column.checked_add(1).ok_or_else(overflow)?;
        let chars_if_truncate = total_lines
            .checked_mul(chars_per_column_1)
            .ok_or_else(overflow)?;
        Ok((total_lines, chars_if_truncate))
    }

    /// GNU の `init_store_cols`。
    fn init_store_cols(&mut self) -> Result<()> {
        let (total_lines, chars_if_truncate) = self.store_cols_sizes()?;
        let total_lines = total_lines as usize;
        self.line_vector = zeroed_vec(total_lines + 1)?;
        self.end_vector = zeroed_vec(total_lines)?;
        let cap = (chars_if_truncate as usize) * (usize::from(self.o.use_col_separator) + 1);
        self.buff = Vec::with_capacity(cap.min(1 << 20));
        Ok(())
    }

    // ---- ファイルの状態 ----

    /// GNU の `cols_ready_to_print`。
    fn cols_ready_to_print(&self) -> u32 {
        let storing = self.o.storing_columns;
        self.cols[..self.o.columns as usize]
            .iter()
            .filter(|q| {
                q.status == Status::Open
                    || q.status == Status::FfFound
                    || (storing && q.lines_stored > 0 && q.lines_to_print > 0)
            })
            .count() as u32
    }

    /// GNU の `close_file`。
    fn close_file(&mut self, p: usize) -> Result<()> {
        if self.cols[p].status == Status::Closed {
            return Ok(());
        }
        let fp = self.cols[p].fp;
        if let Some(e) = self.reader(fp).take_error() {
            let mut msg = self.quotef(&self.cols[p].name).into_bytes();
            msg.extend_from_slice(b": ");
            msg.extend_from_slice(io_error_message(&e).as_bytes());
            return Err(Stop::Fatal(msg));
        }
        if !self.o.parallel_files {
            let columns = self.o.columns as usize;
            for q in &mut self.cols[..columns] {
                q.status = Status::Closed;
                if q.lines_stored == 0 {
                    q.lines_to_print = 0;
                }
            }
        } else {
            self.cols[p].status = Status::Closed;
            self.cols[p].lines_to_print = 0;
        }
        self.files_ready_to_read -= 1;
        Ok(())
    }

    /// GNU の `hold_file`。
    fn hold_file(&mut self, p: usize) {
        if !self.o.parallel_files {
            let status = if self.o.storing_columns {
                Status::FfFound
            } else {
                Status::OnHold
            };
            let columns = self.o.columns as usize;
            for q in &mut self.cols[..columns] {
                q.status = status;
            }
        } else {
            self.cols[p].status = Status::OnHold;
        }
        self.cols[p].lines_to_print = 0;
        self.files_ready_to_read -= 1;
    }

    /// GNU の `reset_status`。
    fn reset_status(&mut self) {
        let columns = self.o.columns as usize;
        for p in &mut self.cols[..columns] {
            if p.status == Status::OnHold {
                p.status = Status::Open;
                self.files_ready_to_read += 1;
            }
        }
        if self.o.storing_columns {
            self.files_ready_to_read = i32::from(self.cols[0].status != Status::Closed);
        }
    }

    // ---- ページの出力 ----

    /// GNU の `init_page`。
    fn init_page(&mut self) -> Result<()> {
        let columns = self.o.columns as usize;
        if self.o.storing_columns {
            self.store_columns()?;
            for p in &mut self.cols[..columns - 1] {
                p.lines_to_print = p.lines_stored;
            }
            let lines_per_body = self.lines_per_body;
            let p = &mut self.cols[columns - 1];
            if self.o.balance_columns {
                p.lines_to_print = p.lines_stored;
            } else if p.status == Status::Open {
                p.lines_to_print = lines_per_body;
            } else {
                p.lines_to_print = 0;
            }
        } else {
            let lines_per_body = self.lines_per_body;
            for p in &mut self.cols[..columns] {
                p.lines_to_print = if p.status == Status::Open {
                    lines_per_body
                } else {
                    0
                };
            }
        }
        Ok(())
    }

    /// GNU の `align_column`。
    fn align_column(&mut self, p: usize) -> Result<()> {
        self.padding_not_printed = self.cols[p].start_position;
        if self.col_sep_length < self.padding_not_printed {
            self.pad_across_to(self.padding_not_printed - self.col_sep_length)?;
            self.padding_not_printed = ANYWHERE;
        }
        if self.o.use_col_separator {
            self.print_sep_string()?;
        }
        if self.cols[p].numbered {
            self.add_line_number(p)?;
        }
        Ok(())
    }

    /// GNU の `print_page`。続きのページがあれば真。
    fn print_page(&mut self) -> Result<bool> {
        self.init_page()?;
        if self.cols_ready_to_print() == 0 {
            return Ok(false);
        }
        if self.o.extremities {
            self.print_a_header = true;
        }
        self.pad_vertically = false;
        let mut pv = false;

        let mut lines_left_on_page = self.lines_per_body;
        if self.o.double_space {
            lines_left_on_page = lines_left_on_page.wrapping_mul(2);
        }

        while lines_left_on_page > 0 && self.cols_ready_to_print() > 0 {
            self.output_position = 0;
            self.spaces_not_printed = 0;
            self.separators_not_printed = 0;
            self.pad_vertically = false;
            self.align_empty_cols = false;
            self.empty_line = true;

            let columns = self.o.columns as usize;
            for p in 0..columns {
                self.input_position = 0;
                if self.cols[p].lines_to_print > 0 || self.cols[p].status == Status::FfFound {
                    self.ff_only = false;
                    self.padding_not_printed = self.cols[p].start_position;
                    let complete = if self.cols[p].stored {
                        self.print_stored(p)?
                    } else {
                        self.read_line(p)?
                    };
                    if !complete {
                        self.read_rest_of_line(p)?;
                    }
                    pv |= self.pad_vertically;

                    self.cols[p].lines_to_print -= 1;
                    if self.cols[p].lines_to_print <= 0 && self.cols_ready_to_print() == 0 {
                        break;
                    }

                    // 段 p の状態が OnHold か Closed になった
                    if self.o.parallel_files && self.cols[p].status != Status::Open {
                        if self.empty_line {
                            self.align_empty_cols = true;
                        } else if self.cols[p].status == Status::Closed
                            || (self.cols[p].status == Status::OnHold && self.ff_only)
                        {
                            self.align_column(p)?;
                        }
                    }
                } else if self.o.parallel_files {
                    if self.empty_line {
                        self.align_empty_cols = true;
                    } else {
                        self.align_column(p)?;
                    }
                }

                // 空の段にも区切りが必要
                if self.o.use_col_separator {
                    self.separators_not_printed += 1;
                }
            }

            if self.pad_vertically {
                self.out.push(b'\n')?;
                lines_left_on_page -= 1;
            }

            if self.cols_ready_to_print() == 0 && !self.o.extremities {
                break;
            }

            if self.o.double_space && pv {
                self.out.push(b'\n')?;
                lines_left_on_page -= 1;
            }
        }

        if lines_left_on_page == 0 {
            let columns = self.o.columns as usize;
            for p in &mut self.cols[..columns] {
                if p.status == Status::Open {
                    p.full_page_printed = true;
                }
            }
        }

        self.pad_vertically = pv;

        if self.pad_vertically && self.o.extremities {
            self.pad_down(lines_left_on_page.wrapping_add(LINES_PER_FOOTER) as u32)?;
        } else if self.o.keep_ff && self.print_a_ff {
            self.out.push(b'\x0c')?;
            self.print_a_ff = false;
        }

        self.page_number = self.page_number.wrapping_add(1);
        if self.o.last_page_number < self.page_number {
            return Ok(false);
        }

        self.reset_status();
        Ok(true)
    }

    /// GNU の `store_columns`。
    fn store_columns(&mut self) -> Result<()> {
        let mut line: usize = 0;
        let mut buff_start: usize = 0;
        self.buff.clear();

        let last_col = if self.o.balance_columns {
            self.o.columns as usize
        } else {
            self.o.columns as usize - 1
        };
        for p in &mut self.cols[..last_col] {
            p.lines_stored = 0;
        }

        let mut p = 0;
        while p < last_col && self.files_ready_to_read != 0 {
            self.cols[p].current_line = line;
            let mut j = self.lines_per_body;
            while j != 0 && self.files_ready_to_read != 0 {
                if self.cols[p].status == Status::Open {
                    self.input_position = 0;
                    if !self.read_line(p)? {
                        self.read_rest_of_line(p)?;
                    }
                    if self.cols[p].status == Status::Open || buff_start != self.buff.len() {
                        self.cols[p].lines_stored += 1;
                        self.line_vector[line] = buff_start;
                        self.end_vector[line] = self.input_position;
                        line += 1;
                        buff_start = self.buff.len();
                    }
                }
                j -= 1;
            }
            p += 1;
        }

        self.line_vector[line] = buff_start;

        if self.o.balance_columns {
            self.balance(line);
        }
        Ok(())
    }

    /// GNU の `balance`。
    fn balance(&mut self, total_stored: usize) {
        let columns = self.o.columns as usize;
        let mut first_line = 0;
        for (i, p) in self.cols[..columns].iter_mut().enumerate() {
            let mut lines = total_stored / columns;
            if i < total_stored % columns {
                lines += 1;
            }
            p.lines_stored = lines as i32;
            p.current_line = first_line;
            first_line += lines;
        }
    }

    /// 段 `p` の `char_func` (蓄えるか出力する)。
    #[inline(always)]
    fn char_func(&mut self, p: usize, c: u8) -> Result<()> {
        if self.cols[p].stored {
            self.buff.push(c);
            Ok(())
        } else {
            self.print_char(c)
        }
    }

    /// GNU の `add_line_number`。
    fn add_line_number(&mut self, p: usize) -> Result<()> {
        let cpn = self.o.chars_per_number.max(0) as usize;
        // sprintf ("%*d") の下位 cpn 桁 (上位の桁を切り捨てる)
        let mut digits = [b' '; 11];
        let mut v = self.line_number.unsigned_abs();
        let mut k = digits.len();
        loop {
            k -= 1;
            digits[k] = b'0' + (v % 10) as u8;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        if self.line_number < 0 {
            k -= 1;
            digits[k] = b'-';
        }
        let num = &digits[k..];
        self.line_number = self.line_number.wrapping_add(1);
        if cpn > num.len() {
            for _ in 0..cpn - num.len() {
                self.char_func(p, b' ')?;
            }
        }
        for &c in &num[num.len().saturating_sub(cpn)..] {
            self.char_func(p, c)?;
        }

        if self.o.columns > 1 {
            if self.o.number_separator == b'\t' {
                let mut i = self.number_width.wrapping_sub(self.o.chars_per_number);
                while i > 0 {
                    self.char_func(p, b' ')?;
                    i -= 1;
                }
            } else {
                self.char_func(p, self.o.number_separator)?;
            }
        } else {
            self.char_func(p, self.o.number_separator)?;
            if self.o.number_separator == b'\t' {
                self.output_position = self
                    .output_position
                    .wrapping_add(tab_width(self.o.chars_per_output_tab, self.output_position));
            }
        }

        if self.o.truncate_lines && !self.o.parallel_files {
            self.input_position = self.input_position.wrapping_add(self.number_width);
        }
        Ok(())
    }

    /// GNU の `pad_across_to`。
    fn pad_across_to(&mut self, position: i32) -> Result<()> {
        if self.o.tabify_output {
            self.spaces_not_printed = position.wrapping_sub(self.output_position);
        } else {
            let n = i64::from(position) - i64::from(self.output_position);
            if n > 0 {
                self.out.spaces(n as u64)?;
            }
            self.output_position = position;
        }
        Ok(())
    }

    /// GNU の `pad_down`。
    fn pad_down(&mut self, lines: u32) -> Result<()> {
        if self.o.use_form_feed {
            self.out.push(b'\x0c')?;
        } else {
            for _ in 0..lines {
                self.out.push(b'\n')?;
            }
        }
        Ok(())
    }

    /// GNU の `read_rest_of_line`。
    fn read_rest_of_line(&mut self, p: usize) -> Result<()> {
        let fp = self.cols[p].fp;
        loop {
            // 改行・改ページまでまとめて読み飛ばす
            let r = self.reader(fp);
            let buf = r.buffered();
            let n = scan::find_set(buf, b"\n\x0c").unwrap_or(buf.len());
            r.consume(n);
            let c = self.getc(fp)?;
            if c == NL {
                return Ok(());
            }
            if c == FF {
                let c = self.getc(fp)?;
                if c != NL {
                    self.ungetc(fp, c);
                }
                if self.o.keep_ff {
                    self.print_a_ff = true;
                }
                self.hold_file(p);
                return Ok(());
            }
            if c == EOF {
                return self.close_file(p);
            }
        }
    }

    /// GNU の `skip_read`。
    fn skip_read(&mut self, p: usize, column_number: usize) -> Result<()> {
        let fp = self.cols[p].fp;
        let mut single_ff = false;

        let mut c = self.getc(fp)?;
        if c == FF && self.cols[p].full_page_printed {
            c = self.getc(fp)?;
            if c == NL {
                c = self.getc(fp)?;
            }
        }
        self.cols[p].full_page_printed = false;

        if c == FF {
            single_ff = true;
        }
        if self.last_line {
            self.cols[p].full_page_printed = true;
        }

        while c != NL {
            if c == FF {
                if self.last_line {
                    if !self.o.parallel_files {
                        let columns = self.o.columns as usize;
                        for q in &mut self.cols[..columns] {
                            q.full_page_printed = false;
                        }
                    } else {
                        self.cols[p].full_page_printed = false;
                    }
                }
                let c2 = self.getc(fp)?;
                if c2 != NL {
                    self.ungetc(fp, c2);
                }
                self.hold_file(p);
                break;
            } else if c == EOF {
                self.close_file(p)?;
                break;
            }
            // 改行・改ページまでまとめて読み飛ばす
            let r = self.reader(fp);
            let buf = r.buffered();
            let n = scan::find_set(buf, b"\n\x0c").unwrap_or(buf.len());
            r.consume(n);
            c = self.getc(fp)?;
        }

        if self.o.skip_count && (!self.o.parallel_files || column_number == 1) && !single_ff {
            self.line_count = self.line_count.wrapping_add(1);
        }
        Ok(())
    }

    /// GNU の `print_white_space`。
    fn print_white_space(&mut self) -> Result<()> {
        white_space(
            &mut self.out,
            &mut self.output_position,
            &mut self.spaces_not_printed,
            self.o.output_tab_char,
            self.o.chars_per_output_tab,
        )
    }

    /// GNU の `print_sep_string`。
    fn print_sep_string(&mut self) -> Result<()> {
        if self.separators_not_printed <= 0 {
            if self.spaces_not_printed > 0 {
                self.print_white_space()?;
            }
            return Ok(());
        }
        // GNU は `l` を区切りごとに戻さないため、2 つ目以降の区切りは出力しない
        let mut l = self.col_sep_length;
        let mut s = 0;
        while self.separators_not_printed > 0 {
            while l > 0 {
                l -= 1;
                let c = self.o.col_sep_string[s];
                s += 1;
                if c == b' ' {
                    self.spaces_not_printed += 1;
                } else {
                    if self.spaces_not_printed > 0 {
                        self.print_white_space()?;
                    }
                    self.out.push(c)?;
                    self.output_position = self.output_position.wrapping_add(1);
                }
            }
            if self.spaces_not_printed > 0 {
                self.print_white_space()?;
            }
            self.separators_not_printed -= 1;
        }
        Ok(())
    }

    /// GNU の `print_char`。
    #[inline(always)]
    fn print_char(&mut self, c: u8) -> Result<()> {
        if self.o.tabify_output {
            if c == b' ' {
                self.spaces_not_printed += 1;
                return Ok(());
            } else if self.spaces_not_printed > 0 {
                self.print_white_space()?;
            }
            if !isprint(c) {
                if c == b'\x08' {
                    self.output_position = self.output_position.wrapping_sub(1);
                }
            } else {
                self.output_position = self.output_position.wrapping_add(1);
            }
        }
        self.out.push(c)?;
        Ok(())
    }

    /// GNU の `skip_to_page`。
    fn skip_to_page(&mut self, page: u64) -> Result<bool> {
        let columns = self.o.columns as usize;
        let mut n: u64 = 1;
        while n < page {
            for _ in 1..self.lines_per_body.max(1) {
                for j in 0..columns {
                    if self.cols[j].status == Status::Open {
                        self.skip_read(j, j + 1)?;
                    }
                }
            }
            self.last_line = true;
            for j in 0..columns {
                if self.cols[j].status == Status::Open {
                    self.skip_read(j, j + 1)?;
                }
            }

            if self.o.storing_columns {
                for p in &mut self.cols[..columns] {
                    if p.status != Status::Closed {
                        p.status = Status::OnHold;
                    }
                }
            }

            self.reset_status();
            self.last_line = false;

            if self.files_ready_to_read < 1 {
                self.out.report_error(format_args!(
                    "starting page number {page} exceeds page count {n}"
                ));
                break;
            }
            n += 1;
        }
        Ok(self.files_ready_to_read > 0)
    }

    /// GNU の `print_header`。
    fn print_header(&mut self) -> Result<()> {
        self.output_position = 0;
        self.pad_across_to(self.o.chars_per_margin)?;
        self.print_white_space()?;

        if self.page_number == 0 {
            return Err(Stop::Fatal(b"page number overflow".to_vec()));
        }

        let page_text = format!("Page {}", self.page_number);
        let available = self
            .header_width_available
            .wrapping_sub(page_text.len() as i32)
            .max(0);
        let lhs_spaces = available >> 1;
        let rhs_spaces = available - lhs_spaces;

        self.out.write(b"\n\n")?;
        self.out.spaces(self.o.chars_per_margin.max(0) as u64)?;
        self.out.write(&self.date_text)?;
        self.out.spaces(lhs_spaces.max(1) as u64)?;
        self.out.write(&self.file_text)?;
        self.out.spaces(rhs_spaces.max(1) as u64)?;
        self.out.write(page_text.as_bytes())?;
        self.out.write(b"\n\n\n")?;

        self.print_a_header = false;
        self.output_position = 0;
        Ok(())
    }

    /// GNU の `read_line`。行を最後まで処理したら真、段の幅で切り詰めたら偽。
    fn read_line(&mut self, p: usize) -> Result<bool> {
        let fp = self.cols[p].fp;
        let mut c = self.getc(fp)?;
        let mut last_input_position = self.input_position;

        if c == FF && self.cols[p].full_page_printed {
            c = self.getc(fp)?;
            if c == NL {
                c = self.getc(fp)?;
            }
        }
        self.cols[p].full_page_printed = false;

        let mut clump = Clump::Empty;
        match c {
            FF => {
                let c2 = self.getc(fp)?;
                if c2 != NL {
                    self.ungetc(fp, c2);
                }
                self.ff_only = true;
                if self.print_a_header && !self.o.storing_columns {
                    self.pad_vertically = true;
                    self.print_header()?;
                } else if self.o.keep_ff {
                    self.print_a_ff = true;
                }
                self.hold_file(p);
                return Ok(true);
            }
            EOF => {
                self.close_file(p)?;
                return Ok(true);
            }
            NL => {}
            _ => clump = self.char_to_clump(c as u8),
        }

        if self.o.truncate_lines && self.input_position > self.chars_per_column {
            self.input_position = last_input_position;
            return Ok(false);
        }

        if !self.cols[p].stored {
            self.pad_vertically = true;
            if self.print_a_header && !self.o.storing_columns {
                self.print_header()?;
            }
            if self.o.parallel_files && self.align_empty_cols {
                // 行頭の空の段を揃える
                let k = self.separators_not_printed;
                self.separators_not_printed = 0;
                for q in 0..k.max(0) as usize {
                    self.align_column(q)?;
                    self.separators_not_printed += 1;
                }
                self.padding_not_printed = self.cols[p].start_position;
                self.spaces_not_printed = if self.o.truncate_lines {
                    self.chars_per_column
                } else {
                    0
                };
                self.align_empty_cols = false;
            }
            if self.col_sep_length < self.padding_not_printed {
                self.pad_across_to(self.padding_not_printed - self.col_sep_length)?;
                self.padding_not_printed = ANYWHERE;
            }
            if self.o.use_col_separator {
                self.print_sep_string()?;
            }
        }

        if self.cols[p].numbered {
            self.add_line_number(p)?;
        }

        self.empty_line = false;
        if c == NL {
            return Ok(true);
        }

        self.print_clump(p, clump)?;

        let stored = self.cols[p].stored;
        let simple = self.simple_run_ok();
        let high = self.high_run_ok();
        loop {
            if simple {
                self.simple_run(fp, stored)?;
            }
            c = self.getc(fp)?;
            // 0x80 以上のバイトの並び (日本語など) は、まとめて処理する
            if c >= 0x80 && high && self.high_run(fp, c as u8, stored)? {
                continue;
            }
            match c {
                NL => return Ok(true),
                FF => {
                    let c2 = self.getc(fp)?;
                    if c2 != NL {
                        self.ungetc(fp, c2);
                    }
                    if self.o.keep_ff {
                        self.print_a_ff = true;
                    }
                    self.hold_file(p);
                    return Ok(true);
                }
                EOF => {
                    self.close_file(p)?;
                    return Ok(true);
                }
                _ => {}
            }

            last_input_position = self.input_position;
            let clump = self.char_to_clump(c as u8);
            if self.o.truncate_lines && self.input_position > self.chars_per_column {
                self.input_position = last_input_position;
                return Ok(false);
            }
            self.print_clump(p, clump)?;
        }
    }

    /// [`Pr::simple_run`] を使えるか (入力のタブ文字が空白以外の表示可能な文字でない)。
    #[inline(always)]
    fn simple_run_ok(&self) -> bool {
        !(0x21..0x7f).contains(&self.o.input_tab_char) && self.o.input_tab_char != b' '
    }

    /// 幅 1 の単純なバイト (表示可能な ASCII) の並びを、`char_to_clump` と `print_clump` を
    /// 1 バイトずつ呼んだのと同じ結果になるようにまとめて処理する。
    #[inline(always)]
    fn simple_run(&mut self, fp: usize, stored: bool) -> Result<()> {
        let limit = if self.o.truncate_lines {
            let room = i64::from(self.chars_per_column) - i64::from(self.input_position);
            if room <= 0 {
                return Ok(());
            }
            room as usize
        } else {
            usize::MAX
        };
        let r = self.readers[fp].as_mut().expect("reader");
        let buf = r.buffered();
        let max = buf.len().min(limit);
        let n = simple_len(&buf[..max], true);
        if n == 0 {
            return Ok(());
        }
        if stored {
            self.buff.extend_from_slice(&buf[..n]);
        } else if self.o.tabify_output {
            tabify_run(
                &mut self.out,
                &buf[..n],
                &mut self.output_position,
                &mut self.spaces_not_printed,
                self.o.output_tab_char,
                self.o.chars_per_output_tab,
            )?;
        } else {
            self.out.write(&buf[..n])?;
        }
        self.input_position = self.input_position.wrapping_add(n as i32);
        self.reader(fp).consume(n);
        Ok(())
    }

    /// [`Pr::high_run`] を使えるか (0x80 以上のバイトをそのまま出力し、タブ文字でもない)。
    #[inline(always)]
    fn high_run_ok(&self) -> bool {
        !(self.o.use_esc_sequence || self.o.use_cntrl_prefix || self.o.input_tab_char >= 0x80)
    }

    /// 0x80 以上のバイト (GNU と同じく幅 0) の並び (読み終えた `first` とその続き) を、`char_to_clump` と
    /// `print_clump` を 1 バイトずつ呼んだのと同じ結果になるようにまとめて処理する。
    ///
    /// 行番号などで既に段の幅を超えていれば、幅 0 の文字でも切り詰めになるので、何もせずに偽を返す。
    #[inline(never)]
    fn high_run(&mut self, fp: usize, first: u8, stored: bool) -> Result<bool> {
        if self.o.truncate_lines && self.input_position > self.chars_per_column {
            return Ok(false);
        }
        if stored {
            self.buff.push(first);
        } else {
            self.print_char(first)?;
        }
        let buf = self.readers[fp].as_ref().expect("reader").buffered();
        let n = high_len(buf);
        if stored {
            self.buff.extend_from_slice(&buf[..n]);
        } else {
            self.out.write(&buf[..n])?;
        }
        self.reader(fp).consume(n);
        Ok(true)
    }

    /// GNU の `print_stored`。
    fn print_stored(&mut self, p: usize) -> Result<bool> {
        let line = self.cols[p].current_line;
        self.cols[p].current_line += 1;
        let first = self.line_vector.get(line).copied().unwrap_or(0);
        let last = self.line_vector.get(line + 1).copied().unwrap_or(first);

        self.pad_vertically = true;
        if self.print_a_header {
            self.print_header()?;
        }

        if self.cols[p].status == Status::FfFound {
            let columns = self.o.columns as usize;
            for q in &mut self.cols[..columns] {
                q.status = Status::OnHold;
            }
            if self.cols[0].lines_to_print <= 0 {
                if !self.o.extremities {
                    self.pad_vertically = false;
                }
                return Ok(true);
            }
        }

        if self.col_sep_length < self.padding_not_printed {
            self.pad_across_to(self.padding_not_printed - self.col_sep_length)?;
            self.padding_not_printed = ANYWHERE;
        }
        if self.o.use_col_separator {
            self.print_sep_string()?;
        }

        if first < last && last <= self.buff.len() {
            let mut i = first;
            if self.o.tabify_output {
                while i < last {
                    // 表示可能な ASCII の並びはまとめて出力する
                    let n = simple_len(&self.buff[i..last], true);
                    if n > 0 {
                        tabify_run(
                            &mut self.out,
                            &self.buff[i..i + n],
                            &mut self.output_position,
                            &mut self.spaces_not_printed,
                            self.o.output_tab_char,
                            self.o.chars_per_output_tab,
                        )?;
                        i += n;
                        continue;
                    }
                    // 0x80 以上のバイトの並びは位置を変えないので、続きもまとめて出力する
                    let n = high_len(&self.buff[i..last]);
                    if n > 0 {
                        self.print_char(self.buff[i])?;
                        self.out.write(&self.buff[i + 1..i + n])?;
                        i += n;
                        continue;
                    }
                    let c = self.buff[i];
                    self.print_char(c)?;
                    i += 1;
                }
            } else {
                self.out.write(&self.buff[first..last])?;
            }
        }

        if self.spaces_not_printed == 0 {
            let line_end = self.end_vector.get(line).copied().unwrap_or(0);
            self.output_position = self.cols[p].start_position.wrapping_add(line_end);
            if self.cols[p].start_position - self.col_sep_length == self.o.chars_per_margin {
                self.output_position = self.output_position.wrapping_sub(self.col_sep_length);
            }
        }
        Ok(true)
    }

    /// GNU の `char_to_clump`。`input_position` を変換後の幅だけ進める。
    #[inline(always)]
    fn char_to_clump(&mut self, c: u8) -> Clump {
        let o = &self.o;
        let width: i32;
        let clump;
        if c == o.input_tab_char || c == b'\t' {
            let chars_per_c = if c == o.input_tab_char {
                o.chars_per_input_tab
            } else {
                8
            };
            width = tab_width(chars_per_c, self.input_position);
            clump = if o.untabify_input {
                Clump::Spaces(width)
            } else {
                Clump::One(c)
            };
        } else if !isprint(c) {
            if o.use_esc_sequence || (o.use_cntrl_prefix && c >= 0o200) {
                width = 4;
                clump = Clump::Seq(
                    [
                        b'\\',
                        b'0' + (c >> 6),
                        b'0' + ((c >> 3) & 7),
                        b'0' + (c & 7),
                    ],
                    4,
                );
            } else if o.use_cntrl_prefix {
                width = 2;
                clump = Clump::Seq([b'^', c ^ 0o100, 0, 0], 2);
            } else if c == b'\x08' {
                width = -1;
                clump = Clump::One(c);
            } else {
                width = 0;
                clump = Clump::One(c);
            }
        } else {
            width = 1;
            clump = Clump::One(c);
        }

        if width < 0 && self.input_position == 0 {
            self.input_position = 0;
            return Clump::Empty;
        } else if width < 0 && self.input_position <= -width {
            self.input_position = 0;
        } else {
            self.input_position = self.input_position.wrapping_add(width);
        }
        clump
    }

    /// GNU の `print_clump`。
    #[inline(always)]
    fn print_clump(&mut self, p: usize, clump: Clump) -> Result<()> {
        match clump {
            Clump::Empty => Ok(()),
            Clump::One(c) => self.char_func(p, c),
            Clump::Seq(s, n) => {
                for &c in &s[..usize::from(n)] {
                    self.char_func(p, c)?;
                }
                Ok(())
            }
            Clump::Spaces(n) => {
                if n <= 0 {
                    return Ok(());
                }
                if self.cols[p].stored {
                    self.buff.resize(self.buff.len() + n as usize, b' ');
                } else if self.o.tabify_output {
                    self.spaces_not_printed = self.spaces_not_printed.wrapping_add(n);
                } else {
                    self.out.spaces(n as u64)?;
                }
                Ok(())
            }
        }
    }
}

/// GNU の `xalloc_die` のメッセージ。
fn memory_exhausted() -> Stop {
    Stop::Fatal(b"memory exhausted".to_vec())
}

/// 0 で埋めた長さ `n` の `Vec`。確保できなければ `memory exhausted`。
fn zeroed_vec<T: Clone + Default>(n: usize) -> Result<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| memory_exhausted())?;
    v.resize(n, T::default());
    Ok(v)
}

/// GNU の `print_white_space`: 位置 `output_position` から `spaces_not_printed` 桁分の空白を、
/// 2 桁以上進むならタブ (`tab`、幅 `cpt`) を使って出力する。
fn white_space(
    out: &mut Out,
    output_position: &mut i32,
    spaces_not_printed: &mut i32,
    tab: u8,
    cpt: i32,
) -> Result<()> {
    let mut h_old = *output_position;
    let goal = h_old.wrapping_add(*spaces_not_printed);
    while goal.wrapping_sub(h_old) > 1 {
        let h_new = h_old.wrapping_add(tab_width(cpt, h_old));
        if h_new > goal {
            break;
        }
        out.push(tab)?;
        h_old = h_new;
    }
    let n = i64::from(goal) - i64::from(h_old);
    if n > 0 {
        out.spaces(n as u64)?;
    }
    *output_position = goal;
    *spaces_not_printed = 0;
    Ok(())
}

/// 空白をタブにまとめながら `data` (空白と、空白以外の表示可能な ASCII だけからなる) を出力する
/// (GNU の `print_char` を 1 バイトずつ呼んだのと同じ結果)。
#[inline(always)]
fn tabify_run(
    out: &mut Out,
    data: &[u8],
    output_position: &mut i32,
    spaces_not_printed: &mut i32,
    tab: u8,
    cpt: i32,
) -> Result<()> {
    let mut i = 0;
    while i < data.len() {
        if data[i] == b' ' {
            let k = data[i..]
                .iter()
                .position(|&b| b != b' ')
                .unwrap_or(data.len() - i);
            *spaces_not_printed = spaces_not_printed.wrapping_add(k as i32);
            i += k;
        } else {
            let k = data[i..]
                .iter()
                .position(|&b| b == b' ')
                .unwrap_or(data.len() - i);
            if *spaces_not_printed > 0 {
                white_space(out, output_position, spaces_not_printed, tab, cpt)?;
            }
            *output_position = output_position.wrapping_add(k as i32);
            out.write(&data[i..i + k])?;
            i += k;
        }
    }
    Ok(())
}

/// `buf` の先頭から続く単純なバイト (`0x21..=0x7e`、`spaces` が真なら空白も) の数。
#[inline(always)]
fn simple_len(buf: &[u8], spaces: bool) -> usize {
    let lo: u8 = if spaces { 0x20 } else { 0x21 };
    let mut i = 0;
    // 8 バイトずつ、すべてが範囲内かを調べる
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGHS: u64 = 0x8080_8080_8080_8080;
    let below = ONES * u64::from(lo);
    while i + 8 <= buf.len() {
        let x = u64::from_le_bytes(buf[i..i + 8].try_into().expect("8 bytes"));
        // lo 未満のバイトがあるか (x < lo のバイトで最上位ビットが立つ)
        let lt = x.wrapping_sub(below) & !x & HIGHS;
        // 0x7f 以上のバイトがあるか
        let ge = ((x & !HIGHS).wrapping_add(ONES) | x) & HIGHS;
        if lt | ge != 0 {
            break;
        }
        i += 8;
    }
    while i < buf.len() && (lo..0x7f).contains(&buf[i]) {
        i += 1;
    }
    i
}

/// `buf` の先頭から続く 0x80 以上のバイトの数。
#[inline(always)]
fn high_len(buf: &[u8]) -> usize {
    const HIGHS: u64 = 0x8080_8080_8080_8080;
    let mut i = 0;
    while let Some(chunk) = buf[i..].first_chunk::<8>() {
        let ascii = !u64::from_le_bytes(*chunk) & HIGHS;
        if ascii != 0 {
            return i + (ascii.trailing_zeros() / 8) as usize;
        }
        i += 8;
    }
    i + buf[i..].iter().take_while(|&&b| b >= 0x80).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_len_matches_bytewise() {
        let mut data = Vec::new();
        for i in 0..2000u32 {
            data.push((i.wrapping_mul(2_654_435_761) >> 13) as u8);
        }
        for spaces in [false, true] {
            let lo = if spaces { 0x20 } else { 0x21 };
            for start in 0..data.len() {
                let slice = &data[start..];
                let expected = slice
                    .iter()
                    .position(|b| !(lo..0x7f).contains(b))
                    .unwrap_or(slice.len());
                assert_eq!(simple_len(slice, spaces), expected);
            }
        }
        for start in 0..data.len() {
            let slice = &data[start..];
            let expected = slice.iter().take_while(|&&b| b >= 0x80).count();
            assert_eq!(high_len(slice), expected);
        }
        for n in 0..20 {
            let mut data = vec![0x80; n];
            assert_eq!(high_len(&data), n);
            data.push(0x7f);
            assert_eq!(high_len(&data), n);
        }
        assert_eq!(simple_len(b"hello world\n", false), 5);
        assert_eq!(simple_len(b"hello world\n", true), 11);
    }
}
