//! 分割の本体 (GNU 9.4 の split.c の各方式をそのまま移したもの)。
//!
//! 出力ファイルの作成 (`create`)・クローズ (`closeout`)・書き込み (`cwrite`) と、
//! 方式ごとの関数 (`lines_split`・`bytes_split`・`line_bytes_split`・`lines_chunk_split`・
//! `bytes_chunk_extract`・`lines_rr`) を持つ。

use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::process::{Command, Stdio};

use fsh_common::fastcopy::{self, Outcome};
use fsh_common::io_error_message;
use fsh_common::osstr;
use fsh_common::quote::{shell_quote, Style};

use crate::args::Options;
use crate::names::{NameError, NameGen};
use crate::output::{ChildState, Fatal, Stream, Target};
use crate::sys::{self, FileId};

/// カーネル内でのコピーを使う最小のバイト数。小さい分割ではファイルの作成の方が重く、
/// サイズの確認の分だけ遅くなるため、read/write で処理する。
const FAST_COPY_MIN: i64 = 64 * 1024;

/// 開いている出力 (GNU の `output_desc` と `filter_pid`)。
struct Output {
    target: Target,
    child: ChildState,
}

/// 出力の作成の失敗。
enum CreateError {
    /// ファイルを開けない (呼び出し側が名前を付けて報告する)。
    Io(io::Error),
    Fatal(Fatal),
}

impl From<Fatal> for CreateError {
    fn from(e: Fatal) -> Self {
        CreateError::Fatal(e)
    }
}

/// `-n r/N` の出力ファイル 1 つ分 (GNU の `of_t`)。
struct RrFile {
    name: Vec<u8>,
    state: RrState,
    child: ChildState,
}

enum RrState {
    /// まだ作成していない (`OFD_NEW`)。
    New,
    Open(Stream),
    /// 閉じた。次は追記で開き直す (`OFD_APPEND`)。
    Append,
}

/// 分割の状態。
pub struct Splitter<'a> {
    opts: &'a Options,
    utf8: bool,
    input: File,
    in_id: Option<FileId>,
    /// エラーメッセージ用の入力名 (`quotef (infile)`)。
    infile_q: String,
    names: NameGen,
    cur: Option<Output>,
    /// 標準出力 (`--verbose` と `-n r/K/N` の stdio のバッファ)。
    pub stdout: Stream,
    buf: Vec<u8>,
    /// 標準出力への `--verbose` の表示で起きたエラー (終了時に報告する)。
    pub stdout_error: Option<io::Error>,
    /// フィルタへの書き込みで EPIPE を無視したことがあるか (GNU で `errno` に残る値)。
    epipe_seen: bool,
    /// 入力から出力ファイルへカーネル内でコピーできるか。
    fast_copy: bool,
}

/// `read` (EINTR は再試行する)。
fn read_retry(input: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        match input.read(buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            r => return r,
        }
    }
}

/// `bytes` の最初の `NUL` までを `OsStr` にする (環境変数の値に使う)。
fn os_from_bytes(bytes: &[u8]) -> OsString {
    osstr::from_bytes(bytes)
}

