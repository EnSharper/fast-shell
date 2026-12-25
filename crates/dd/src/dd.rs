//! コピーの本体 (GNU coreutils 9.4 の dd.c の `dd_copy` とその周辺)。
//!
//! GNU の大域変数を [`Dd`] にまとめ、処理の順序・数え方・メッセージを GNU と同じにしている。
//! 入出力のバッファは借用を分けるため [`Bufs`] に置く。

use std::fs::File;
use std::io::{self, Read, Write};
use std::time::Instant;

use fsh_common::io_error_message;
use fsh_common::pipegrow;
use fsh_common::quote::{shell_quote, Style};

use crate::args::{conv, flag, Settings, StatusLevel};
use crate::buf::AlignedBuf;
use crate::human::{format_0f, format_g, human_readable};
use crate::sys::{self, signals};
use crate::tables;

/// GNU の `IO_BUFSIZE` (キャッシュを破棄する単位)。
const IO_BUFSIZE: i64 = 128 * 1024;

/// カーネル内コピーの 1 回の転送量の目安。シグナルと進捗の表示はこの単位で確かめる。
const KERNEL_COPY_CHUNK: usize = 16 * 1024 * 1024;

/// 処理を打ち切る理由。
#[derive(Debug)]
pub enum Exit {
    /// GNU の `quit (code)`: 後始末と統計の表示をしてから終了する。
    Quit(i32),
    /// GNU の `error (EXIT_FAILURE, ...)`: メッセージは表示済み。そのまま終了する。
    Die(i32),
    /// 出力先のパイプの読み手が終了した (静かに終了する)。
    BrokenPipe,
}

/// 入力と出力のどちらか。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Input,
    Output,
}

/// 入出力のバッファ。`obuf` が無く `shared` なら、出力にも `ibuf` を使う (`bs=` を指定した場合)。
#[derive(Default)]
pub struct Bufs {
    pub ibuf: Option<AlignedBuf>,
    pub obuf: Option<AlignedBuf>,
}

/// dd の状態 (GNU の大域変数)。
pub struct Dd {
    pub utf8: bool,
    input: Option<File>,
    output: Option<File>,
    /// `if=` (無ければ `standard input`)。
    pub input_name: Vec<u8>,
    pub output_name: Vec<u8>,
    /// 標準入力・標準出力を使っているか (閉じた fd の扱いに使う)。
    input_is_stdin: bool,
    output_is_stdout: bool,
    page_size: usize,
    caught: signals::Caught,

    ibs: usize,
    obs: usize,
    cbs: usize,
    skip_records: i64,
    skip_bytes: i64,
    seek_records: i64,
    seek_bytes: i64,
    pub max_records: i64,
    pub max_bytes: i64,
    conversions: u32,
    input_flags: u32,
    output_flags: u32,
    status: StatusLevel,
    fullblock: bool,
    pub i_nocache: bool,
    pub o_nocache: bool,
    pub i_nocache_eof: bool,
    pub o_nocache_eof: bool,

    trans_table: [u8; 256],
    translation_needed: bool,
    newline_character: u8,
    space_character: u8,

    w_partial: i64,
    w_full: i64,
    r_partial: i64,
    r_full: i64,
    w_bytes: i64,
    reported_w_bytes: i64,
    r_truncate: i64,

    start_time: Instant,
    /// 次に進捗を表示する時刻 (`start_time` からの経過ナノ秒)。
    next_time: u128,
    progress_len: usize,

    input_seekable: bool,
    /// 入力の最初の `lseek` のエラー (`ESPIPE` なら以後の診断を省く)。
    input_seek_errno: Option<io::Error>,
    /// 入力のファイル位置 (あふれたら -1)。
    input_offset: i64,
    warn_partial_read: bool,
    /// 直前の読み込みの結果 (GNU の `iread` の `prev_nread`。エラーは -1)。
    prev_nread: i64,
    final_op_was_seek: bool,

    oc: usize,
    col: usize,
    /// `conv=unblock` で保留している空白の数。
    pending_spaces: usize,
    i_pending: i64,
    o_pending: i64,
    /// 出力のファイル位置 (`invalidate_cache` 用。-2 は未取得、-1 は不明)。
    output_offset: i64,
    /// 出力のパイプの容量を広げるのを試すか (`copy_loop` で決め、1 回試したら下ろす)。
    grow_pipe: bool,
}

/// 最小公倍数 (あふれたら `None`)。
fn lcm(a: u64, b: u64) -> Option<u64> {
    let (mut x, mut y) = (a, b);
    while y != 0 {
        (x, y) = (y, x % y);
    }
    (a / x).checked_mul(b)
}

/// `buf` がすべて 0 か。
fn is_nul(buf: &[u8]) -> bool {
    // 先頭だけで分かることが多い。残りは、SIMD に最適化されるよう固定長ずつまとめて調べる
    let (head, rest) = buf.split_at(buf.len().min(16));
    let (blocks, tail) = rest.split_at(rest.len() / 256 * 256);
    head.iter().all(|&c| c == 0)
        && blocks
            .chunks_exact(256)
            .all(|b| b.iter().fold(0, |a, &c| a | c) == 0)
        && tail.iter().all(|&c| c == 0)
}

impl Dd {
    pub fn new(s: &Settings, utf8: bool, caught: signals::Caught) -> Dd {
        let mut dd = Dd {
            utf8,
            input: None,
            output: None,
            input_name: Vec::new(),
            output_name: Vec::new(),
            input_is_stdin: false,
            output_is_stdout: false,
            page_size: sys::page_size(),
            caught,
            ibs: s.input_blocksize,
            obs: s.output_blocksize,
            cbs: s.conversion_blocksize,
            skip_records: s.skip_records,
            skip_bytes: s.skip_bytes,
            seek_records: s.seek_records,
            seek_bytes: s.seek_bytes,
            max_records: s.max_records,
            max_bytes: s.max_bytes,
            conversions: s.conversions,
            input_flags: s.input_flags,
            output_flags: s.output_flags,
            status: s.status,
            fullblock: s.fullblock,
            i_nocache: s.i_nocache,
            o_nocache: s.o_nocache,
            i_nocache_eof: s.i_nocache_eof,
            o_nocache_eof: s.o_nocache_eof,
            trans_table: std::array::from_fn(|i| i as u8),
            translation_needed: false,
            newline_character: b'\n',
            space_character: b' ',
            w_partial: 0,
            w_full: 0,
            r_partial: 0,
            r_full: 0,
            w_bytes: 0,
            reported_w_bytes: -1,
            r_truncate: 0,
            start_time: Instant::now(),
            next_time: 0,
            progress_len: 0,
            input_seekable: false,
            input_seek_errno: None,
            input_offset: 0,
            warn_partial_read: s.warn_partial_read,
            prev_nread: 0,
            final_op_was_seek: false,
            oc: 0,
            col: 0,
            pending_spaces: 0,
            i_pending: 0,
            o_pending: 0,
            output_offset: -2,
            grow_pipe: false,
        };
        dd.apply_translations();
        dd
    }

    /// 変換表を作る (GNU の `apply_translations`)。
    fn apply_translations(&mut self) {
        let c = self.conversions;
        if c & conv::ASCII != 0 {
            self.translate_charset(&tables::EBCDIC_TO_ASCII);
        }
        if c & conv::UCASE != 0 {
            for v in &mut self.trans_table {
                *v = v.to_ascii_uppercase();
            }
            self.translation_needed = true;
        } else if c & conv::LCASE != 0 {
            for v in &mut self.trans_table {
                *v = v.to_ascii_lowercase();
            }
            self.translation_needed = true;
        }
        if c & conv::EBCDIC != 0 {
            self.translate_charset(&tables::ASCII_TO_EBCDIC);
            self.newline_character = tables::ASCII_TO_EBCDIC[usize::from(b'\n')];
            self.space_character = tables::ASCII_TO_EBCDIC[usize::from(b' ')];
        } else if c & conv::IBM != 0 {
            self.translate_charset(&tables::ASCII_TO_IBM);
            self.newline_character = tables::ASCII_TO_IBM[usize::from(b'\n')];
            self.space_character = tables::ASCII_TO_IBM[usize::from(b' ')];
        }
    }

