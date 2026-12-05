//! 行番号の付与 (GNU nl の `process_file` 以下と同じ処理)。

use std::io::{self, Read, Write};

use crate::args::{Format, Options, Style};

/// 処理中のエラー。
#[derive(Debug)]
pub enum Error {
    /// 入力の読み込みに失敗した (そのファイルの処理を打ち切る)。
    Read(io::Error),
    /// 出力の書き込みに失敗した。
    Write(io::Error),
    /// 行番号があふれた (`line number overflow`)。
    Overflow,
    /// 正規表現の照合に必要な資源が多すぎる (GNU の `re_search` が -2 を返した場合)。
    RegexSearch,
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Write(e)
    }
}

/// 現在のセクション。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Header,
    Body,
    Footer,
}

/// 番号付けの状態 (ファイルをまたいで引き継ぐ)。
pub struct Numberer<'a> {
    opts: &'a Options,
    section: Section,
    line_no: i64,
    /// 次に表示する番号があふれている。
    overflow: bool,
    /// 連続した空行の数 (`-l`)。
    blank_lines: i64,
    /// ヘッダー・本文・フッターの区切り行 (区切りの文字を 3・2・1 回繰り返したもの)。
    header_delim: Vec<u8>,
    body_delim: Vec<u8>,
    footer_delim: Vec<u8>,
    /// 番号を付けない行の前に出す空白 (幅と区切りの長さ。大きすぎる場合は空)。
    blank_prefix: Vec<u8>,
    /// 入力のバッファ (ファイルをまたいで使い回す)。
    buf: Vec<u8>,
    /// 番号 `cached_no` の「番号欄 + 区切り」(行ごとに整形し直さないため)。
    cache: Option<Prefix>,
    cached_no: i64,
}

/// `blank_prefix` を前もって作る長さの上限 (これより長い場合はその都度書く)。
const MAX_PREFIX: usize = 1 << 16;

impl<'a> Numberer<'a> {
    pub fn new(opts: &'a Options) -> Self {
        let d = &opts.section_delim;
        let prefix_len = opts.width.saturating_add(opts.separator.len());
        Numberer {
            opts,
            section: Section::Body,
            line_no: opts.start,
            overflow: false,
            blank_lines: 0,
            header_delim: d.repeat(3),
            body_delim: d.repeat(2),
            footer_delim: d.clone(),
            blank_prefix: if prefix_len <= MAX_PREFIX {
                vec![b' '; prefix_len]
            } else {
                Vec::new()
            },
            buf: Vec::new(),
            cache: None,
            cached_no: 0,
        }
    }

    /// `input` を最後まで読み、番号を付けて `out` に書く。
    ///
    /// `flush_before_read` が真なら、読み込みを待つ前に `out` を書き出す
    /// (パイプや端末からの入力で結果をすぐに見せる)。
    pub fn process<R: Read, W: Write>(
        &mut self,
        input: &mut R,
        out: &mut W,
        flush_before_read: bool,
    ) -> Result<(), Error> {
        let mut buf = std::mem::take(&mut self.buf);
        if buf.is_empty() {
            buf = vec![0; fsh_common::IN_BUF_SIZE];
        }
        let result = self.process_with(&mut buf, input, out, flush_before_read);
        self.buf = buf;
        result
    }