impl<'a> Splitter<'a> {
    pub fn new(
        opts: &'a Options,
        utf8: bool,
        input: File,
        stdout: Stream,
        bufsize: usize,
        regular_input: bool,
    ) -> Splitter<'a> {
        let in_id = sys::file_id(&input);
        let infile_q = shell_quote(&osstr::to_bytes(&opts.infile), Style::IfNeeded, utf8);
        let names = NameGen::new(
            osstr::to_bytes(&opts.outbase).into_owned(),
            opts.additional_suffix.clone(),
            opts.suffix_alphabet,
            opts.suffix_length,
            opts.suffix_auto,
            opts.numeric_suffix_start.clone(),
        );
        Splitter {
            opts,
            utf8,
            input,
            in_id,
            infile_q,
            names,
            cur: None,
            stdout,
            buf: vec![0; bufsize],
            stdout_error: None,
            epipe_seen: false,
            fast_copy: cfg!(target_os = "linux") && regular_input && opts.filter.is_none(),
        }
    }

    fn quotef(&self, name: &[u8]) -> String {
        shell_quote(name, Style::IfNeeded, self.utf8)
    }

    /// `error (EXIT_FAILURE, errno, "%s", quotef (name))`。
    fn name_error(&self, name: &[u8], e: &io::Error) -> Fatal {
        Fatal::new(format!("{}: {}", self.quotef(name), io_error_message(e)))
    }

    /// 入力の読み込みエラー。
    fn input_error(&self, e: &io::Error) -> Fatal {
        Fatal::new(format!("{}: {}", self.infile_q, io_error_message(e)))
    }

    /// GNU の `write_error`。
    fn write_error(e: &io::Error) -> Fatal {
        if fsh_common::is_broken_pipe(e) {
            Fatal::BrokenPipe
        } else {
            Fatal::new(format!("write error: {}", io_error_message(e)))
        }
    }

    /// 書き込みエラーを無視してよいか (フィルタへの EPIPE)。
    fn ignorable(&self, e: &io::Error) -> bool {
        self.opts.filter.is_some() && fsh_common::is_broken_pipe(e)
    }

    fn read_input(&mut self, len: usize) -> Result<usize, Fatal> {
        let len = len.min(self.buf.len());
        read_retry(&mut self.input, &mut self.buf[..len]).map_err(|e| self.input_error(&e))
    }

    /// 標準出力に直接書く (`full_write (STDOUT_FILENO, ...)`)。
    fn write_stdout_direct(&mut self, range: std::ops::Range<usize>) -> io::Result<()> {
        let Splitter { stdout, buf, .. } = self;
        stdout.target.write_all(&buf[range])
    }

    /// 次のファイル名を作る (名前の長さの確認を含む)。
    fn next_file_name(&mut self) -> Result<(), Fatal> {
        match self.names.next_name() {
            Ok(true) => {
                if let Err(e) = sys::check_name_max(self.names.current()) {
                    return Err(self.name_error(self.names.current(), &e));
                }
                Ok(())
            }
            Ok(false) => Ok(()),
            Err(NameError::Exhausted) => Err(Fatal::new("output file suffixes exhausted")),
            Err(NameError::NoMemory) => Err(Fatal::new("memory exhausted")),
        }
    }

    /// `--verbose` の表示。GNU と同じく fprintf の失敗はその場では報告せず、
    /// 終了時 (close_stdout) に報告する。
    ///
    /// ただしフィルタを使わない場合の EPIPE は、GNU では SIGPIPE で終了する場面なので、
    /// その場で静かに終了する。
    fn verbose(&mut self, msg: String) -> Result<(), Fatal> {
        if let Err(e) = self.stdout.write(msg.as_bytes()) {
            if self.opts.filter.is_none() && fsh_common::is_broken_pipe(&e) {
                return Err(Fatal::BrokenPipe);
            }
            self.stdout_error.get_or_insert(e);
        }
        Ok(())
    }

    /// GNU の `create`。ファイルを作成する (またはフィルタを起動する)。
    fn create(&mut self, name: &[u8]) -> Result<Output, CreateError> {
        let Some(filter) = &self.opts.filter else {
            if self.opts.verbose {
                let msg = format!(
                    "creating file {}\n",
                    shell_quote(name, Style::Always, self.utf8)
                );
                self.verbose(msg)?;
            }
            let path = os_from_bytes(name);
            let file = match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(f) => return Ok(file_output(f)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(&path)
                    .map_err(CreateError::Io)?,
                Err(e) => return Err(CreateError::Io(e)),
            };
            let meta = file.metadata().map_err(|e| {
                Fatal::new(format!(
                    "failed to stat {}: {}",
                    shell_quote(name, Style::Always, self.utf8),
                    io_error_message(&e)
                ))
            })?;
            if self.in_id.is_some() && sys::file_id(&file) == self.in_id {
                return Err(Fatal::new(format!(
                    "{} would overwrite input; aborting",
                    shell_quote(name, Style::Always, self.utf8)
                ))
                .into());
            }
            let regularish = meta.is_file();
            if !(regularish && meta.len() == 0) {
                if let Err(e) = file.set_len(0) {
                    if regularish {
                        return Err(Fatal::new(format!(
                            "{}: error truncating: {}",
                            self.quotef(name),
                            io_error_message(&e)
                        ))
                        .into());
                    }
                }
            }
            return Ok(file_output(file));
        };

        let shell = shell_program();
        if self.opts.verbose {
            let msg = format!("executing with FILE={}\n", self.quotef(name));
            self.verbose(msg)?;
        }
        let mut cmd = Command::new(&shell);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let shell_bytes = osstr::to_bytes(&shell);
            let base = last_component(&shell_bytes);
            cmd.arg0(os_from_bytes(base));
        }
        cmd.arg("-c")
            .arg(filter)
            .env("FILE", os_from_bytes(name))
            .stdin(Stdio::piped());
        // 起動時に閉じていた標準出力・標準エラー出力は、GNU と同じく閉じたまま子に渡す
        #[cfg(unix)]
        fsh_common::stdfds::close_in_child(&mut cmd, &[1, 2]);
        match cmd.spawn() {
            Ok(mut child) => {
                let stdin = child.stdin.take().map_or(Target::Dead, Target::Pipe);
                Ok(Output {
                    target: stdin,
                    child: ChildState::Running(child),
                })
            }
            Err(e) if sys::is_fd_exhausted(&e) => {
                // パイプを作れない (GNU の `pipe` の失敗)
                Err(Fatal::new(format!("failed to create pipe: {}", io_error_message(&e))).into())
            }
            Err(e) => {
                // GNU では fork した子が exec に失敗してエラーを表示し、終了コード 1 で終わる
                // (子の error() が親から複製した stdout のバッファも書き出す)
                let pending = self.stdout.pending().to_vec();
                let _ = self.stdout.target.write_all(&pending);
                let mut msg = b"failed to run command: \"".to_vec();
                msg.extend_from_slice(&osstr::to_bytes(&shell));
                msg.extend_from_slice(b" -c ");
                msg.extend_from_slice(&osstr::to_bytes(filter));
                msg.extend_from_slice(b"\": ");
                msg.extend_from_slice(io_error_message(&e).as_bytes());
                fsh_common::report_error_bytes(crate::PROG, &msg);
                Ok(Output {
                    target: Target::Dead,
                    child: ChildState::SpawnFailed,
                })
            }
        }
    }

    /// GNU の `closeout` のうち、子プロセスを待つ部分。
    fn wait_child(&self, child: ChildState, name: &[u8]) -> Result<(), Fatal> {
        let filter =
            || osstr::to_bytes(self.opts.filter.as_deref().unwrap_or(OsStr::new(""))).into_owned();
        let exit_msg = |code: i32| {
            let mut msg = format!(
                "with FILE={}, exit {code} from command: ",
                self.quotef(name)
            )
            .into_bytes();
            msg.extend_from_slice(&filter());
            Fatal::Exit {
                msg,
                // Windows では 255 を超える終了コードもあるため、u8 に収まらなければ 1 にする
                code: u8::try_from(code).ok().filter(|&c| c != 0).unwrap_or(1),
            }
        };
        let mut child = match child {
            ChildState::None => return Ok(()),
            ChildState::SpawnFailed => return Err(exit_msg(1)),
            ChildState::Running(c) => c,
        };
        let status = loop {
            match child.wait() {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    return Err(Fatal::new(format!(
                        "waiting for child process: {}",
                        io_error_message(&e)
                    )));
                }
                Ok(s) => break s,
            }
        };
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            if let Some(sig) = status.signal() {
                if sig == libc::SIGPIPE {
                    return Ok(());
                }
                let mut msg = format!(
                    "with FILE={}, signal {} from command: ",
                    self.quotef(name),
                    fsh_common::signal::sig2str_or_number(sig)
                )
                .into_bytes();
                msg.extend_from_slice(&filter());
                return Err(Fatal::Exit {
                    msg,
                    code: (sig + 128) as u8,
                });
            }
        }
        match status.code() {
            Some(0) => Ok(()),
            Some(ex) => Err(exit_msg(ex)),
            // 実際には到達しない (GNU は状態の値を ` (0x%X)` で付けるが、ここでは付けない)
            None => Err(Fatal::new("unknown status from command")),
        }
    }

    /// 現在の出力を閉じる (GNU の `closeout (nullptr, output_desc, filter_pid, outfile)`)。
    pub fn close_current(&mut self) -> Result<(), Fatal> {
        if let Some(out) = self.cur.take() {
            drop(out.target);
            let name = self.names.current().to_vec();
            self.wait_child(out.child, &name)?;
        }
        Ok(())
    }

    /// GNU の `cwrite`。`new_file` なら次の出力を開く。`data` が `None` なら空のファイルを作る
    /// (`-e` なら作らない)。書き込めたら `Ok(true)`、フィルタが終了していたら `Ok(false)`。
    fn cwrite(
        &mut self,
        new_file: bool,
        data: Option<std::ops::Range<usize>>,
    ) -> Result<bool, Fatal> {
        if new_file {
            if data.is_none() && self.opts.elide_empty_files {
                return Ok(true);
            }
            self.close_current()?;
            self.next_file_name()?;
            let name = self.names.current().to_vec();
            match self.create(&name) {
                Ok(out) => self.cur = Some(out),
                Err(CreateError::Io(e)) => return Err(self.name_error(&name, &e)),
                Err(CreateError::Fatal(f)) => return Err(f),
            }
        }
        let Some(range) = data else {
            return Ok(true);
        };
        let Splitter { cur, buf, .. } = self;
        let out = cur.as_mut().expect("output is open");
        match out.target.write_all(&buf[range]) {
            Ok(()) => Ok(true),
            Err(e) if self.ignorable(&e) => {
                self.epipe_seen = true;
                Ok(false)
            }
            Err(e) => Err(self.name_error(self.names.current(), &e)),
        }
    }

    /// `cwrite` で保持バッファ (`-C` の hold) を書く。
    fn cwrite_bytes(&mut self, new_file: bool, data: &[u8]) -> Result<bool, Fatal> {
        if new_file {
            self.cwrite(true, Some(0..0))?;
        }
        let out = self.cur.as_mut().expect("output is open");
        match out.target.write_all(data) {
            Ok(()) => Ok(true),
            Err(e) if self.ignorable(&e) => {
                self.epipe_seen = true;
                Ok(false)
            }
            Err(e) => Err(self.name_error(self.names.current(), &e)),
        }
    }

    /// 入力にまだデータがあるか (通常ファイルの位置とサイズで判断する。高速化用)。
    fn input_has_more(&mut self) -> bool {
        let Ok(pos) = self.input.stream_position() else {
            return false;
        };
        self.input.metadata().is_ok_and(|m| m.len() > pos)
    }

    /// GNU の `input_file_size`。入力の (現在位置からの) サイズを求める。
    ///
    /// 先頭のバッファ 1 つ分を読み、それで終わらなければ、通常ファイル等は `lseek` で
    /// 終わりの位置を調べる。位置を調べられない入力 (パイプ等) は残りを一時ファイルに
    /// コピーし、それを入力にする。戻り値はサイズと、バッファに読んだ先頭のデータの長さ
    /// (`None` なら読んだ分を戻した)。
    pub fn input_file_size(&mut self, usable_st_size: bool) -> io::Result<(i64, Option<usize>)> {
        let bufsize = self.buf.len();
        let mut size = 0usize;
        loop {
            let n = read_retry(&mut self.input, &mut self.buf[size..])?;
            if n == 0 {
                return Ok((size as i64, Some(size)));
            }
            size += n;
            if size >= bufsize {
                break;
            }
        }

        let st_size = self.input.metadata().map(|m| m.len()).unwrap_or(0);
        let mut seeked = None;
        if !(usable_st_size && st_size < size as u64) {
            if let Ok(cur) = self.input.stream_position() {
                if cur >= size as u64 {
                    if let Ok(end) = self.input.seek(SeekFrom::End(0)) {
                        seeked = Some((cur, end));
                    }
                }
            }
        }
        let Some((cur, end)) = seeked else {
            let end = self.copy_to_tmpfile()?;
            let total = (size as u64)
                .checked_add(end)
                .filter(|&t| t <= i64::MAX as u64)
                .ok_or_else(|| io::Error::from_raw_os_error(eoverflow()))?;
            if end > 0 {
                self.input.seek(SeekFrom::Start(0))?;
            }
            return Ok((total as i64, Some(bufsize)));
        };
        let mut total = size as u64;
        if cur < end {
            total = total
                .checked_add(end - cur)
                .filter(|&t| t <= i64::MAX as u64)
                .ok_or_else(|| io::Error::from_raw_os_error(eoverflow()))?;
        }
        // 読んだ先頭のデータは戻して読み直す (カーネル内でのコピーを使えるようにする)
        if self.input.seek(SeekFrom::Start(cur - size as u64)).is_ok() {
            return Ok((total as i64, None));
        }
        if cur < end {
            self.input.seek(SeekFrom::Start(cur))?;
        }
        Ok((total as i64, Some(bufsize)))
    }

    /// GNU の `copy_to_tmpfile`。入力の残りを一時ファイルにコピーし、それを入力にする。
    fn copy_to_tmpfile(&mut self) -> io::Result<u64> {
        let mut tmp = temp_file()?;
        let mut copied: u64 = 0;
        let outcome = fastcopy::copy(&self.input, &tmp);
        if outcome == Outcome::Done {
            copied = tmp.stream_position()?;
        } else {
            copied += tmp.stream_position()?;
            let mut buf = vec![0u8; self.buf.len()];
            loop {
                let n = read_retry(&mut self.input, &mut buf)?;
                if n == 0 {
                    break;
                }
                io::Write::write_all(&mut tmp, &buf[..n])?;
                copied += n as u64;
            }
        }
        self.input = tmp;
        Ok(copied)
    }

    /// `-l N` / `-N` (GNU の `lines_split`)。
    pub fn lines_split(&mut self, n_lines: i64) -> Result<(), Fatal> {
        let eol = self.opts.eolchar;
        let n_lines = n_lines as u64;
        let mut new_file_flag = true;
        let mut n: u64 = 0;
        loop {
            let n_read = self.read_input(usize::MAX)?;
            let mut bp = 0;
            let mut bp_out = 0;
            loop {
                match find_nth(&self.buf[bp..n_read], eol, n_lines - n) {
                    Ok(pos) => {
                        bp += pos + 1;
                        self.cwrite(new_file_flag, Some(bp_out..bp))?;
                        bp_out = bp;
                        new_file_flag = true;
                        n = 0;
                    }
                    Err(count) => {
                        n += count;
                        if bp_out != n_read {
                            self.cwrite(new_file_flag, Some(bp_out..n_read))?;
                            new_file_flag = false;
                        }
                        break;
                    }
                }
            }
            if n_read == 0 {
                return Ok(());
            }
        }
    }

    /// `-b SIZE` / `-n N` (GNU の `bytes_split`)。各ファイルは `n_bytes` バイトで、
    /// 最初の `rem_bytes` 個は 1 バイト多い。`max_files` が 0 でなければその数のファイルを作る。
    pub fn bytes_split(
        &mut self,
        n_bytes: i64,
        rem_bytes: i64,
        mut initial: Option<usize>,
        max_files: i64,
    ) -> Result<(), Fatal> {
        let bufsize = self.buf.len();
        let mut new_file_flag = true;
        let mut filter_ok = true;
        let mut opened: i64 = 0;
        let mut to_write: i64 = n_bytes.saturating_add(i64::from(0 < rem_bytes));
        let mut eof = to_write == 0;
        // 高速化で先にファイルを作成済みか (次の cwrite では新しいファイルを開かない)
        let mut precreated = false;

        while !eof {
            let n_read: usize;
            if let Some(init) = initial.take() {
                n_read = init;
                eof = n_read < bufsize;
            } else {
                if !filter_ok
                    && to_write >= 0
                    && self.input.seek(SeekFrom::Current(to_write)).is_ok()
                {
                    to_write = n_bytes.saturating_add(i64::from(opened + 1 < rem_bytes));
                    new_file_flag = true;
                }

                if self.fast_copy && to_write >= FAST_COPY_MIN {
                    match self.bytes_split_copy(to_write, new_file_flag, &mut precreated)? {
                        Some(copied) if copied == to_write => {
                            opened += i64::from(new_file_flag);
                            new_file_flag = max_files == 0 || opened < max_files;
                            to_write = n_bytes.saturating_add(i64::from(opened < rem_bytes));
                            continue;
                        }
                        Some(copied) => {
                            opened += i64::from(new_file_flag);
                            new_file_flag = false;
                            to_write -= copied;
                            continue;
                        }
                        None => {}
                    }
                }

                n_read = self.read_input(bufsize)?;
                eof = n_read == 0;
            }
            let mut bp_out = 0usize;
            let mut n_read = n_read as i64;
            while 0 < to_write && to_write <= n_read {
                if filter_ok || new_file_flag {
                    let nf = new_file_flag && !std::mem::take(&mut precreated);
                    let end = bp_out + to_write as usize;
                    filter_ok = self.cwrite(nf, Some(bp_out..end))?;
                }
                opened += i64::from(new_file_flag);
                new_file_flag = max_files == 0 || opened < max_files;
                if !filter_ok && !new_file_flag {
                    // フィルタが入力を受け付けなくなったら読むのをやめる
                    n_read = 0;
                    eof = true;
                    break;
                }
                bp_out += to_write as usize;
                n_read -= to_write;
                to_write = n_bytes.saturating_add(i64::from(opened < rem_bytes));
            }
            if 0 < n_read {
                if filter_ok || new_file_flag {
                    let nf = new_file_flag && !std::mem::take(&mut precreated);
                    let end = bp_out + n_read as usize;
                    filter_ok = self.cwrite(nf, Some(bp_out..end))?;
                }
                opened += i64::from(new_file_flag);
                new_file_flag = false;
                if !filter_ok && opened == max_files {
                    break;
                }
                to_write -= n_read;
            }
        }

        // 指定した数のファイルを必ず作る (既存のファイルを切り詰め、FIFO の読み手に知らせる)
        while opened < max_files {
            opened += 1;
            self.cwrite(true, None)?;
        }
        Ok(())
    }

    /// `bytes_split` の高速化: 入力 (通常ファイル) から現在の出力ファイルへ最大 `to_write`
    /// バイトをカーネル内でコピーする。コピーできなかった場合は `None` を返し、
    /// 呼び出し側は read/write で続ける。
    fn bytes_split_copy(
        &mut self,
        to_write: i64,
        new_file: bool,
        precreated: &mut bool,
    ) -> Result<Option<i64>, Fatal> {
        if new_file && !*precreated {
            // データが無ければファイルを作らない (GNU と同じ)。判断できなければ read で確かめる
            if !self.input_has_more() {
                return Ok(None);
            }
            self.cwrite(true, Some(0..0))?;
            *precreated = true;
        }
        let out = self
            .cur
            .as_ref()
            .and_then(|o| o.target.as_file())
            .expect("output file is open");
        let (outcome, copied) = fastcopy::copy_limited(&self.input, out, to_write as u64);
        match outcome {
            Outcome::Done | Outcome::Fallback if copied > 0 => {
                *precreated = false;
                if outcome == Outcome::Fallback {
                    self.fast_copy = false;
                }
                Ok(Some(copied as i64))
            }
            Outcome::BrokenPipe => Err(self.name_error(self.names.current(), &sys::epipe())),
            _ => {
                self.fast_copy = false;
                Ok(None)
            }
        }
    }

    /// `-C SIZE` (GNU の `line_bytes_split`)。
    pub fn line_bytes_split(&mut self, n_bytes: i64) -> Result<(), Fatal> {
        let eol = self.opts.eolchar;
        let mut n_out: i64 = 0;
        let mut hold: Vec<u8> = Vec::new();
        let mut split_line = false;

        loop {
            let n_read = self.read_input(usize::MAX)?;
            let mut n_left = n_read as i64;
            let mut sob = 0usize;
            while n_left > 0 {
                let mut split_rest: i64 = 0;
                let n_hold = hold.len() as i64;
                let eoc = n_bytes - n_out - n_hold <= n_left;
                let eol_pos = if eoc {
                    split_rest = n_bytes - n_out - n_hold;
                    memchr::memrchr(eol, &self.buf[sob..sob + split_rest as usize])
                } else {
                    memchr::memrchr(eol, &self.buf[sob..sob + n_left as usize])
                };

                // 保持している分を書けるなら書く
                if !hold.is_empty() && !(eol_pos.is_none() && n_out != 0) {
                    self.cwrite_bytes(n_out == 0, &hold)?;
                    n_out += hold.len() as i64;
                    hold.clear();
                    hold.shrink_to(self.buf.len());
                }

                // 行末まで書く
                if let Some(p) = eol_pos {
                    split_line = true;
                    let n_write = p + 1;
                    self.cwrite(n_out == 0, Some(sob..sob + n_write))?;
                    n_out += n_write as i64;
                    n_left -= n_write as i64;
                    sob += n_write;
                    if eoc {
                        split_rest -= n_write as i64;
                    }
                }

                // 行末が無ければ分割の終わり (またはバッファの終わり) まで書く
                if n_left > 0 && !split_line {
                    let n_write = if eoc { split_rest } else { n_left };
                    self.cwrite(n_out == 0, Some(sob..sob + n_write as usize))?;
                    n_out += n_write;
                    n_left -= n_write;
                    sob += n_write as usize;
                    if eoc {
                        split_rest -= n_write;
                    }
                }

                // 残りを保持する
                if (eoc && split_rest > 0) || (!eoc && n_left > 0) {
                    let n_buf = if eoc { split_rest } else { n_left };
                    hold.extend_from_slice(&self.buf[sob..sob + n_buf as usize]);
                    n_left -= n_buf;
                    sob += n_buf as usize;
                }

                if eoc {
                    n_out = 0;
                    split_line = false;
                }
            }
            if n_read == 0 {
                break;
            }
        }

        // 行末で終わらない入力の残り
        if !hold.is_empty() {
            self.cwrite_bytes(n_out == 0, &hold)?;
        }
        Ok(())
    }

    /// `-n l/N` / `-n l/K/N` (GNU の `lines_chunk_split`)。
    pub fn lines_chunk_split(
        &mut self,
        k: i64,
        n: i64,
        initial: Option<usize>,
        file_size: i64,
    ) -> Result<(), Fatal> {
        let eol = self.opts.eolchar;
        let bufsize = self.buf.len() as i64;
        let rem_bytes = file_size % n;
        let chunk_size = file_size / n;
        let mut chunk_no: i64 = 1;
        let mut chunk_end: i64 = chunk_size + i64::from(0 < rem_bytes);
        let mut n_written: i64 = 0;
        let mut new_file_flag = true;
        let mut chunk_truncated = false;
        // バッファ内の最初のデータ (開始位置と長さ)
        let mut init = initial.map(|len| (0usize, len));

        if k > 1 && 0 < file_size {
            // K 番目の分割の 1 バイト前から読む
            let start = (k - 1) * chunk_size + (k - 1).min(rem_bytes) - 1;
            let ir = initial.unwrap_or(0) as i64;
            if start < ir {
                init = Some((start as usize, (ir - start) as usize));
            } else {
                if ir < start {
                    if let Err(e) = self.input.seek(SeekFrom::Current(start - ir)) {
                        return Err(self.input_error(&e));
                    }
                }
                init = None;
            }
            n_written = start;
            chunk_no = k - 1;
            chunk_end = start + 1;
        }

        while n_written < file_size {
            let (off, len) = match init.take() {
                Some(x) => x,
                None => {
                    let want = bufsize.min(file_size - n_written) as usize;
                    (0, self.read_input(want)?)
                }
            };
            if len == 0 {
                break;
            }
            chunk_truncated = false;
            let eob = off + len;
            let mut bp = off;
            let mut n_read = len as i64;

            while bp != eob {
                let mut next = false;
                // 分割の最後のバイトから行末を探す
                let skip = n_read.min((chunk_end - 1 - n_written).max(0)) as usize;
                let bp_out = match memchr::memchr(eol, &self.buf[bp + skip..eob]) {
                    Some(p) => {
                        next = true;
                        bp + skip + p + 1
                    }
                    None => eob,
                };
                let to_write = bp_out - bp;

                if k == chunk_no {
                    if let Err(e) = self.write_stdout_direct(bp..bp_out) {
                        return Err(Self::write_error(&e));
                    }
                } else if k == 0 {
                    self.cwrite(new_file_flag, Some(bp..bp_out))?;
                }
                n_written += to_write as i64;
                bp += to_write;
                n_read -= to_write as i64;
                new_file_flag = next;

                // 長い行が分割全体を飛び越えた場合は空のファイルを作る
                while next || chunk_end <= n_written {
                    if !next && bp == eob {
                        // 次の分割に進む前にバッファを補充する
                        chunk_truncated = true;
                        break;
                    }
                    if k == chunk_no {
                        return Ok(());
                    }
                    chunk_end += chunk_size + i64::from(chunk_no < rem_bytes);
                    chunk_no += 1;
                    if chunk_end <= n_written {
                        if k == 0 {
                            if chunk_no > n && self.opts.elide_empty_files {
                                // 入力が分割数より小さい場合、GNU 9.4 はここで無限ループになる
                                // (`-e` では空のファイルを作らないため、接尾辞が尽きて止まることもない)。
                                // 残りのデータは無いので終える
                                return Ok(());
                            }
                            self.cwrite(true, None)?;
                        }
                    } else {
                        next = false;
                    }
                }
            }
        }

        if chunk_truncated {
            chunk_no += 1;
        }

        // 指定した数のファイルを必ず作る
        if k == 0 {
            while chunk_no <= n {
                chunk_no += 1;
                self.cwrite(true, None)?;
            }
        }
        Ok(())
    }

    /// `-n K/N` (GNU の `bytes_chunk_extract`)。
    pub fn bytes_chunk_extract(
        &mut self,
        k: i64,
        n: i64,
        initial: Option<usize>,
        file_size: i64,
    ) -> Result<(), Fatal> {
        let mut start = (k - 1) * (file_size / n) + (k - 1).min(file_size % n);
        let end = if k == n {
            file_size
        } else {
            k * (file_size / n) + k.min(file_size % n)
        };
        let ir = initial.unwrap_or(0) as i64;
        let mut init = None;
        if start < ir {
            init = Some((start as usize, (ir - start) as usize));
        } else if ir < start {
            if let Err(e) = self.input.seek(SeekFrom::Current(start - ir)) {
                return Err(self.input_error(&e));
            }
        }

        if init.is_none() && self.fast_copy && start < end {
            let out = self.stdout.target.as_file().expect("stdout is a file");
            let (outcome, copied) = fastcopy::copy_limited(&self.input, out, (end - start) as u64);
            if outcome == Outcome::BrokenPipe {
                return Err(Fatal::BrokenPipe);
            }
            start += copied as i64;
        }

        while start < end {
            let (off, len) = match init.take() {
                Some(x) => x,
                None => (0, self.read_input(usize::MAX)?),
            };
            if len == 0 {
                break;
            }
            let len = (len as i64).min(end - start) as usize;
            if let Err(e) = self.write_stdout_direct(off..off + len) {
                if !self.ignorable(&e) {
                    if fsh_common::is_broken_pipe(&e) {
                        return Err(Fatal::BrokenPipe);
                    }
                    return Err(self.name_error(b"-", &e));
                }
            }
            start += len as i64;
        }
        Ok(())
    }

    /// GNU の `ofile_open`。`files[i_check]` を開く。ファイル記述子が足りなくなったら
    /// 他のファイルを閉じて開き直す。足りなくなったことがあれば `Ok(true)`。
    fn ofile_open(&mut self, files: &mut [RrFile], i_check: usize) -> Result<bool, Fatal> {
        let nfiles = files.len();
        let mut file_limit = false;
        if !matches!(files[i_check].state, RrState::Open(_)) {
            let mut i_reopen = if i_check > 0 { i_check - 1 } else { nfiles - 1 };
            let out = loop {
                let r = match files[i_check].state {
                    RrState::New => {
                        let name = files[i_check].name.clone();
                        self.create(&name)
                    }
                    _ => open_append(&files[i_check].name)
                        .map(file_output)
                        .map_err(CreateError::Io),
                };
                let e = match r {
                    Ok(out) => break out,
                    Err(CreateError::Fatal(f)) => return Err(f),
                    Err(CreateError::Io(e)) => e,
                };
                if !sys::is_fd_exhausted(&e) {
                    return Err(self.name_error(&files[i_check].name, &e));
                }
                file_limit = true;
                // 開いているファイルを後ろ向きに探して閉じる
                while !matches!(files[i_reopen].state, RrState::Open(_)) {
                    i_reopen = if i_reopen > 0 {
                        i_reopen - 1
                    } else {
                        nfiles - 1
                    };
                    if i_reopen == i_check {
                        return Err(self.name_error(&files[i_check].name, &e));
                    }
                }
                let state = std::mem::replace(&mut files[i_reopen].state, RrState::Append);
                if let RrState::Open(mut stream) = state {
                    if let Err(e) = stream.flush() {
                        return Err(self.name_error(&files[i_reopen].name, &e));
                    }
                }
            };
            let cap = if self.opts.filter.is_some() {
                // glibc の FILE のバッファ (パイプの st_blksize)。フィルタが終了したことに
                // 気付く時点を GNU と揃える
                4096
            } else {
                // 全ファイルのバッファの合計を 512 KiB 程度に抑える (大きすぎるとキャッシュから
                // 溢れて遅くなる)
                ((512 << 10) / nfiles.max(1)).clamp(4096, 64 << 10)
            };
            files[i_check].state = RrState::Open(Stream::new(out.target, cap, false));
            if !matches!(out.child, ChildState::None) {
                files[i_check].child = out.child;
            }
        }
        Ok(file_limit)
    }

    /// GNU の `closeout (fp, fd, pid, name)` (`-n r/N` のファイル)。
    fn rr_closeout(&self, file: &mut RrFile) -> Result<(), Fatal> {
        if let RrState::Open(mut stream) = std::mem::replace(&mut file.state, RrState::Append) {
            if let Err(e) = stream.flush() {
                if !self.ignorable(&e) {
                    return Err(self.name_error(&file.name, &e));
                }
            }
        }
        let child = std::mem::replace(&mut file.child, ChildState::None);
        self.wait_child(child, &file.name)
    }

    /// `-n r/K/N` (GNU の `lines_rr` の K が 0 でない場合)。K 行目から N 行ごとに標準出力に書く。
    ///
    /// 書かない行は 1 行ずつ調べずに、必要な数の行末をまとめて探して読み飛ばす。
    fn lines_rr_extract(&mut self, k: i64, n: i64) -> Result<(), Fatal> {
        let eol = self.opts.eolchar;
        let unbuffered = self.opts.unbuffered;
        let mut line_no: i64 = 1;
        loop {
            let n_read = self.read_input(usize::MAX)?;
            if n_read == 0 {
                return Ok(());
            }
            let mut bp = 0usize;
            while bp != n_read {
                if line_no == k {
                    // N が 1 なら全行を書くので、行に分けずにまとめて書く
                    let bp_out = if n == 1 {
                        n_read
                    } else {
                        match find_nth(&self.buf[bp..n_read], eol, 1).ok() {
                            Some(p) => {
                                line_no = if line_no == n { 1 } else { line_no + 1 };
                                bp + p + 1
                            }
                            None => n_read,
                        }
                    };
                    let r = if unbuffered {
                        self.write_stdout_direct(bp..bp_out)
                    } else {
                        let Splitter { stdout, buf, .. } = self;
                        stdout.write(&buf[bp..bp_out])
                    };
                    if let Err(e) = r {
                        return Err(Self::write_error(&e));
                    }
                    bp = bp_out;
                } else {
                    // K 行目まで読み飛ばす
                    let skip = if line_no < k {
                        k - line_no
                    } else {
                        n - line_no + k
                    };
                    match find_nth(&self.buf[bp..n_read], eol, skip as u64) {
                        Ok(p) => {
                            bp += p + 1;
                            line_no = k;
                        }
                        Err(count) => {
                            line_no += count as i64;
                            if line_no > n {
                                line_no -= n;
                            }
                            bp = n_read;
                        }
                    }
                }
            }
        }
    }

    /// `-n r/N` / `-n r/K/N` (GNU の `lines_rr`)。
    pub fn lines_rr(&mut self, k: i64, n: i64) -> Result<(), Fatal> {
        if k != 0 {
            return self.lines_rr_extract(k, n);
        }

        // 出力ファイル名をすべて先に作る
        let count = usize::try_from(n)
            .ok()
            .filter(|&c| c <= isize::MAX as usize / std::mem::size_of::<RrFile>())
            .ok_or_else(|| Fatal::new("memory exhausted"))?;
        let mut files: Vec<RrFile> = Vec::new();
        files
            .try_reserve_exact(count)
            .map_err(|_| Fatal::new("memory exhausted"))?;
        for _ in 0..count {
            self.next_file_name()?;
            files.push(RrFile {
                name: self.names.current().to_vec(),
                state: RrState::New,
                child: ChildState::None,
            });
        }

        let r = self.lines_rr_files(&mut files, n);
        if r.is_err() {
            // GNU は error() の exit で stdio を書き出すので、それまでに書いた分は残す
            for file in &mut files {
                if let RrState::Open(stream) = &mut file.state {
                    let _ = stream.flush();
                }
            }
        }
        r
    }

    /// [`Self::lines_rr`] の本体 (K が 0 の場合)。
    fn lines_rr_files(&mut self, files: &mut [RrFile], n: i64) -> Result<(), Fatal> {
        let eol = self.opts.eolchar;
        let unbuffered = self.opts.unbuffered;
        let mut wrapped = false;
        let mut wrote = false;
        let mut file_limit = false;
        let mut i_file = 0usize;

        'read: loop {
            let n_read = self.read_input(usize::MAX)?;
            if n_read == 0 {
                break;
            }
            let mut bp = 0usize;
            while bp != n_read {
                let (bp_out, next) = match find_nth(&self.buf[bp..n_read], eol, 1).ok() {
                    Some(p) => (bp + p + 1, true),
                    None => (n_read, false),
                };

                file_limit |= self.ofile_open(files, i_file)?;
                let RrState::Open(stream) = &mut files[i_file].state else {
                    unreachable!("file is open");
                };
                let data = &self.buf[bp..bp_out];
                let r = if unbuffered {
                    stream.target.write_all(data)
                } else {
                    stream.write(data)
                };
                if let Err(e) = r {
                    if self.ignorable(&e) {
                        self.epipe_seen = true;
                    } else {
                        return Err(self.name_error(&files[i_file].name, &e));
                    }
                }
                // GNU は errno を見る (一度 EPIPE を無視すると、その後も errno に残る)
                if !(self.opts.filter.is_some() && self.epipe_seen) {
                    wrote = true;
                }

                if file_limit {
                    let state = std::mem::replace(&mut files[i_file].state, RrState::Append);
                    if let RrState::Open(mut stream) = state {
                        if let Err(e) = stream.flush() {
                            return Err(self.name_error(&files[i_file].name, &e));
                        }
                    }
                }
                if next {
                    i_file += 1;
                    if i_file as i64 == n {
                        wrapped = true;
                        // どのフィルタも入力を受け付けなければ読むのをやめる
                        if !wrote {
                            break 'read;
                        }
                        wrote = false;
                        i_file = 0;
                    }
                }
                bp = bp_out;
            }
        }

        // 全ファイルを作成し (既存のファイルを切り詰め、FIFO の読み手に知らせる)、閉じる
        let ceiling = if wrapped { files.len() } else { i_file };
        for i in 0..files.len() {
            if i >= ceiling && !self.opts.elide_empty_files {
                self.ofile_open(files, i)?;
            }
            if matches!(files[i].state, RrState::Open(_)) {
                self.rr_closeout(&mut files[i])?;
            }
            files[i].state = RrState::Append;
        }
        Ok(())
    }
}