    fn translate_charset(&mut self, new_trans: &[u8; 256]) {
        for v in &mut self.trans_table {
            *v = new_trans[usize::from(*v)];
        }
        self.translation_needed = true;
    }

    pub fn set_input(&mut self, file: File, name: Vec<u8>, is_stdin: bool) {
        // 入力の位置 (シークできるか) を調べる
        match sys::tell(&file) {
            Ok(offset) => {
                self.input_seekable = true;
                self.input_offset = offset.max(0);
                self.input_seek_errno = None;
            }
            Err(e) => {
                self.input_seekable = false;
                self.input_offset = 0;
                self.input_seek_errno = Some(e);
            }
        }
        self.input = Some(file);
        self.input_name = name;
        self.input_is_stdin = is_stdin;
    }

    pub fn set_output(&mut self, file: File, name: Vec<u8>, is_stdout: bool) {
        self.output = Some(file);
        self.output_name = name;
        self.output_is_stdout = is_stdout;
    }

    pub fn start_clock(&mut self) {
        self.start_time = Instant::now();
        self.next_time = 1_000_000_000;
    }

    fn file(&self, which: Which) -> &File {
        match which {
            Which::Input => self.input.as_ref(),
            Which::Output => self.output.as_ref(),
        }
        .expect("file is open")
    }

    /// `quoteaf (name)`。
    pub fn quoteaf(&self, which: Which) -> String {
        let name = match which {
            Which::Input => &self.input_name,
            Which::Output => &self.output_name,
        };
        shell_quote(name, Style::Always, self.utf8)
    }

    /// `quotef (name)`。
    pub fn quotef(&self, which: Which) -> String {
        let name = match which {
            Which::Input => &self.input_name,
            Which::Output => &self.output_name,
        };
        shell_quote(name, Style::IfNeeded, self.utf8)
    }

    /// 標準エラーに書く (失敗は記録して、終了コードを 1 にする。[`fsh_common::closeout`])。
    fn eprint(&mut self, data: &[u8]) {
        fsh_common::closeout::write_stderr(data);
    }

    /// GNU の `diagnose`: 進捗の行があれば改行してから `dd: MSG[: ERR]` を表示する。
    pub fn diagnose(&mut self, err: Option<&io::Error>, msg: &str) {
        let mut line = Vec::with_capacity(msg.len() + 32);
        if self.progress_len > 0 {
            line.push(b'\n');
            self.progress_len = 0;
        }
        line.extend_from_slice(b"dd: ");
        line.extend_from_slice(msg.as_bytes());
        if let Some(e) = err {
            line.extend_from_slice(b": ");
            line.extend_from_slice(io_error_message(e).as_bytes());
        }
        line.push(b'\n');
        self.eprint(&line);
    }

    /// 転送の統計を表示する (GNU の `print_xfer_stats`)。`progress` なら進捗の行として表示する。
    fn print_xfer_stats(&mut self, progress: Option<u128>) {
        let now = progress.unwrap_or_else(|| self.start_time.elapsed().as_nanos());
        let w_bytes = self.w_bytes as u64;
        let si = human_readable(w_bytes, false, 1, 1);
        let iec = human_readable(w_bytes, true, 1, 1);
        let (delta_s, bytes_per_second) = if now > 0 {
            let delta = u64::try_from(now).unwrap_or(u64::MAX);
            let delta_s = delta as f64 / 1e9;
            let mut bps = human_readable(w_bytes, false, 1_000_000_000, delta);
            bps.push_str("/s");
            (delta_s, bps)
        } else {
            (0.0, "Infinity B/s".to_owned())
        };
        let delta_s_buf = if progress.is_some() {
            format!("{} s", format_0f(delta_s))
        } else {
            format!("{} s", format_g(delta_s))
        };
        let lacks_prefix = |s: &str| s.as_bytes()[s.len() - 2] == b' ';
        let stats = if lacks_prefix(&si) {
            let unit = if self.w_bytes == 1 { "byte" } else { "bytes" };
            format!(
                "{} {unit} copied, {delta_s_buf}, {bytes_per_second}",
                self.w_bytes
            )
        } else if lacks_prefix(&iec) {
            format!(
                "{} bytes ({si}) copied, {delta_s_buf}, {bytes_per_second}",
                self.w_bytes
            )
        } else {
            format!(
                "{} bytes ({si}, {iec}) copied, {delta_s_buf}, {bytes_per_second}",
                self.w_bytes
            )
        };
        let mut line = Vec::with_capacity(stats.len() + 16);
        if progress.is_some() {
            line.push(b'\r');
            line.extend_from_slice(stats.as_bytes());
            if stats.len() < self.progress_len {
                line.resize(line.len() + self.progress_len - stats.len(), b' ');
            }
            self.progress_len = stats.len();
        } else {
            line.extend_from_slice(stats.as_bytes());
            line.push(b'\n');
        }
        self.eprint(&line);
        self.reported_w_bytes = self.w_bytes;
    }

    /// 最後の統計を表示する (GNU の `print_stats`)。
    pub fn print_stats(&mut self) {
        if self.status == StatusLevel::None {
            return;
        }
        let mut s = String::new();
        if self.progress_len > 0 {
            s.push('\n');
            self.progress_len = 0;
        }
        s.push_str(&format!(
            "{}+{} records in\n{}+{} records out\n",
            self.r_full, self.r_partial, self.w_full, self.w_partial
        ));
        if self.r_truncate != 0 {
            let unit = if self.r_truncate == 1 {
                "record"
            } else {
                "records"
            };
            s.push_str(&format!("{} truncated {unit}\n", self.r_truncate));
        }
        self.eprint(s.as_bytes());
        if self.status == StatusLevel::Noxfer {
            return;
        }
        self.print_xfer_stats(None);
    }

    /// 受けたシグナルを処理する (GNU の `process_signals`)。
    pub fn process_signals(&mut self) {
        while signals::pending() {
            let (interrupt, info) = signals::take(&self.caught);
            if interrupt == 0 && !info {
                break;
            }
            if interrupt != 0 {
                if let Err(code) = self.cleanup(true) {
                    self.exit(code);
                }
            }
            self.print_stats();
            if interrupt != 0 {
                signals::raise(interrupt);
                // 既定の動作で終了しなかった場合
                self.exit(128 + interrupt);
            }
        }
    }

    /// 終了する (標準エラーへの書き込みに失敗していれば終了コードを 1 にする。GNU の
    /// `maybe_close_stdout`)。
    pub fn exit(&self, code: i32) -> ! {
        fsh_common::closeout::exit(code)
    }

