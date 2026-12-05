//! 隣り合う重複行の判定と出力 (GNU uniq の `check_file`)。
//!
//! 入力は大きなバッファに読み込み、行はバッファ内の位置で扱う (行ごとにコピーしない)。
//! 比較相手の直前の行がバッファの詰め直しで消える場合だけ、その行を別の領域にコピーする。
//! 最後の行が区切りで終わらなければ、GNU (`readlinebuffer_delim`) と同じく区切りを補う。
//!
//! 出力する行がバッファ内で連続していれば、まとめて 1 回で書き出す。

use std::io::{self, Read, Write};

use fsh_common::IN_BUF_SIZE;

use crate::args::{Delimit, Grouping};

/// 比較と出力の設定。
#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub skip_fields: usize,
    pub skip_chars: usize,
    pub check_chars: usize,
    pub ignore_case: bool,
    pub delim: u8,
    pub count: bool,
    pub output_unique: bool,
    pub output_first_repeated: bool,
    pub output_later_repeated: bool,
    pub delimit: Delimit,
    pub grouping: Grouping,
}

impl Config {
    /// 行全体を比較するか (`-f` `-s` `-w` が無い。`-i` はあってよい)。
    fn whole_line(&self) -> bool {
        self.skip_fields == 0 && self.skip_chars == 0 && self.check_chars == usize::MAX
    }

    /// 比較する部分どうしが等しいか。
    fn eq_keys(&self, a: &[u8], b: &[u8]) -> bool {
        if self.ignore_case {
            // memcasecmp は toupper (C / C.UTF-8 では ASCII だけ) で比較する
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    }

    /// 区切りを除いた行 `line` のうち比較する部分の (開始位置, 長さ)
    /// (GNU の `find_field` と `check_chars`)。
    fn key_range(&self, line: &[u8]) -> (usize, usize) {
        let size = line.len();
        let mut i = 0;
        let mut count = 0;
        while count < self.skip_fields && i < size {
            while i < size && is_field_sep(line[i]) {
                i += 1;
            }
            while i < size && !is_field_sep(line[i]) {
                i += 1;
            }
            count += 1;
        }
        i += self.skip_chars.min(size - i);
        (i, (size - i).min(self.check_chars))
    }

    /// GNU の `writeline` で出力するかどうか。
    fn writes(&self, matched: bool, match_count: u64) -> bool {
        if match_count == 0 {
            self.output_unique
        } else if !matched {
            self.output_first_repeated
        } else {
            self.output_later_repeated
        }
    }
}

/// GNU の `field_sep`: `isblank` (C / C.UTF-8 では空白とタブ) と改行。
fn is_field_sep(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n')
}

/// 処理を打ち切るエラー。
#[derive(Debug)]
pub enum Error {
    /// 入力の読み込みエラー (`error reading ...`)。
    Read(io::Error),
    /// 出力の書き込みエラー。
    Write(io::Error),
}

/// 出力。バッファ内で連続する行をまとめて書き出す。
struct Out<'w, W: Write> {
    w: &'w mut W,
    /// 書き出していない入力バッファ内の範囲 (`start == end` なら無し)。
    span: (usize, usize),
}

impl<W: Write> Out<'_, W> {
    /// 入力バッファの `start..end` を出力する。
    fn range(&mut self, buf: &[u8], start: usize, end: usize) -> io::Result<()> {
        if self.span.0 != self.span.1 && self.span.1 == start {
            self.span.1 = end;
            return Ok(());
        }
        self.flush_span(buf)?;
        self.span = (start, end);
        Ok(())
    }

    /// 入力バッファ以外のバイト列を出力する。
    fn bytes(&mut self, buf: &[u8], data: &[u8]) -> io::Result<()> {
        self.flush_span(buf)?;
        self.w.write_all(data)
    }

    fn flush_span(&mut self, buf: &[u8]) -> io::Result<()> {
        let (s, e) = self.span;
        if s != e {
            self.span = (0, 0);
            self.w.write_all(&buf[s..e])?;
        }
        Ok(())
    }
}

/// 比較相手の行 (GNU の `prevline`)。
#[derive(Clone, Copy)]
struct Prev {
    /// 区切りを除いた長さ。
    len: usize,
    /// 入力バッファ内の開始位置。`None` なら `saved` にコピー済み。
    in_buf: Option<usize>,
    /// 比較する部分の (行頭からの位置, 長さ)。
    key: (usize, usize),
}

/// 状態 (GNU の `check_file` の局所変数)。
struct State {
    cfg: Config,
    /// `-c` `-d` `-D` `-u` の無い場合 (GNU の 1 つ目の分岐。行をすぐに出力できる)。
    immediate: bool,
    prev: Option<Prev>,
    /// 入力バッファから退避した比較相手の行 (区切りを含む)。
    saved: Vec<u8>,
    // 1 つ目の分岐 (immediate) の状態
    first_group_printed: bool,
    // 2 つ目の分岐の状態
    match_count: u64,
    first_delimiter: bool,
}