/// `EOVERFLOW` の番号。
fn eoverflow() -> i32 {
    #[cfg(unix)]
    {
        libc::EOVERFLOW
    }
    #[cfg(not(unix))]
    {
        // Windows の CRT の EOVERFLOW
        132
    }
}

/// 一時ファイルを置くディレクトリ。Unix では gnulib と同じく、`$TMPDIR` がディレクトリでなければ
/// `/tmp` を使う。
fn temp_dir() -> std::path::PathBuf {
    #[cfg(unix)]
    {
        match std::env::var_os("TMPDIR") {
            Some(d) if std::path::Path::new(&d).is_dir() => d.into(),
            _ => "/tmp".into(),
        }
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir()
    }
}

/// 名前の無い一時ファイルを作る (`$TMPDIR` 等。Unix では作成直後に削除する)。
fn temp_file() -> io::Result<File> {
    let dir = temp_dir();
    // Linux では名前の無いファイル (O_TMPFILE) を先に試す
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        if let Ok(f) = OpenOptions::new()
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_TMPFILE)
            .open(&dir)
        {
            return Ok(f);
        }
    }
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let mut last_err = None;
    for attempt in 0..100u32 {
        let path = dir.join(format!("split{pid:x}{nanos:x}{attempt}.tmp"));
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_FLAG_DELETE_ON_CLOSE、FILE_SHARE_READ | WRITE | DELETE
            opts.custom_flags(0x0400_0000).share_mode(7);
        }
        match opts.open(&path) {
            Ok(f) => {
                #[cfg(unix)]
                let _ = std::fs::remove_file(&path);
                return Ok(f);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last_err = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::from(io::ErrorKind::AlreadyExists)))
}