    /// 後始末 (GNU の `cleanup`)。失敗したら終了コードを返す (呼び出し側はすぐに終了する)。
    pub fn cleanup(&mut self, interrupted: bool) -> Result<(), i32> {
        if !interrupted {
            let sync_status = self.synchronize_output();
            if sync_status != 0 {
                return Err(sync_status);
            }
        }
        if let Some(f) = self.input.take() {
            let closed = fsh_common::stdfds::closed_error(0).filter(|_| self.input_is_stdin);
            let r = sys::close(f);
            if let Some(e) = closed.or(r.err()) {
                let msg = format!("closing input file {}", self.quoteaf(Which::Input));
                self.diagnose(Some(&e), &msg);
                return Err(1);
            }
        }
        if let Some(f) = self.output.take() {
            let closed = fsh_common::stdfds::closed_error(1).filter(|_| self.output_is_stdout);
            let r = sys::close(f);
            if let Some(e) = closed.or(r.err()) {
                let msg = format!("closing output file {}", self.quoteaf(Which::Output));
                self.diagnose(Some(&e), &msg);
                return Err(1);
            }
        }
        Ok(())
    }

    /// 終了前の処理 (GNU の `finish_up`)。
    pub fn finish_up(&mut self) -> Result<(), i32> {
        self.process_signals();
        self.cleanup(false)?;
        self.print_stats();
        Ok(())
    }

    /// 出力を同期する (GNU の `synchronize_output`)。成功なら 0、失敗なら終了コード。
    pub fn synchronize_output(&mut self) -> i32 {
        let mut exit_status = 0;
        let mut mask = self.conversions;
        self.conversions &= !(conv::FDATASYNC | conv::FSYNC);
        let Some(_) = self.output.as_ref() else {
            return 0;
        };
        if mask & conv::FDATASYNC != 0 {
            if let Err(e) = self.retry_eintr(Which::Output, sys::fdatasync) {
                if !sys::is_fdatasync_unsupported(&e) {
                    let msg = format!("fdatasync failed for {}", self.quoteaf(Which::Output));
                    self.diagnose(Some(&e), &msg);
                    exit_status = 1;
                }
                mask |= conv::FSYNC;
            }
        }
        if mask & conv::FSYNC != 0 {
            if let Err(e) = self.retry_eintr(Which::Output, sys::fsync) {
                let msg = format!("fsync failed for {}", self.quoteaf(Which::Output));
                self.diagnose(Some(&e), &msg);
                return 1;
            }
        }
        exit_status
    }