impl State {
    /// 比較相手の行 (区切りを含む)。
    fn prev_with_delim<'a>(&'a self, buf: &'a [u8], p: Prev) -> &'a [u8] {
        match p.in_buf {
            Some(s) => &buf[s..=s + p.len],
            None => &self.saved[..=p.len],
        }
    }

    /// 比較相手の行を出力する。
    fn write_prev<W: Write>(&self, out: &mut Out<'_, W>, buf: &[u8], p: Prev) -> io::Result<()> {
        match p.in_buf {
            Some(s) => out.range(buf, s, s + p.len + 1),
            None => out.bytes(buf, &self.saved[..=p.len]),
        }
    }

    /// 入力バッファを詰め直す前に、比較相手の行を退避する。
    fn save_prev(&mut self, buf: &[u8]) {
        if let Some(p) = &mut self.prev {
            if let Some(s) = p.in_buf.take() {
                self.saved.clear();
                self.saved.extend_from_slice(&buf[s..=s + p.len]);
            }
        }
    }

    /// 入力バッファの `start` から長さ `len` (区切りを除く) の行を処理する。
    /// `known` は比較相手と等しいかが既にわかっている場合の結果。
    fn line<W: Write>(
        &mut self,
        out: &mut Out<'_, W>,
        buf: &[u8],
        start: usize,
        len: usize,
        known: Option<bool>,
    ) -> io::Result<()> {
        let cfg = self.cfg;
        let line = &buf[start..start + len];
        // 比較の結果がわかっていれば (行全体の比較)、比較する部分は行全体
        let key = match known {
            Some(_) => (0, len),
            None => cfg.key_range(line),
        };
        let this = Prev {
            len,
            in_buf: Some(start),
            key,
        };
        let Some(prev) = self.prev else {
            self.prev = Some(this);
            if self.immediate {
                if matches!(cfg.grouping, Grouping::Prepend | Grouping::Both) {
                    out.bytes(buf, &[cfg.delim])?;
                }
                out.range(buf, start, start + len + 1)?;
                self.first_group_printed = true;
            }
            return Ok(());
        };
        let matched = match known {
            Some(m) => m,
            None => {
                let p = self.prev_with_delim(buf, prev);
                cfg.eq_keys(
                    &p[prev.key.0..prev.key.0 + prev.key.1],
                    &line[key.0..key.0 + key.1],
                )
            }
        };

        if self.immediate {
            let new_group = !matched;
            if new_group
                && match cfg.grouping {
                    Grouping::None => false,
                    Grouping::Prepend | Grouping::Both => true,
                    Grouping::Append | Grouping::Separate => self.first_group_printed,
                }
            {
                out.bytes(buf, &[cfg.delim])?;
            }
            if new_group || cfg.grouping != Grouping::None {
                out.range(buf, start, start + len + 1)?;
                self.prev = Some(this);
                self.first_group_printed = true;
            }
            return Ok(());
        }

        self.match_count = self.match_count.saturating_add(u64::from(matched));
        if cfg.delimit != Delimit::None {
            if !matched {
                if self.match_count != 0 {
                    self.first_delimiter = false;
                }
            } else if self.match_count == 1
                && (cfg.delimit == Delimit::Prepend
                    || (cfg.delimit == Delimit::Separate && !self.first_delimiter))
            {
                out.bytes(buf, &[cfg.delim])?;
            }
        }
        if !matched || cfg.output_later_repeated {
            self.write_line(out, buf, prev, matched)?;
            self.prev = Some(this);
            if !matched {
                self.match_count = 0;
            }
        }
        Ok(())
    }

    /// GNU の `writeline`。
    fn write_line<W: Write>(
        &self,
        out: &mut Out<'_, W>,
        buf: &[u8],
        p: Prev,
        matched: bool,
    ) -> io::Result<()> {
        if !self.cfg.writes(matched, self.match_count) {
            return Ok(());
        }
        if self.cfg.count {
            let mut tmp = [0u8; 32];
            out.bytes(buf, format_count(self.match_count + 1, &mut tmp))?;
        }
        self.write_prev(out, buf, p)
    }

    /// 入力の終わりの処理。`read_failed` なら GNU と同じく保留中の行を出力しない。
    fn finish<W: Write>(
        &mut self,
        out: &mut Out<'_, W>,
        buf: &[u8],
        read_failed: bool,
    ) -> io::Result<()> {
        if self.immediate {
            if matches!(self.cfg.grouping, Grouping::Both | Grouping::Append)
                && self.first_group_printed
            {
                out.bytes(buf, &[self.cfg.delim])?;
            }
        } else if let Some(p) = self.prev {
            if !read_failed {
                self.write_line(out, buf, p, false)?;
            }
        }
        Ok(())
    }
}