fn file_output(file: File) -> Output {
    Output {
        target: Target::File(file),
        child: ChildState::None,
    }
}

/// 追記で開き直す (`O_WRONLY | O_APPEND | O_NONBLOCK`)。
fn open_append(name: &[u8]) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK);
    }
    opts.open(os_from_bytes(name))
}

/// フィルタを実行するシェル (`$SHELL`。無ければ Unix では `/bin/sh`、それ以外では `sh`)。
fn shell_program() -> OsString {
    match std::env::var_os("SHELL") {
        Some(s) if !s.is_empty() || cfg!(unix) => s,
        _ => {
            if cfg!(unix) {
                "/bin/sh".into()
            } else {
                "sh".into()
            }
        }
    }
}

/// gnulib の `last_component` (末尾の `/` は残す)。
#[cfg_attr(not(unix), allow(dead_code))]
fn last_component(name: &[u8]) -> &[u8] {
    let mut base = 0;
    while base < name.len() && name[base] == b'/' {
        base += 1;
    }
    let mut p = base;
    let mut saw_slash = false;
    while p < name.len() {
        if name[p] == b'/' {
            saw_slash = true;
        } else if saw_slash {
            base = p;
            saw_slash = false;
        }
        p += 1;
    }
    &name[base..]
}

/// `hay` の中で `needle` の `k` 個目 (k ≥ 1) の位置を返す。無ければ個数を `Err` で返す。
///
/// 64 バイトごとに一致する位置のビットマスクを作り (自動ベクトル化される)、
/// `popcount` で読み飛ばしてから目的のビットを探す。行ごとに `memchr` を呼ぶより速い。
/// 大きな `k` は 4 KiB ごとに SIMD で数えて、目的の位置を含むブロックだけを調べる。
fn find_nth(hay: &[u8], needle: u8, k: u64) -> Result<usize, u64> {
    debug_assert!(k >= 1);
    const BLOCK: usize = 4096;
    let mut remaining = k;
    let mut total = 0u64;
    let mut off = 0usize;
    while off < hay.len() {
        let end = (off + BLOCK).min(hay.len());
        if remaining > 64 {
            let c = fsh_common::bytes::count_byte(&hay[off..end], needle);
            if c < remaining {
                remaining -= c;
                total += c;
                off = end;
                continue;
            }
        }
        // このブロックの中を 64 バイトずつ調べる
        let mut pos = off;
        while pos < end {
            let chunk_end = (pos + 64).min(end);
            let mask = eq_mask(&hay[pos..chunk_end], needle);
            let c = u64::from(mask.count_ones());
            if c < remaining {
                remaining -= c;
                total += c;
                pos = chunk_end;
                continue;
            }
            let mut m = mask;
            for _ in 1..remaining {
                m &= m - 1;
            }
            return Ok(pos + m.trailing_zeros() as usize);
        }
        off = end;
    }
    Err(total)
}