    /// `EINTR` ならシグナルを処理して繰り返す (GNU の `ifsync` 等)。
    fn retry_eintr<T>(
        &mut self,
        which: Which,
        f: impl Fn(&File) -> io::Result<T>,
    ) -> io::Result<T> {
        loop {
            self.process_signals();
            match f(self.file(which)) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                r => return r,
            }
        }
    }

    /// キャッシュを破棄する量を `IO_BUFSIZE` の倍数に丸め、余りを保留する (GNU の `cache_round`)。
    fn cache_round(&mut self, which: Which, len: i64) -> i64 {
        let pending = match which {
            Which::Input => &mut self.i_pending,
            Which::Output => &mut self.o_pending,
        };
        if len != 0 {
            let c_pending = pending.saturating_add(len);
            *pending = c_pending % IO_BUFSIZE;
            if c_pending > *pending {
                c_pending - *pending
            } else {
                0
            }
        } else {
            *pending
        }
    }

    /// 読み書きした分のページキャッシュを破棄する (GNU の `invalidate_cache`)。
    pub fn invalidate_cache(&mut self, which: Which, len: i64) -> io::Result<()> {
        let nocache_eof = match which {
            Which::Input => self.i_nocache_eof,
            Which::Output => self.o_nocache_eof,
        };
        let mut clen = self.cache_round(which, len);
        // 呼び出しを減らす (まだ丸めの単位に達していない、または破棄するものが無い)
        if (len != 0 && clen == 0) || (len == 0 && clen == 0 && !nocache_eof) {
            return Ok(());
        }
        let mut pending = if len != 0 {
            self.cache_round(which, 0)
        } else {
            0
        };
        let offset = match which {
            Which::Input => {
                if self.input_seekable {
                    Ok(self.input_offset)
                } else {
                    Err(sys::espipe())
                }
            }
            Which::Output => {
                if self.output_offset != -1 {
                    if self.output_offset < 0 {
                        self.output_offset = sys::tell(self.file(Which::Output)).unwrap_or(-1);
                    } else if len != 0 {
                        self.output_offset += clen + pending;
                    }
                }
                if self.output_offset < 0 {
                    Err(sys::espipe())
                } else {
                    Ok(self.output_offset)
                }
            }
        };
        let mut offset = offset?;
        if len == 0 && clen != 0 && nocache_eof {
            pending = clen;
            clen = 0;
        }
        offset = offset - clen - pending;
        if clen == 0 {
            offset -= offset % self.page_size as i64;
        }
        sys::fadvise_dontneed(self.file(which), offset, clen)
    }

    /// 入力の位置を進める (あふれたら -1。GNU の `advance_input_offset`)。
    fn advance_input_offset(&mut self, offset: i64) {
        if 0 <= self.input_offset {
            self.input_offset = self.input_offset.checked_add(offset).unwrap_or(-1);
        }
    }

    /// 1 回読む (GNU の `iread`)。シグナルを処理し、部分的な読み込みを警告する。
    fn iread(&mut self, which: Which, buf: &mut [u8]) -> io::Result<usize> {
        let size = buf.len();
        let mut nread;
        loop {
            self.process_signals();
            let mut f = self.file(which);
            nread = f.read(buf);
            // iflag=direct では、最後の半端な位置での読み込みが EINVAL になるので無視する
            if let Err(e) = &nread {
                if sys::is_einval(e)
                    && 0 < self.prev_nread
                    && (self.prev_nread as u64) < size as u64
                    && self.input_flags & flag::DIRECT != 0
                {
                    nread = Ok(0);
                }
            }
            match &nread {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                _ => break,
            }
        }
        if let Ok(n) = nread {
            if 0 < n && n < size {
                self.process_signals();
            }
            if 0 < n && self.warn_partial_read {
                let prev = self.prev_nread;
                if 0 < prev && (prev as u64) < size as u64 {
                    if self.status != StatusLevel::None {
                        let unit = if prev == 1 { "byte" } else { "bytes" };
                        self.diagnose(
                            None,
                            &format!(
                                "warning: partial read ({prev} {unit}); suggest iflag=fullblock"
                            ),
                        );
                    }
                    self.warn_partial_read = false;
                }
            }
        }
        self.prev_nread = match nread {
            Ok(n) => n as i64,
            Err(_) => -1,
        };
        nread
    }

    /// `iflag=fullblock` ならブロックが埋まるまで読む (GNU の `iread_fnc`)。
    fn iread_fnc(&mut self, which: Which, buf: &mut [u8]) -> io::Result<usize> {
        if !self.fullblock {
            return self.iread(which, buf);
        }
        let mut nread = 0;
        while nread < buf.len() {
            let n = self.iread(which, &mut buf[nread..])?;
            if n == 0 {
                break;
            }
            nread += n;
        }
        Ok(nread)
    }

    /// 書く (GNU の `iwrite`)。書けたバイト数と、足りなかった場合のエラーを返す。
    fn iwrite(&mut self, buf: &[u8]) -> Result<(usize, Option<io::Error>), Exit> {
        let size = buf.len();
        if self.output_flags & flag::DIRECT != 0 && size < self.obs {
            if let Err(e) = sys::clear_direct(self.file(Which::Output)) {
                if self.status != StatusLevel::None {
                    let msg = format!(
                        "failed to turn off O_DIRECT: {}",
                        self.quotef(Which::Output)
                    );
                    self.diagnose(Some(&e), &msg);
                }
            }
            // 最後のブロックの書き込みにも、なるべく O_DIRECT の意味を保つ
            self.o_nocache_eof = true;
            let _ = self.invalidate_cache(Which::Output, 0);
            self.conversions |= conv::FSYNC;
        }

        // 読み手が読み進めていることが分かってから広げる (量が少なければ呼ばず、読み手が最初から
        // 止まっている場合に書けた数も GNU と同じになる)
        if self.grow_pipe && self.w_bytes >= sys::GROWN_PIPE_SIZE as i64 {
            self.grow_pipe = false;
            pipegrow::grow(self.file(Which::Output), sys::GROWN_PIPE_SIZE);
        }

        let mut total = 0;
        let mut err = None;
        while total < size {
            let mut nwritten = 0;
            self.process_signals();
            // conv=sparse では、すべて 0 のブロックを書く代わりにシークする
            self.final_op_was_seek = false;
            if self.conversions & conv::SPARSE != 0 && is_nul(buf) {
                if sys::seek_cur(self.file(Which::Output), size as i64).is_err() {
                    self.conversions &= !conv::SPARSE;
                } else {
                    self.final_op_was_seek = true;
                    nwritten = size;
                }
            }
            if nwritten == 0 {
                let mut f = self.file(Which::Output);
                match f.write(&buf[total..]) {
                    Ok(0) => {
                        err = Some(sys::enospc());
                        break;
                    }
                    Ok(n) => nwritten = n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) if fsh_common::is_broken_pipe(&e) => return Err(Exit::BrokenPipe),
                    Err(e) => {
                        err = Some(e);
                        break;
                    }
                }
            }
            total += nwritten;
        }
        if self.o_nocache && total != 0 {
            let _ = self.invalidate_cache(Which::Output, total as i64);
        }
        Ok((total, err))
    }

    /// 出力のバッファ (`obs` バイト) を書いて空にする (GNU の `write_output`)。
    fn write_output(&mut self, obuf: &[u8]) -> Result<(), Exit> {
        let (nwritten, err) = self.iwrite(&obuf[..self.obs])?;
        self.w_bytes += nwritten as i64;
        if nwritten != self.obs {
            let msg = format!("writing to {}", self.quoteaf(Which::Output));
            self.diagnose(err.as_ref(), &msg);
            if nwritten != 0 {
                self.w_partial += 1;
            }
            return Err(Exit::Quit(1));
        }
        self.w_full += 1;
        self.oc = 0;
        Ok(())
    }

    /// 入力のバッファを確保する (GNU の `alloc_ibuf`)。
    fn alloc_ibuf(&mut self, bufs: &mut Bufs) -> Result<(), Exit> {
        if bufs.ibuf.is_some() {
            return Ok(());
        }
        let extra = usize::from(self.conversions & conv::SWAB != 0);
        match AlignedBuf::new(self.ibs + extra, self.page_size) {
            Some(b) => {
                bufs.ibuf = Some(b);
                Ok(())
            }
            None => {
                let msg = format!(
                    "memory exhausted by input buffer of size {} bytes ({})",
                    self.ibs,
                    human_readable(self.ibs as u64, true, 1, 1)
                );
                self.diagnose(None, &msg);
                Err(Exit::Die(1))
            }
        }
    }

    /// 出力のバッファを確保する (GNU の `alloc_obuf`)。
    fn alloc_obuf(&mut self, bufs: &mut Bufs) -> Result<(), Exit> {
        if self.conversions & conv::TWOBUFS != 0 {
            if bufs.obuf.is_some() {
                return Ok(());
            }
            match AlignedBuf::new(self.obs, self.page_size) {
                Some(b) => {
                    bufs.obuf = Some(b);
                    Ok(())
                }
                None => {
                    let msg = format!(
                        "memory exhausted by output buffer of size {} bytes ({})",
                        self.obs,
                        human_readable(self.obs as u64, true, 1, 1)
                    );
                    self.diagnose(None, &msg);
                    Err(Exit::Die(1))
                }
            }
        } else {
            self.alloc_ibuf(bufs)
        }
    }

    /// 出力のバッファ (`bs=` を指定した場合は入力のバッファと同じ)。
    fn obuf_mut<'a>(&self, bufs: &'a mut Bufs) -> &'a mut [u8] {
        if self.conversions & conv::TWOBUFS != 0 {
            bufs.obuf.as_mut().expect("obuf").as_mut_slice()
        } else {
            bufs.ibuf.as_mut().expect("ibuf").as_mut_slice()
        }
    }

    /// `records` 個の `blocksize` バイトのブロックと `bytes` バイトを読み飛ばす (GNU の `skip`)。
    /// 入力の終わりに達して読み飛ばせなかったレコード数を返す。出力の場合は、`bytes` に
    /// 残りのバイト数が入る。
    fn skip(
        &mut self,
        bufs: &mut Bufs,
        which: Which,
        mut records: i64,
        blocksize: usize,
        bytes: &mut i64,
    ) -> Result<i64, Exit> {
        let bs = blocksize as i64;
        let offset = records.checked_mul(bs).and_then(|o| o.checked_add(*bytes));
        let mut lseek_errno = None;
        if let Some(mut offset) = offset {
            match sys::seek_cur(self.file(which), offset) {
                Ok(_) => {
                    if which == Which::Input {
                        let st = match self.retry_eintr(Which::Input, |f| f.metadata()) {
                            Ok(st) => st,
                            Err(e) => {
                                let msg = format!("cannot fstat {}", self.quoteaf(Which::Input));
                                self.diagnose(Some(&e), &msg);
                                return Err(Exit::Die(1));
                            }
                        };
                        let size = st.len() as i64;
                        if sys::usable_st_size(&st)
                            && 0 <= self.input_offset
                            && size - self.input_offset < offset
                        {
                            // 入力の終わりを越えて読み飛ばす場合は、読み飛ばせなかった
                            // (完全な) ブロック数を返し、位置を終わりにする
                            records = (offset - size) / bs;
                            offset = size - self.input_offset;
                        } else {
                            records = 0;
                        }
                        self.advance_input_offset(offset);
                    } else {
                        records = 0;
                        *bytes = 0;
                    }
                    return Ok(records);
                }
                Err(e) => lseek_errno = Some(e),
            }
        }

        // シークできない (またはオフセットが off_t に収まらない)。シークできるファイルなら
        // 終わりに移動してエラーにする。そうでなければ読んで進める
        if sys::seek_end(self.file(which)).is_ok() {
            let err = lseek_errno.unwrap_or_else(sys::eoverflow);
            let what = if which == Which::Input {
                "cannot skip"
            } else {
                "cannot seek"
            };
            let msg = format!("{}: {what}", self.quotef(which));
            self.diagnose(Some(&err), &msg);
            return Err(Exit::Quit(1));
        }

        if which == Which::Input {
            self.alloc_ibuf(bufs)?;
        } else {
            self.alloc_obuf(bufs)?;
        }
        loop {
            let size = if records != 0 {
                blocksize
            } else {
                *bytes as usize
            };
            let nread = {
                let buf = match which {
                    Which::Input => bufs.ibuf.as_mut().expect("ibuf").as_mut_slice(),
                    Which::Output => self.obuf_mut(bufs),
                };
                self.iread_fnc(which, &mut buf[..size])
            };
            match nread {
                Err(e) => {
                    if which == Which::Input {
                        let msg = format!("error reading {}", self.quoteaf(Which::Input));
                        self.diagnose(Some(&e), &msg);
                        if self.conversions & conv::NOERROR != 0 {
                            self.print_stats();
                        }
                    } else {
                        let msg = format!("{}: cannot seek", self.quotef(Which::Output));
                        self.diagnose(lseek_errno.as_ref(), &msg);
                    }
                    return Err(Exit::Quit(1));
                }
                Ok(0) => break,
                Ok(n) => {
                    if which == Which::Input {
                        self.advance_input_offset(n as i64);
                    }
                }
            }
            if records != 0 {
                records -= 1;
            } else {
                *bytes = 0;
            }
            if records == 0 && *bytes == 0 {
                break;
            }
        }
        Ok(records)
    }

    /// 読み込みエラーの後、入力を `nbytes` だけ進める (GNU の `advance_input_after_read_error`)。
    fn advance_input_after_read_error(&mut self, nbytes: usize) -> bool {
        let err;
        if !self.input_seekable {
            match &self.input_seek_errno {
                Some(e) if sys::is_espipe(e) => return true,
                Some(e) => err = Some(io::Error::new(e.kind(), io_error_message(e))),
                None => err = None,
            }
        } else {
            self.advance_input_offset(nbytes as i64);
            if self.input_offset < 0 {
                let msg = format!(
                    "offset overflow while reading file {}",
                    self.quoteaf(Which::Input)
                );
                self.diagnose(None, &msg);
                return false;
            }
            match sys::tell(self.file(Which::Input)) {
                Ok(offset) => {
                    if offset == self.input_offset {
                        return true;
                    }
                    let diff = self.input_offset - offset;
                    if !(0 <= diff && diff <= nbytes as i64) && self.status != StatusLevel::None {
                        self.diagnose(None, "warning: invalid file offset after failed read");
                    }
                    match sys::seek_cur(self.file(Which::Input), diff) {
                        Ok(_) => return true,
                        Err(e) => err = Some(e),
                    }
                }
                Err(e) => err = Some(e),
            }
        }
        let msg = format!("{}: cannot seek", self.quotef(Which::Input));
        self.diagnose(err.as_ref(), &msg);
        false
    }

    /// 1 バイトを出力のバッファに加える (GNU の `output_char`)。
    #[inline]
    fn output_char(&mut self, obuf: &mut [u8], c: u8) -> Result<(), Exit> {
        obuf[self.oc] = c;
        self.oc += 1;
        if self.oc >= self.obs {
            self.write_output(obuf)?;
        }
        Ok(())
    }

    /// 変換せずに出力のバッファへ移す (GNU の `copy_simple`)。
    ///
    /// バッファが空のときは、`obs` バイトのブロックを入力のバッファから直接書く
    /// (書き込みの単位は GNU と同じで、コピーを省く)。
    fn copy_simple(&mut self, obuf: &mut [u8], mut buf: &[u8]) -> Result<(), Exit> {
        let obs = self.obs;
        loop {
            if self.oc == 0 && buf.len() >= obs {
                let (block, rest) = buf.split_at(obs);
                self.write_output(block)?;
                buf = rest;
                if buf.is_empty() {
                    return Ok(());
                }
                continue;
            }
            let nfree = buf.len().min(obs - self.oc);
            obuf[self.oc..self.oc + nfree].copy_from_slice(&buf[..nfree]);
            buf = &buf[nfree..];
            self.oc += nfree;
            if self.oc >= obs {
                self.write_output(obuf)?;
            }
            if buf.is_empty() {
                return Ok(());
            }
        }
    }

    /// `conv=block` (GNU の `copy_with_block`)。
    fn copy_with_block(&mut self, obuf: &mut [u8], buf: &[u8]) -> Result<(), Exit> {
        for &c in buf {
            if c == self.newline_character {
                if self.col < self.cbs {
                    for _ in self.col..self.cbs {
                        self.output_char(obuf, self.space_character)?;
                    }
                }
                self.col = 0;
            } else {
                if self.col == self.cbs {
                    self.r_truncate += 1;
                } else if self.col < self.cbs {
                    self.output_char(obuf, c)?;
                }
                self.col += 1;
            }
        }
        Ok(())
    }

    /// `conv=unblock` (GNU の `copy_with_unblock`)。
    fn copy_with_unblock(&mut self, obuf: &mut [u8], buf: &[u8]) -> Result<(), Exit> {
        let mut i = 0;
        while i < buf.len() {
            let c = buf[i];
            let col = self.col;
            self.col += 1;
            if col >= self.cbs {
                self.col = 0;
                self.pending_spaces = 0;
                // この文字は次に処理する
                self.output_char(obuf, self.newline_character)?;
                continue;
            } else if c == self.space_character {
                self.pending_spaces += 1;
            } else {
                while self.pending_spaces > 0 {
                    self.output_char(obuf, self.space_character)?;
                    self.pending_spaces -= 1;
                }
                self.output_char(obuf, c)?;
            }
            i += 1;
        }
        Ok(())
    }

    /// 変換して出力する (block・unblock・そのまま)。
    fn copy_converted(&mut self, obuf: &mut [u8], buf: &[u8]) -> Result<(), Exit> {
        if self.conversions & conv::BLOCK != 0 {
            self.copy_with_block(obuf, buf)
        } else if self.conversions & conv::UNBLOCK != 0 {
            self.copy_with_unblock(obuf, buf)
        } else {
            self.copy_simple(obuf, buf)
        }
    }

    /// 変換表を適用する (GNU の `translate_buffer`)。大文字・小文字の変換だけなら
    /// 自動ベクトル化される演算で行う。
    fn translate_buffer(&self, buf: &mut [u8]) {
        let c = self.conversions;
        if c & (conv::ASCII | conv::EBCDIC | conv::IBM) == 0 {
            if c & conv::UCASE != 0 {
                for b in buf {
                    *b ^= u8::from(b.wrapping_sub(b'a') < 26) << 5;
                }
                return;
            }
            if c & conv::LCASE != 0 {
                for b in buf {
                    *b ^= u8::from(b.wrapping_sub(b'A') < 26) << 5;
                }
                return;
            }
        }
        let table = &self.trans_table;
        for b in buf {
            *b = table[usize::from(*b)];
        }
    }

    /// カーネル内コピーで処理できる条件か。
    fn kernel_copy_eligible(&self) -> bool {
        if !cfg!(any(target_os = "linux", target_os = "android")) {
            return false;
        }
        let excluded_conv = conv::ASCII
            | conv::EBCDIC
            | conv::IBM
            | conv::BLOCK
            | conv::UNBLOCK
            | conv::LCASE
            | conv::UCASE
            | conv::SWAB
            | conv::NOERROR
            | conv::SYNC
            | conv::SPARSE;
        if self.conversions & excluded_conv != 0 || self.translation_needed {
            return false;
        }
        if (self.input_flags | self.output_flags) & (flag::DIRECT | flag::NONBLOCK) != 0
            || self.output_flags & (flag::DSYNC | flag::SYNC) != 0
            || self.i_nocache
            || self.o_nocache
        {
            return false;
        }
        let (Ok(im), Ok(om)) = (
            self.file(Which::Input).metadata(),
            self.file(Which::Output).metadata(),
        ) else {
            return false;
        };
        im.is_file() && sys::fast_output_ok(&om)
    }

    /// 入力が通常ファイルなら、カーネル内コピー (`copy_file_range`・`splice`・`sendfile`) で
    /// コピーする。レコード数は、通常ファイルの読み込みがブロック単位で満たされることから
    /// GNU と同じ値を計算する。最後まで処理したら `Ok(true)`、続きを通常の読み書きで
    /// 処理する場合は `Ok(false)`。
    fn kernel_copy(&mut self, bufs: &mut Bufs) -> Result<bool, Exit> {
        if !self.kernel_copy_eligible() {
            return Ok(false);
        }
        let ibs = self.ibs as u64;
        let obs = self.obs as u64;
        let two_bufs = self.conversions & conv::TWOBUFS != 0;
        // コピーの単位。twobufs では入力と出力のブロックの両方の倍数にして、引き継いだときに
        // 出力のバッファが空 (GNU と同じ状態) になるようにする
        let unit = if two_bufs { lcm(ibs, obs) } else { Some(ibs) };
        // 単位が大きい場合は 1 回の転送を単位そのものにする (fastcopy が内部で分割する)
        let Some(unit) = unit else {
            return Ok(false);
        };
        // st_size が 0 のファイル (procfs 等) は読み込みが短くなりうるので使わない。st_size が
        // 実際より大きい・伸びるファイルでも安全なよう、st_size までの完全な単位だけをコピーし、
        // 残りは通常の読み込みに任せる
        let Ok(meta) = self.file(Which::Input).metadata() else {
            return Ok(false);
        };
        if meta.len() == 0 || self.input_offset < 0 {
            return Ok(false);
        }
        let avail = meta.len().saturating_sub(self.input_offset as u64);
        let limit = if self.max_records == i64::MAX {
            u64::MAX
        } else {
            (self.max_records as u64)
                .saturating_mul(ibs)
                .saturating_add(self.max_bytes as u64)
        };
        let cap = limit.min(avail) / unit * unit;
        let chunk = (KERNEL_COPY_CHUNK as u64 / unit).max(1) * unit;
        // 経路に入る前の数 (通常は 0)。転送の途中ではこれに転送量から求めた数を足して表示する
        let (base_r, base_w, base_bytes) = (self.r_full, self.w_full, self.w_bytes);
        let mut copied: u64 = 0;
        while copied < cap {
            // 呼び出す前に届いたシグナル (割り込み版は転送の後でしか確かめない)
            self.process_signals();
            self.maybe_progress();
            let req = (cap - copied).min(chunk);
            let (result, n) = fsh_common::fastcopy::copy_limited_interruptible(
                self.file(Which::Input),
                self.file(Which::Output),
                req,
                signals::pending,
            );
            copied += n;
            self.advance_input_offset(n as i64);
            // 単位に揃った部分は、通常の読み書きと同じレコード数になる
            let aligned = copied - copied % unit;
            self.r_full = base_r + (aligned / ibs) as i64;
            self.w_full = base_w + (aligned / obs) as i64;
            self.w_bytes = base_bytes + aligned as i64;
            // 途中で止まった場合に GNU と同じ数を表示するため、書き込み中のブロックは読み終えて
            // いるものとして数える (転送がブロックの境界で止まっていれば、次のブロックを書き
            // 始めたところと同じ)。twobufs では、書き込み中の出力のブロックを埋めるまで入力を
            // 読んでいる。書いた数は完全なものだけ
            let left = copied % unit;
            let writing = if two_bufs { obs } else { ibs };
            let read_upto = ((left / writing + 1) * writing).min(cap - aligned);
            let in_progress = (
                read_upto.div_ceil(ibs) as i64,
                if two_bufs { (left / obs) as i64 } else { 0 },
            );
            let outcome = match result {
                fsh_common::fastcopy::Interruptible::Interrupted => {
                    self.r_full += in_progress.0;
                    self.w_full += in_progress.1;
                    self.w_bytes += in_progress.1 * obs as i64;
                    self.process_signals();
                    // 残りは改めて数える
                    self.r_full -= in_progress.0;
                    self.w_full -= in_progress.1;
                    self.w_bytes -= in_progress.1 * obs as i64;
                    continue;
                }
                fsh_common::fastcopy::Interruptible::Finished(o) => o,
            };
            if outcome == fsh_common::fastcopy::Outcome::BrokenPipe {
                // 保留中の SIGINT があれば、書き込みに失敗したブロックまでを読んだ数で表示する
                self.r_full += in_progress.0;
                self.w_full += in_progress.1;
                self.w_bytes += in_progress.1 * obs as i64;
                self.process_signals();
                return Err(Exit::BrokenPipe);
            }
            if n == req && outcome == fsh_common::fastcopy::Outcome::Done {
                continue;
            }
            // 短い転送 (ファイルが縮んだ等) かエラー。転送済みの端数を数え、途中のレコードが
            // あれば残りを読んで 1 レコードにしてから、通常の読み書きに戻る
            let left = copied % unit;
            self.w_bytes += left as i64;
            if two_bufs {
                self.r_full += (left / ibs) as i64;
                self.w_full += (left / obs) as i64;
                if left % obs != 0 {
                    self.w_partial += 1;
                }
            }
            let rem = (left % ibs) as usize;
            if rem != 0 {
                return self.complete_record(bufs, rem);
            }
            return Ok(false);
        }
        Ok(false)
    }

    /// カーネル内コピーが途中のレコードで止まった場合に、そのレコードの残りを読んで書く。
    fn complete_record(&mut self, bufs: &mut Bufs, done: usize) -> Result<bool, Exit> {
        let need = self.ibs - done;
        let mut ibuf = bufs.ibuf.take().expect("ibuf");
        let r = self.complete_record_with(bufs, &mut ibuf, done, need);
        bufs.ibuf = Some(ibuf);
        r
    }

    fn complete_record_with(
        &mut self,
        bufs: &mut Bufs,
        ibuf: &mut AlignedBuf,
        done: usize,
        need: usize,
    ) -> Result<bool, Exit> {
        let n = match self.iread_fnc(Which::Input, &mut ibuf.as_mut_slice()[..need]) {
            Ok(n) => n,
            Err(e) => {
                let msg = format!("error reading {}", self.quoteaf(Which::Input));
                self.diagnose(Some(&e), &msg);
                self.r_partial += 1;
                return Err(Exit::Quit(1));
            }
        };
        self.advance_input_offset(n as i64);
        if done + n == self.ibs {
            self.r_full += 1;
        } else {
            self.r_partial += 1;
        }
        let data = &ibuf.as_slice()[..n];
        if self.conversions & conv::TWOBUFS != 0 {
            let mut obuf = bufs.obuf.take().expect("obuf");
            let r = self.copy_simple(obuf.as_mut_slice(), data);
            bufs.obuf = Some(obuf);
            r?;
        } else {
            let (nwritten, err) = self.iwrite(data)?;
            self.w_bytes += nwritten as i64;
            if nwritten != n {
                let msg = format!("error writing {}", self.quoteaf(Which::Output));
                self.diagnose(err.as_ref(), &msg);
                return Err(Exit::Quit(1));
            }
            if done + n == self.ibs {
                self.w_full += 1;
            } else {
                self.w_partial += 1;
            }
        }
        // 入力が終わっていれば (半端なレコード) 通常の読み込みでも 0 バイトになる
        Ok(false)
    }

    /// `status=progress` の進捗を表示する (1 秒ごと)。
    fn maybe_progress(&mut self) {
        if self.status == StatusLevel::Progress {
            let now = self.start_time.elapsed().as_nanos();
            if self.next_time <= now {
                self.print_xfer_stats(Some(now));
                self.next_time += 1_000_000_000;
            }
        }
    }

    /// コピーの本体 (GNU の `dd_copy`)。終了コードを返す。
    pub fn dd_copy(&mut self, bufs: &mut Bufs) -> Result<i32, Exit> {
        let mut partread: usize = 0;
        let mut exit_status = 0;

        if self.skip_records != 0 || self.skip_bytes != 0 {
            let us_bytes = self
                .skip_records
                .checked_mul(self.ibs as i64)
                .and_then(|v| v.checked_add(self.skip_bytes));
            let input_offset0 = self.input_offset;
            let mut skip_bytes = self.skip_bytes;
            let us_blocks = self.skip(
                bufs,
                Which::Input,
                self.skip_records,
                self.ibs,
                &mut skip_bytes,
            )?;
            self.skip_bytes = skip_bytes;
            if (us_blocks != 0
                || (0 <= self.input_offset
                    && us_bytes.is_none_or(|b| b != self.input_offset - input_offset0)))
                && self.status != StatusLevel::None
            {
                let msg = format!(
                    "{}: cannot skip to specified offset",
                    self.quotef(Which::Input)
                );
                self.diagnose(None, &msg);
            }
        }

        if self.seek_records != 0 || self.seek_bytes != 0 {
            let mut bytes = self.seek_bytes;
            let mut write_records =
                self.skip(bufs, Which::Output, self.seek_records, self.obs, &mut bytes)?;
            if write_records != 0 || bytes != 0 {
                let size0 = if write_records != 0 {
                    self.obs
                } else {
                    bytes as usize
                };
                let mut obuf_owned = if self.conversions & conv::TWOBUFS != 0 {
                    bufs.obuf.take()
                } else {
                    bufs.ibuf.take()
                }
                .expect("buffer");
                obuf_owned.as_mut_slice()[..size0].fill(0);
                let r = (|| loop {
                    let size = if write_records != 0 {
                        self.obs
                    } else {
                        bytes as usize
                    };
                    let (n, err) = self.iwrite(&obuf_owned.as_slice()[..size])?;
                    if n != size {
                        let msg = format!("writing to {}", self.quoteaf(Which::Output));
                        self.diagnose(err.as_ref(), &msg);
                        return Err(Exit::Quit(1));
                    }
                    if write_records != 0 {
                        write_records -= 1;
                    } else {
                        bytes = 0;
                    }
                    if write_records == 0 && bytes == 0 {
                        return Ok(());
                    }
                })();
                if self.conversions & conv::TWOBUFS != 0 {
                    bufs.obuf = Some(obuf_owned);
                } else {
                    bufs.ibuf = Some(obuf_owned);
                }
                r?;
            }
        }

        if self.max_records == 0 && self.max_bytes == 0 {
            return Ok(exit_status);
        }

        self.alloc_ibuf(bufs)?;
        self.alloc_obuf(bufs)?;
        let mut saved_byte: Option<u8> = None;
        let two_bufs = self.conversions & conv::TWOBUFS != 0;
        let mut ibuf = bufs.ibuf.take().expect("ibuf");
        let mut obuf = bufs.obuf.take();

        let finished = {
            bufs.ibuf = Some(ibuf);
            bufs.obuf = obuf;
            let r = self.kernel_copy(bufs);
            ibuf = bufs.ibuf.take().expect("ibuf");
            obuf = bufs.obuf.take();
            r?
        };

        let result = if finished {
            Ok(None)
        } else {
            self.copy_loop(
                &mut ibuf,
                obuf.as_mut(),
                two_bufs,
                &mut partread,
                &mut saved_byte,
                &mut exit_status,
            )
        };
        let result = result.and_then(|stop| {
            if let Some(code) = stop {
                return Ok(Some(code));
            }
            self.finish_copy(obuf.as_mut(), two_bufs, saved_byte)
        });
        bufs.ibuf = Some(ibuf);
        bufs.obuf = obuf;
        match result? {
            Some(code) => Ok(code),
            None => Ok(exit_status),
        }
    }

    /// 読み書きの繰り返し (GNU の `dd_copy` の `while (true)`)。エラーで書き込みを打ち切った
    /// 場合は `Ok(Some(終了コード))`。
    fn copy_loop(
        &mut self,
        ibuf: &mut AlignedBuf,
        mut obuf: Option<&mut AlignedBuf>,
        two_bufs: bool,
        partread: &mut usize,
        saved_byte: &mut Option<u8>,
        exit_status: &mut i32,
    ) -> Result<Option<i32>, Exit> {
        let ibs = self.ibs;
        let swab = self.conversions & conv::SWAB != 0;
        self.grow_pipe = self.obs >= pipegrow::DEFAULT_PIPE_SIZE;
        loop {
            self.maybe_progress();

            if self.r_partial + self.r_full
                >= self
                    .max_records
                    .saturating_add(i64::from(self.max_bytes != 0))
            {
                break;
            }

            // 読み込みエラーでも、読めた分の後ろが 0 (または空白) になるよう先に埋める
            if self.conversions & conv::SYNC != 0 && self.conversions & conv::NOERROR != 0 {
                let fill = if self.conversions & (conv::BLOCK | conv::UNBLOCK) != 0 {
                    b' '
                } else {
                    0
                };
                ibuf.as_mut_slice()[..ibs].fill(fill);
            }

            let size = if self.r_partial + self.r_full >= self.max_records {
                self.max_bytes as usize
            } else {
                ibs
            };
            let nread = self.iread_fnc(Which::Input, &mut ibuf.as_mut_slice()[..size]);

            let n_read = match nread {
                Ok(0) => {
                    self.i_nocache_eof |= self.i_nocache;
                    self.o_nocache_eof |= self.o_nocache && self.conversions & conv::NOTRUNC == 0;
                    break;
                }
                Ok(n) => {
                    self.advance_input_offset(n as i64);
                    if self.i_nocache {
                        let _ = self.invalidate_cache(Which::Input, n as i64);
                    }
                    n
                }
                Err(e) => {
                    let noerror = self.conversions & conv::NOERROR != 0;
                    if !noerror || self.status != StatusLevel::None {
                        let msg = format!("error reading {}", self.quoteaf(Which::Input));
                        self.diagnose(Some(&e), &msg);
                    }
                    if noerror {
                        self.print_stats();
                        let bad_portion = ibs - *partread;
                        let _ = self.invalidate_cache(Which::Input, bad_portion as i64);
                        if !self.advance_input_after_read_error(bad_portion) {
                            *exit_status = 1;
                            self.input_seekable = false;
                            self.input_seek_errno = Some(sys::espipe());
                        }
                        if self.conversions & conv::SYNC != 0 && *partread == 0 {
                            0
                        } else {
                            continue;
                        }
                    } else {
                        *exit_status = 1;
                        break;
                    }
                }
            };

            let mut n_bytes_read = n_read;
            if n_bytes_read < ibs {
                self.r_partial += 1;
                *partread = n_bytes_read;
                if self.conversions & conv::SYNC != 0 {
                    if self.conversions & conv::NOERROR == 0 {
                        let fill = if self.conversions & (conv::BLOCK | conv::UNBLOCK) != 0 {
                            b' '
                        } else {
                            0
                        };
                        ibuf.as_mut_slice()[n_bytes_read..ibs].fill(fill);
                    }
                    n_bytes_read = ibs;
                }
            } else {
                self.r_full += 1;
                *partread = 0;
            }

            if !two_bufs {
                let (nwritten, err) = self.iwrite(&ibuf.as_slice()[..n_bytes_read])?;
                self.w_bytes += nwritten as i64;
                if nwritten != n_bytes_read {
                    let msg = format!("error writing {}", self.quoteaf(Which::Output));
                    self.diagnose(err.as_ref(), &msg);
                    return Ok(Some(1));
                } else if n_bytes_read == ibs {
                    self.w_full += 1;
                } else {
                    self.w_partial += 1;
                }
                continue;
            }

            let buf = ibuf.as_mut_slice();
            if self.translation_needed {
                self.translate_buffer(&mut buf[..n_bytes_read]);
            }
            let start = if swab {
                swab_buffer(buf, &mut n_bytes_read, saved_byte)
            } else {
                0
            };
            let obuf = obuf.as_deref_mut().expect("obuf").as_mut_slice();
            self.copy_converted(obuf, &buf[start..start + n_bytes_read])?;
        }
        Ok(None)
    }

    /// 繰り返しの後の処理 (残りの 1 バイト・ブロックの埋め草・最後のブロックの書き込み・
    /// `conv=sparse` の切り詰め)。エラーなら `Ok(Some(終了コード))`。
    fn finish_copy(
        &mut self,
        obuf: Option<&mut AlignedBuf>,
        two_bufs: bool,
        saved_byte: Option<u8>,
    ) -> Result<Option<i32>, Exit> {
        if let (true, Some(obuf)) = (two_bufs, obuf) {
            let obuf = obuf.as_mut_slice();
            // conv=swab で残った 1 バイト
            if let Some(c) = saved_byte {
                if self.conversions & conv::BLOCK != 0 {
                    self.copy_with_block(obuf, &[c])?;
                } else if self.conversions & conv::UNBLOCK != 0 {
                    self.copy_with_unblock(obuf, &[c])?;
                } else {
                    self.output_char(obuf, c)?;
                }
            }
            // 改行で終わらない最後の行を cbs まで埋める
            if self.conversions & conv::BLOCK != 0 && self.col > 0 {
                for _ in self.col..self.cbs {
                    self.output_char(obuf, self.space_character)?;
                }
            }
            if self.col != 0 && self.conversions & conv::UNBLOCK != 0 {
                self.output_char(obuf, self.newline_character)?;
            }
            // 最後のブロック
            if self.oc != 0 {
                let oc = self.oc;
                let (nwritten, err) = self.iwrite(&obuf[..oc])?;
                self.w_bytes += nwritten as i64;
                if nwritten != 0 {
                    self.w_partial += 1;
                }
                if nwritten != oc {
                    let msg = format!("error writing {}", self.quoteaf(Which::Output));
                    self.diagnose(err.as_ref(), &msg);
                    return Ok(Some(1));
                }
            }
        }

        // 最後の書き込みがシークだった場合は、通常ファイルを切り詰めて大きさを合わせる
        if self.final_op_was_seek {
            let st = match self.retry_eintr(Which::Output, |f| f.metadata()) {
                Ok(st) => st,
                Err(e) => {
                    let msg = format!("cannot fstat {}", self.quoteaf(Which::Output));
                    self.diagnose(Some(&e), &msg);
                    return Ok(Some(1));
                }
            };
            if st.is_file() {
                if let Ok(output_offset) = sys::tell(self.file(Which::Output)) {
                    if (st.len() as i64) < output_offset {
                        let r =
                            self.retry_eintr(Which::Output, |f| f.set_len(output_offset as u64));
                        if let Err(e) = r {
                            let msg = format!(
                                "failed to truncate to {output_offset} bytes in output file {}",
                                self.quoteaf(Which::Output)
                            );
                            self.diagnose(Some(&e), &msg);
                            return Ok(Some(1));
                        }
                    }
                }
            }
        }

        // 同期には時間がかかるので、進んでいれば先に進捗を表示する
        if self.conversions & (conv::FDATASYNC | conv::FSYNC) != 0
            && self.status == StatusLevel::Progress
            && 0 <= self.reported_w_bytes
            && self.reported_w_bytes < self.w_bytes
        {
            self.print_xfer_stats(None);
        }
        Ok(None)
    }

    /// `oflag=seek_bytes` 等の後で `of=` を開いたときの切り詰め (GNU の main の後半)。
    pub fn truncate_output(&mut self, size: i64) -> i32 {
        let r = self.retry_eintr(Which::Output, |f| f.set_len(size as u64));
        let Err(ftruncate_err) = r else {
            return 0;
        };
        match self.retry_eintr(Which::Output, |f| f.metadata()) {
            Err(e) => {
                let msg = format!("cannot fstat {}", self.quoteaf(Which::Output));
                self.diagnose(Some(&e), &msg);
                1
            }
            Ok(st) if st.is_file() || st.is_dir() => {
                let msg = format!(
                    "failed to truncate to {size} bytes in output file {}",
                    self.quoteaf(Which::Output)
                );
                self.diagnose(Some(&ftruncate_err), &msg);
                1
            }
            Ok(_) => 0,
        }
    }
}