    fn process_with<R: Read, W: Write>(
        &mut self,
        buf: &mut Vec<u8>,
        input: &mut R,
        out: &mut W,
        flush_before_read: bool,
    ) -> Result<(), Error> {
        // buf[start..end] が未処理のデータ。buf[start..scan] には改行が無い
        let mut start = 0;
        let mut end = 0;
        let mut scan = 0;
        loop {
            for i in memchr::memchr_iter(b'\n', &buf[scan..end]) {
                let nl = scan + i;
                self.line(&buf[start..=nl], out)?;
                start = nl + 1;
            }
            scan = end;
            if start > 0 {
                buf.copy_within(start..end, 0);
                end -= start;
                scan -= start;
                start = 0;
            }
            if end == buf.len() {
                // 長い行: バッファを広げる
                buf.resize(buf.len() * 2, 0);
            }
            if flush_before_read {
                out.flush()?;
            }
            let n = loop {
                match input.read(&mut buf[end..]) {
                    Ok(n) => break n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    // GNU と同じく、読み込みに失敗したら途中の行は出力しない
                    Err(e) => return Err(Error::Read(e)),
                }
            };
            if n == 0 {
                if end > start {
                    // 改行で終わらない最後の行 (改行を補う)
                    if end == buf.len() {
                        buf.push(b'\n');
                    } else {
                        buf[end] = b'\n';
                    }
                    self.line(&buf[start..=end], out)?;
                }
                return Ok(());
            }
            end += n;
        }
    }

    /// 1 行 (改行を含む) を処理する (GNU の `check_section` と `proc_*`)。
    fn line<W: Write>(&mut self, line_nl: &[u8], out: &mut W) -> Result<(), Error> {
        let line = &line_nl[..line_nl.len() - 1];
        let d = &self.opts.section_delim;
        if line.len() >= 2 && d.len() >= 2 && line[..2] == d[..2] {
            let section = if line == self.header_delim.as_slice() {
                Some(Section::Header)
            } else if line == self.body_delim.as_slice() {
                Some(Section::Body)
            } else if line == self.footer_delim.as_slice() {
                Some(Section::Footer)
            } else {
                None
            };
            if let Some(section) = section {
                self.section = section;
                if self.opts.renumber {
                    self.line_no = self.opts.start;
                    self.overflow = false;
                }
                out.write_all(b"\n")?;
                return Ok(());
            }
        }
        let style = match self.section {
            Section::Header => &self.opts.header,
            Section::Body => &self.opts.body,
            Section::Footer => &self.opts.footer,
        };
        let number = match style {
            Style::All => {
                if self.opts.blank_join > 1 {
                    let numbered = !line.is_empty() || {
                        self.blank_lines += 1;
                        self.blank_lines == self.opts.blank_join
                    };
                    if numbered {
                        self.blank_lines = 0;
                    }
                    numbered
                } else {
                    true
                }
            }
            Style::NonEmpty => !line.is_empty(),
            Style::None => false,
            Style::Regex(re) => re.is_match(line).map_err(|_| Error::RegexSearch)?,
        };
        if number {
            self.print_number(out)?;
        } else {
            self.print_blank_prefix(out)?;
        }
        out.write_all(line_nl)?;
        Ok(())
    }

    /// 番号を付けない行の前の空白。
    fn print_blank_prefix<W: Write>(&self, out: &mut W) -> io::Result<()> {
        if !self.blank_prefix.is_empty() {
            return out.write_all(&self.blank_prefix);
        }
        write_spaces(out, self.opts.width)?;
        write_spaces(out, self.opts.separator.len())
    }

    /// 番号と区切りを書き、番号を進める (GNU の `print_lineno`)。
    fn print_number<W: Write>(&mut self, out: &mut W) -> Result<(), Error> {
        if self.overflow {
            return Err(Error::Overflow);
        }
        if self.cache.is_none() || self.cached_no != self.line_no {
            self.build_cache();
        }
        match &self.cache {
            Some(c) => out.write_all(&c.bytes)?,
            None => self.write_number_slow(out)?,
        }
        match self.line_no.checked_add(self.opts.increment) {
            Some(n) => {
                if self.opts.increment == 1 && self.cached_no == self.line_no {
                    // 番号の数字を文字列のまま 1 増やす (桁が増える場合は作り直す)
                    if let Some(c) = &mut self.cache {
                        if c.increment() {
                            self.cached_no = n;
                        } else {
                            // 桁上がりで数字を書き換え済みなので使えない
                            self.cache = None;
                        }
                    }
                }
                self.line_no = n;
            }
            None => self.overflow = true,
        }
        Ok(())
    }