/// `chunk` (64 バイト以下) のうち `needle` に一致するバイトのビットマスク。
#[inline]
fn eq_mask(chunk: &[u8], needle: u8) -> u64 {
    match <&[u8; 64]>::try_from(chunk) {
        Ok(full) => eq_mask64(full, needle),
        Err(_) => {
            let mut m = 0u64;
            for (i, &c) in chunk.iter().enumerate() {
                m |= u64::from(c == needle) << i;
            }
            m
        }
    }
}

/// 64 バイトの `needle` に一致するバイトのビットマスク (x86 では SSE2 の
/// `pcmpeqb` + `pmovmskb`)。
#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "x86", target_feature = "sse2")
))]
#[inline]
fn eq_mask64(chunk: &[u8; 64], needle: u8) -> u64 {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::{
        __m128i, _mm_cmpeq_epi8, _mm_loadu_si128, _mm_movemask_epi8, _mm_set1_epi8,
    };
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::{
        __m128i, _mm_cmpeq_epi8, _mm_loadu_si128, _mm_movemask_epi8, _mm_set1_epi8,
    };
    let mut m = 0u64;
    // SAFETY: SSE2 はこのターゲットで常に使える (x86_64 の基本命令、x86 は cfg で確認)。
    // 読み込みは `chunk` (64 バイト) の範囲内の 16 バイトずつで、境界の揃っていない
    // 読み込み (`loadu`) を使う。
    unsafe {
        let n = _mm_set1_epi8(needle as i8);
        for i in 0..4 {
            let v = _mm_loadu_si128(chunk.as_ptr().add(i * 16).cast::<__m128i>());
            let bits = _mm_movemask_epi8(_mm_cmpeq_epi8(v, n)) as u32 as u64;
            m |= bits << (i * 16);
        }
    }
    m
}