/// `conv=swab`: 隣り合う 2 バイトを入れ替える (GNU の `swab_buffer` と同じ結果)。
///
/// `buf` は `*nread` の後ろに 1 バイトの余裕があること。奇数バイトの最後の 1 バイトは
/// `saved_byte` に保存して次に回す。戻り値は結果の先頭の位置 (常に 0。GNU は 1 バイト
/// ずらした位置を返すが、結果のバイト列は同じ)。
fn swab_buffer(buf: &mut [u8], nread: &mut usize, saved_byte: &mut Option<u8>) -> usize {
    if *nread == 0 {
        return 0;
    }
    let prev_saved = *saved_byte;
    if prev_saved.is_none() == (*nread & 1 == 1) {
        *nread -= 1;
        *saved_byte = Some(buf[*nread]);
    } else {
        *saved_byte = None;
    }
    match prev_saved {
        None => swap_pairs(&mut buf[..*nread]),
        Some(c) => {
            // 前回の 1 バイト c を先頭に置いた列 (c, b0, b1, ...) の組を入れ替えると
            // (b0, c, b2, b1, ...) になる
            let n = *nread;
            buf.copy_within(1..n, 2);
            buf[1] = c;
            swap_pairs(&mut buf[2..n + 1]);
            *nread += 1;
        }
    }
    0
}