    /// 番号の数字 (符号を除く) と、符号の有無。
    fn digits(&self, buf: &mut [u8; 20]) -> (usize, bool) {
        let mut i = buf.len();
        let mut n = self.line_no.unsigned_abs();
        loop {
            i -= 1;
            buf[i] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        (i, self.line_no < 0)
    }

    /// 現在の番号の「番号欄 + 区切り」を作り、`cache` に保存する (幅が大きすぎる場合は作らない)。
    fn build_cache(&mut self) {
        let mut buf = [0u8; 20];
        let (i, negative) = self.digits(&mut buf);
        let digits = &buf[i..];
        let len = digits.len() + usize::from(negative);
        let pad = self.opts.width.saturating_sub(len);
        if pad + len + self.opts.separator.len() > MAX_PREFIX {
            self.cache = None;
            return;
        }
        let mut bytes = Vec::with_capacity(pad + len + self.opts.separator.len());
        let sign: &[u8] = if negative { b"-" } else { b"" };
        let digit_start;
        match self.opts.format {
            Format::Right => {
                bytes.resize(pad, b' ');
                bytes.extend_from_slice(sign);
                digit_start = bytes.len();
                bytes.extend_from_slice(digits);
            }
            Format::RightZero => {
                bytes.extend_from_slice(sign);
                bytes.resize(bytes.len() + pad, b'0');
                digit_start = bytes.len();
                bytes.extend_from_slice(digits);
            }
            Format::Left => {
                bytes.extend_from_slice(sign);
                digit_start = bytes.len();
                bytes.extend_from_slice(digits);
                bytes.resize(bytes.len() + pad, b' ');
            }
        }
        let digit_end = digit_start + digits.len();
        bytes.extend_from_slice(&self.opts.separator);
        self.cache = Some(Prefix {
            bytes,
            digits: digit_start..digit_end,
            negative,
        });
        self.cached_no = self.line_no;
    }

    /// 幅が大きい場合の番号欄 (空白や 0 を少しずつ書く)。
    fn write_number_slow<W: Write>(&self, out: &mut W) -> io::Result<()> {
        let mut buf = [0u8; 20];
        let (i, negative) = self.digits(&mut buf);
        let digits = &buf[i..];
        let len = digits.len() + usize::from(negative);
        let pad = self.opts.width.saturating_sub(len);
        let sign: &[u8] = if negative { b"-" } else { b"" };
        match self.opts.format {
            Format::Right => {
                write_spaces(out, pad)?;
                out.write_all(sign)?;
                out.write_all(digits)?;
            }
            Format::RightZero => {
                out.write_all(sign)?;
                write_repeated(out, b'0', pad)?;
                out.write_all(digits)?;
            }
            Format::Left => {
                out.write_all(sign)?;
                out.write_all(digits)?;
                write_spaces(out, pad)?;
            }
        }
        out.write_all(&self.opts.separator)
    }
}

/// 作成済みの「番号欄 + 区切り」。
struct Prefix {
    bytes: Vec<u8>,
    /// 数字の位置。
    digits: std::ops::Range<usize>,
    negative: bool,
}

impl Prefix {
    /// 正の番号を文字列のまま 1 増やす。桁が増える場合や負の番号では偽を返す (作り直す)。
    fn increment(&mut self) -> bool {
        if self.negative {
            return false;
        }
        for k in self.digits.clone().rev() {
            let d = &mut self.bytes[k];
            if *d == b'9' {
                *d = b'0';
            } else {
                *d += 1;
                return true;
            }
        }
        false
    }
}

fn write_spaces<W: Write>(out: &mut W, n: usize) -> io::Result<()> {
    write_repeated(out, b' ', n)
}

fn write_repeated<W: Write>(out: &mut W, b: u8, mut n: usize) -> io::Result<()> {
    let chunk = [b; 256];
    while n > 0 {
        let k = n.min(chunk.len());
        out.write_all(&chunk[..k])?;
        n -= k;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::{self, Env, Outcome};
    use std::ffi::OsString;

    fn options(args: &[&str]) -> Options {
        let env = Env {
            posixly_correct: false,
            utf8: false,
        };
        match args::parse(args.iter().map(OsString::from), env).outcome {
            Outcome::Run(o) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn nl(args: &[&str], input: &[u8]) -> Vec<u8> {
        let opts = options(args);
        let mut n = Numberer::new(&opts);
        let mut out = Vec::new();
        n.process(&mut &input[..], &mut out, false).unwrap();
        out
    }

    #[test]
    fn default_numbers_nonempty_lines() {
        assert_eq!(nl(&[], b"a\n\nb"), b"     1\ta\n       \n     2\tb\n");
        assert_eq!(nl(&[], b""), b"");
    }

    #[test]
    fn formats() {
        assert_eq!(nl(&["-nln", "-w3"], b"a\n"), b"1  \ta\n");
        assert_eq!(nl(&["-nrz", "-w3"], b"a\n"), b"001\ta\n");
        assert_eq!(nl(&["-nrz", "-w4", "-v-5"], b"a\n"), b"-005\ta\n");
        assert_eq!(nl(&["-nln", "-w4", "-v-5"], b"a\n"), b"-5  \ta\n");
        assert_eq!(nl(&["-w1", "-v-123"], b"a\n"), b"-123\ta\n");
        assert_eq!(nl(&["-w100", "-s:"], b"a\n").len(), 100 + 1 + 2);
        assert_eq!(nl(&["-w100", "-nrz"], b"a\n")[..99], [b'0'; 99]);
    }

    #[test]
    fn sections() {
        let input = b"\\:\\:\\:\nh\n\\:\\:\nb\n\\:\nf\n\\:\\:\nb2\n";
        assert_eq!(
            nl(&["-ha", "-fa"], input),
            b"\n     1\th\n\n     1\tb\n\n     1\tf\n\n     1\tb2\n"
        );
        assert_eq!(
            nl(&["-ha", "-fa", "-p"], input),
            b"\n     1\th\n\n     2\tb\n\n     3\tf\n\n     4\tb2\n"
        );
        // 区切りの空文字列は区切りを無効にする
        assert_eq!(nl(&["-d", ""], b"\\:\n"), b"     1\t\\:\n");
    }

    #[test]
    fn carry_then_section_reset() {
        // 桁上がりの直後にセクションで番号が戻っても、正しい番号を出す
        assert_eq!(nl(&["-v9"], b"a\n\\:\\:\nb\n"), b"     9\ta\n\n     9\tb\n");
        assert_eq!(
            nl(&["-v99", "-nrz"], b"a\n\\:\\:\nb\nc\n"),
            b"000099\ta\n\n000099\tb\n000100\tc\n"
        );
    }

    #[test]
    fn join_blank_lines() {
        assert_eq!(
            nl(&["-ba", "-l2"], b"\n\n\n\na\n\n"),
            b"       \n     1\t\n       \n     2\t\n     3\ta\n       \n"
        );
    }

    #[test]
    fn overflow() {
        let opts = options(&["-v9223372036854775807"]);
        let mut n = Numberer::new(&opts);
        let mut out = Vec::new();
        let r = n.process(&mut &b"a\nb\n"[..], &mut out, false);
        assert!(matches!(r, Err(Error::Overflow)));
        assert_eq!(out, b"9223372036854775807\ta\n");
    }

    #[test]
    fn long_lines_grow_the_buffer() {
        let mut input = vec![b'x'; fsh_common::IN_BUF_SIZE * 3 + 5];
        input.push(b'\n');
        input.extend_from_slice(b"y");
        let out = nl(&[], &input);
        assert_eq!(&out[..7], b"     1\t");
        assert_eq!(out.len(), 7 + input.len() + 7 + 1);
        assert!(out.ends_with(b"     2\ty\n"));
    }
}