/// 64 バイトの `needle` に一致するバイトのビットマスク (x86 以外)。
#[cfg(not(any(
    target_arch = "x86_64",
    all(target_arch = "x86", target_feature = "sse2")
)))]
#[inline]
fn eq_mask64(chunk: &[u8; 64], needle: u8) -> u64 {
    eq_mask64_swar(chunk, needle)
}

/// 64 バイトの `needle` に一致するバイトのビットマスク (8 バイトずつの SWAR)。
#[cfg_attr(
    any(
        target_arch = "x86_64",
        all(target_arch = "x86", target_feature = "sse2")
    ),
    allow(dead_code, reason = "x86 では SSE2 版を使い、テストでだけ比較に使う")
)]
#[inline]
fn eq_mask64_swar(chunk: &[u8; 64], needle: u8) -> u64 {
    const LO7: u64 = 0x7f7f_7f7f_7f7f_7f7f;
    let pattern = u64::from(needle) * 0x0101_0101_0101_0101;
    let mut m = 0u64;
    for (i, word) in chunk.chunks_exact(8).enumerate() {
        let w = u64::from_le_bytes(word.try_into().expect("8 bytes"));
        let x = w ^ pattern;
        // 0 のバイトだけ最上位ビットが立つ (桁上がりの影響を受けない形)
        let zero = !(((x & LO7) + LO7) | x | LO7);
        // 各バイトの最上位ビットを下位 8 ビットに集める
        let bits = ((zero >> 7).wrapping_mul(0x0102_0408_1020_4080)) >> 56;
        m |= bits << (i * 8);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_nth_small_and_large() {
        let data = b"a\nb\nc\n";
        assert_eq!(find_nth(data, b'\n', 1), Ok(1));
        assert_eq!(find_nth(data, b'\n', 3), Ok(5));
        assert_eq!(find_nth(data, b'\n', 4), Err(3));
        let big: Vec<u8> = (0..100_000)
            .map(|i| if i % 7 == 6 { b'\n' } else { b'x' })
            .collect();
        assert_eq!(find_nth(&big, b'\n', 1000), Ok(6999));
        assert_eq!(find_nth(&big, b'\n', 100_000), Err(14285));
        assert_eq!(find_nth(b"", b'\n', 100), Err(0));
    }

    #[test]
    fn eq_masks_agree() {
        let mut chunk = [0u8; 64];
        let mut seed = 12345u32;
        for round in 0..2000 {
            for c in chunk.iter_mut() {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                // 一致・0x00・0x80・0xff 等の境界の値が多く出るようにする
                *c = [b'\n', 0, 0x80, 0xff, 0x0b, 0x09, (seed >> 16) as u8]
                    [(seed >> 8) as usize % 7];
            }
            let needle = [b'\n', 0, 0xff, 0x80][round % 4];
            let naive = chunk
                .iter()
                .enumerate()
                .fold(0u64, |m, (i, &c)| m | (u64::from(c == needle) << i));
            assert_eq!(eq_mask64(&chunk, needle), naive);
            assert_eq!(eq_mask64_swar(&chunk, needle), naive);
            assert_eq!(eq_mask(&chunk[..37], needle), naive & ((1 << 37) - 1));
        }
    }

    #[test]
    fn last_component_works() {
        assert_eq!(last_component(b"/bin/sh"), b"sh");
        assert_eq!(last_component(b"sh"), b"sh");
        assert_eq!(last_component(b"/usr/bin/"), b"bin/");
        assert_eq!(last_component(b"///"), b"");
    }
}