/// `printf ("%7" PRIuMAX " ", n)` と同じ文字列を `tmp` に作る。
fn format_count(mut n: u64, tmp: &mut [u8; 32]) -> &[u8] {
    let end = tmp.len();
    tmp[end - 1] = b' ';
    let mut i = end - 1;
    loop {
        i -= 1;
        tmp[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    while end - 1 - i < 7 {
        i -= 1;
        tmp[i] = b' ';
    }
    &tmp[i..]
}

/// 区切り `delim` の位置。
///
/// 短い行が多いので先頭の 16 バイトは 1 バイトずつ調べ、その先は 64 バイトごとに
/// 区切りを含むかを調べる (分岐の無い畳み込みにして自動ベクトル化させる)。
/// 長い行では memchr クレート並みに速く、短い行では標準の `position` と変わらない。
fn find_delim(hay: &[u8], delim: u8) -> Option<usize> {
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

/// `input` を読んで結果を `w` に書く。
///
/// `interactive` なら、入力を待つ前に出力を書き出す (パイプや端末からの入力でも
/// 結果がすぐに見えるようにする)。
pub fn uniq<R: Read, W: Write>(
    cfg: &Config,
    input: &mut R,
    w: &mut W,
    interactive: bool,
) -> Result<(), Error> {
    let mut state = State {
        cfg: *cfg,
        immediate: cfg.output_unique && cfg.output_first_repeated && !cfg.count,
        prev: None,
        saved: Vec::new(),
        first_group_printed: false,
        match_count: 0,
        first_delimiter: true,
    };
    let whole_line = cfg.whole_line();
    let delim = cfg.delim;
    let mut out = Out { w, span: (0, 0) };
    let mut buf = vec![0u8; IN_BUF_SIZE];
    // 未処理のデータは buf[start..end]
    let mut start = 0;
    let mut end = 0;
    // buf[start..scanned] に区切りが無いことを確認済み (長い行で探索をやり直さない)
    let mut scanned = 0;
    // 処理中の行が直前の行と異なると確定済み (行全体の比較の先読みをやり直さない)
    let mut known_different = false;
    let mut read_error = None;
    let mut eof = false;

    loop {
        // バッファ内の完全な行を処理する
        loop {
            let rest = &buf[start..end];
            let mut known = known_different.then_some(false);
            let mut found = None;
            match state.prev {
                // 行全体の比較なら、直前の行と同じかを先に調べる。重複が続く入力では
                // 区切りの探索と比較が 1 回で済む。直前の行と (大文字・小文字を除いて)
                // 等しい部分は区切りを含まないので、その直後が区切りなら 1 行と確定する。
                // 違えば、区切りの探索の結果に関わらず異なる行と確定する
                Some(p) if whole_line && !known_different && rest.len() > p.len => {
                    let prev = &state.prev_with_delim(&buf, p)[..p.len];
                    if rest[p.len] == delim && cfg.eq_keys(&rest[..p.len], prev) {
                        known = Some(true);
                        found = Some(p.len);
                    } else {
                        known = Some(false);
                        known_different = true;
                    }
                }
                _ => {}
            }
            if found.is_none() {
                let from = scanned.max(start);
                match find_delim(&buf[from..end], delim) {
                    Some(i) => found = Some(from - start + i),
                    None => scanned = end,
                }
            }
            let Some(len) = found else {
                break;
            };
            state
                .line(&mut out, &buf, start, len, known)
                .map_err(Error::Write)?;
            start += len + 1;
            known_different = false;
        }
        if eof {
            break;
        }

        // 詰め直して続きを読む
        out.flush_span(&buf).map_err(Error::Write)?;
        state.save_prev(&buf);
        if start > 0 {
            buf.copy_within(start..end, 0);
            end -= start;
            scanned = scanned.saturating_sub(start);
            start = 0;
        }
        if end == buf.len() {
            buf.resize(buf.len() * 2, 0);
        }
        if interactive {
            out.w.flush().map_err(Error::Write)?;
        }
        let n = loop {
            match input.read(&mut buf[end..]) {
                Ok(n) => break n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    read_error = Some(e);
                    break 0;
                }
            }
        };
        if n > 0 {
            end += n;
            continue;
        }
        // 入力の終わり。区切りで終わらない最後の行に区切りを補う。
        // 読み込みエラーなら、GNU (readlinebuffer_delim は ferror なら NULL を返す) と同じく
        // 最後の不完全な行は捨てる
        eof = true;
        if start < end && read_error.is_none() {
            if end == buf.len() {
                buf.push(0);
            }
            buf[end] = delim;
            end += 1;
        }
    }
    state
        .finish(&mut out, &buf, read_error.is_some())
        .map_err(Error::Write)?;
    out.flush_span(&buf).map_err(Error::Write)?;
    match read_error {
        Some(e) => Err(Error::Read(e)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_delim_matches_position() {
        for len in [0usize, 1, 15, 16, 17, 63, 64, 80, 81, 200, 1000] {
            for at in (0..len).step_by(7).chain([len.saturating_sub(1)]) {
                let mut v = vec![b'a'; len];
                if len > 0 {
                    v[at] = b'\n';
                }
                let want = v.iter().position(|&b| b == b'\n');
                assert_eq!(find_delim(&v, b'\n'), want, "len={len} at={at}");
            }
        }
    }

    #[test]
    fn count_format() {
        let mut tmp = [0u8; 32];
        assert_eq!(format_count(1, &mut tmp), b"      1 ");
        assert_eq!(format_count(1234567, &mut tmp), b"1234567 ");
        assert_eq!(format_count(12345678, &mut tmp), b"12345678 ");
        assert_eq!(
            format_count(u64::MAX, &mut tmp),
            format!("{} ", u64::MAX).as_bytes()
        );
    }

    fn cfg() -> Config {
        Config {
            skip_fields: 0,
            skip_chars: 0,
            check_chars: usize::MAX,
            ignore_case: false,
            delim: b'\n',
            count: false,
            output_unique: true,
            output_first_repeated: true,
            output_later_repeated: false,
            delimit: Delimit::None,
            grouping: Grouping::None,
        }
    }

    #[test]
    fn key_skips_fields_then_chars() {
        let c = Config {
            skip_fields: 2,
            skip_chars: 1,
            check_chars: 3,
            ..cfg()
        };
        assert_eq!(c.key_range(b"  a\tb  cdefg"), (6, 3));
        assert_eq!(c.key_range(b"a"), (1, 0));
        // \v や \f はフィールドの区切りではない
        assert_eq!(c.key_range(b"a\x0bb c d"), (6, 1));
    }

    #[test]
    fn ignore_case_is_ascii_only() {
        let c = Config {
            ignore_case: true,
            ..cfg()
        };
        assert!(c.eq_keys(b"aBc", b"AbC"));
        assert!(!c.eq_keys("é".as_bytes(), "É".as_bytes()));
    }

    /// `data` を少しずつ返した後、`fail` なら読み込みエラーを返す入力。
    struct Chunked<'a> {
        data: &'a [u8],
        chunk: usize,
        fail: bool,
    }

    impl Read for Chunked<'_> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            if self.data.is_empty() {
                return if self.fail {
                    Err(io::Error::from_raw_os_error(5))
                } else {
                    Ok(0)
                };
            }
            let n = self.chunk.min(self.data.len()).min(out.len());
            out[..n].copy_from_slice(&self.data[..n]);
            self.data = &self.data[n..];
            Ok(n)
        }
    }

    fn run(c: &Config, data: &[u8], chunk: usize, fail: bool) -> (Vec<u8>, bool) {
        let mut input = Chunked { data, chunk, fail };
        let mut out = Vec::new();
        let r = uniq(c, &mut input, &mut out, false);
        (out, matches!(r, Err(Error::Read(_))))
    }

    #[test]
    fn read_error_drops_incomplete_line() {
        // GNU と同じ: 不完全な最後の行は捨て、-c 等では保留中の行も出力しない
        assert_eq!(run(&cfg(), b"a\na\nb", 1, true), (b"a\n".to_vec(), true));
        let counted = Config {
            count: true,
            ..cfg()
        };
        assert_eq!(run(&counted, b"a\na\nb", 2, true), (Vec::new(), true));
        let append = Config {
            grouping: Grouping::Append,
            ..cfg()
        };
        assert_eq!(
            run(&append, b"a\na\nb", 3, true),
            (b"a\na\n\n".to_vec(), true)
        );
        // エラーでなければ最後の行に区切りを補う
        assert_eq!(
            run(&cfg(), b"a\na\nb", 1, false),
            (b"a\nb\n".to_vec(), false)
        );
    }

    #[test]
    fn long_lines_in_small_chunks() {
        let long = vec![b'x'; 3 * IN_BUF_SIZE + 7];
        let data = [&long[..], b"\n", &long, b"\n", &long, b"y"].concat();
        for c in [
            cfg(),
            Config {
                skip_chars: 1,
                ..cfg()
            },
        ] {
            let (out, err) = run(&c, &data, 4096, false);
            assert!(!err);
            assert_eq!(out, [&long[..], b"\n", &long, b"y\n"].concat());
        }
    }
}