/// 偶数長の `buf` の 2 バイトずつを入れ替える。
fn swap_pairs(buf: &mut [u8]) {
    const MASK: u64 = 0x00FF_00FF_00FF_00FF;
    let mut chunks = buf.chunks_exact_mut(8);
    for c in &mut chunks {
        let x = u64::from_ne_bytes((&*c).try_into().expect("8 bytes"));
        // メモリ上のバイトの並びで隣同士を入れ替える (エンディアンによらない)
        let y = ((x >> 8) & MASK) | ((x & MASK) << 8);
        c.copy_from_slice(&y.to_ne_bytes());
    }
    for pair in chunks.into_remainder().chunks_exact_mut(2) {
        pair.swap(0, 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_nul_checks_every_byte() {
        for len in [0, 1, 15, 16, 17, 255, 256, 271, 272, 273, 528, 1000] {
            let mut buf = vec![0; len];
            assert!(is_nul(&buf), "{len}");
            for i in 0..len {
                buf[i] = 1 << (i % 8);
                assert!(!is_nul(&buf), "{len} {i}");
                buf[i] = 0;
            }
        }
    }

    fn swab_all(chunks: &[&[u8]]) -> Vec<u8> {
        let mut saved = None;
        let mut out = Vec::new();
        for chunk in chunks {
            let mut buf = chunk.to_vec();
            buf.push(0);
            let mut n = chunk.len();
            let start = swab_buffer(&mut buf, &mut n, &mut saved);
            out.extend_from_slice(&buf[start..start + n]);
        }
        if let Some(c) = saved {
            out.push(c);
        }
        out
    }

    #[test]
    fn swab() {
        assert_eq!(swab_all(&[b"abcdef"]), b"badcfe");
        assert_eq!(swab_all(&[b"abcde"]), b"badce");
        assert_eq!(swab_all(&[b"abc", b"def"]), b"badcfe");
        assert_eq!(swab_all(&[b"a", b"b", b"c"]), b"bac");
        assert_eq!(
            swab_all(&[b"abc", b"defghijklmnopqrstuvwxyz"]),
            b"badcfehgjilknmporqtsvuxwzy"
        );
        assert_eq!(
            swab_all(&[b"abcdefghijklmnopq", b"rs"]),
            b"badcfehgjilknmporqs"
        );
    }
}
