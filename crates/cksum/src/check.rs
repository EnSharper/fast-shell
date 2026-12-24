//! `--check`: チェックサムの一覧を読んで検証する (GNU 9.4 の `digest_check`・`split_3`)。
//!
//! GNU と同じく、行の解析で決まったアルゴリズム・ダイジェスト長・BSD 逆順形式の判定は
//! 以降の行・一覧ファイルにも引き継ぐ (エラーメッセージのアルゴリズム名にも影響する)。
//! 解析は 1 行ずつ順に行い、行ごとにそのときの値を [`Entry`] に残して、ファイルの計算だけを
//! [`parallel::run`] に任せる。

use std::borrow::Cow;
use std::ffi::OsStr;
use std::io::{self, BufRead, BufReader};

use fsh_common::argmatch::argmatch_exact;
use fsh_common::ctype::is_blank;
use fsh_common::osstr;
use fsh_common::out::LineOut;
use fsh_common::quote::{shell_quote, shell_quote_os, Style};
use fsh_common::xstrtol::{xstrtoumax_base, Status};
use fsh_common::InFile;

use crate::algo::{Algo, Output, ALGORITHM_TAGS, BLAKE2B_MAX_BITS};
use crate::args::Options;
use crate::mode::Mode;
use crate::output::{problematic_chars, push_base64, push_filename};
use crate::parallel::{self, Target};
use crate::{DigestError, Digester};

/// 未指定のアルゴリズムで、タグを探す長さの上限 (最長のタグ `BLAKE2b` / `SHA224` 等の長さ)。
const MAX_TAG_LEN: usize = 7;

/// `cksum`・`b2sum` で有効な行の最小の長さ (GNU の `MIN_DIGEST_LINE_LENGTH`、`-l 8` の場合)。
const MIN_DIGEST_LINE_LENGTH: usize = 3;

fn is_base64(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'+' || c == b'/'
}

/// Base64 で `n` バイトを表す文字数 (GNU の `BASE64_LENGTH`)。
fn base64_length(n: u64) -> u64 {
    n.div_ceil(3) * 4
}

/// 解析した 1 行。
struct Parsed {
    /// ダイジェストの文字列。
    digest: Vec<u8>,
    file_name: Vec<u8>,
}

/// 一覧の 1 行の内容。
enum Entry {
    /// 形式が正しくない行。
    Misformatted {
        line_number: u64,
        /// その行までの解析で決まったアルゴリズム (メッセージに使う)。
        algo: Algo,
    },
    File {
        parsed: Parsed,
        algo: Algo,
        digest_bits: u64,
        digest_hex_bytes: u64,
    },
}

/// 一覧を読むバッファの大きさ。
const LIST_BUF_SIZE: usize = 64 * 1024;

/// 通常ファイルの一覧を読むバッファの大きさの上限 (バッファに読んだ分ごとに、ファイルの計算を複数の
/// スレッドに分けるため、大きめにする)。
const MAX_LIST_BUF_SIZE: usize = 1024 * 1024;

/// 検証の状態 (GNU の大域変数に当たるものを含む)。
pub struct Checker<'a> {
    opts: &'a Options,
    utf8: bool,
    /// 現在のアルゴリズム (GNU の `cksum_algorithm`)。
    algo: Algo,
    /// 現在のダイジェスト長 (ビット)。
    digest_bits: u64,
    /// 16 進数で表したダイジェストの文字数。
    digest_hex_bytes: u64,
    /// BSD 逆順形式 (`DIGEST NAME`) の判定 (-1: 未定、0: 標準形式、1: 逆順形式)。
    bsd_reversed: i8,
    /// 有効な行の最小の長さ (GNU の `min_digest_line_length`)。
    min_line_len: usize,
    /// Base64 のダイジェストを受け付けるか (`cksum` だけ)。
    base64: bool,
    /// BSD 形式の行でアルゴリズム名の後ろの `-BITS` を解釈するか (`cksum`・`b2sum`)。
    tag_length: bool,
}

impl<'a> Checker<'a> {
    pub fn new(opts: &'a Options, utf8: bool) -> Checker<'a> {
        Checker {
            opts,
            utf8,
            algo: opts.algo,
            digest_bits: opts.digest_bits,
            digest_hex_bytes: opts.digest_bits / 4,
            bsd_reversed: -1,
            min_line_len: if opts.mode.has_length() {
                MIN_DIGEST_LINE_LENGTH
            } else {
                // 16 進数のダイジェスト + 空白 + 1 文字以上のファイル名
                (opts.digest_bits / 4) as usize + 2
            },
            base64: opts.mode == Mode::Cksum,
            tag_length: opts.mode.has_length(),
        }
    }

    /// 一覧ファイル `name` を検証する。成功なら真。
    pub fn check_file(&mut self, name: &OsStr, digester: &mut Digester, out: &mut LineOut) -> bool {
        let is_stdin = name == "-";
        let shown = if is_stdin {
            shell_quote(b"standard input", Style::IfNeeded, self.utf8)
        } else {
            shell_quote_os(name, Style::IfNeeded, self.utf8)
        };
        let file = if is_stdin {
            fsh_common::stdin_file()
        } else {
            InFile::open(name)
        };
        let file = match file {
            Ok(f) => f,
            Err(e) => {
                fsh_common::report_error(
                    self.opts.mode.prog(),
                    format!("{shown}: {}", fsh_common::io_error_message(&e)),
                );
                return false;
            }
        };
        let capacity = match fsh_common::regular_file_metadata(&file) {
            Ok(Some(meta)) => usize::try_from(meta.len())
                .unwrap_or(usize::MAX)
                .clamp(LIST_BUF_SIZE, MAX_LIST_BUF_SIZE),
            _ => LIST_BUF_SIZE,
        };
        let mut reader = BufReader::with_capacity(capacity, file);

        let mut n_misformatted: u64 = 0;
        let mut n_mismatched: u64 = 0;
        let mut n_open_or_read_failures: u64 = 0;
        let mut properly_formatted = false;
        let mut matched = false;
        let mut line_number: u64 = 0;
        let mut text = Vec::new();
        let mut read_error = false;
        let mut entries = Vec::new();
        let mut at_end = false;

        while !at_end {
            // 続きを読んで待たされる前に、既に読んだ行のファイルを検証する (一覧がパイプから少しずつ
            // 届く場合の、結果を表示する時点を変えないため)
            entries.clear();
            loop {
                line_number += 1;
                match self.read_entry(&mut reader, line_number, is_stdin) {
                    Ok(Some(entry)) => entries.extend(entry),
                    Ok(None) => at_end = true,
                    Err(_) => {
                        read_error = true;
                        at_end = true;
                    }
                }
                if at_end || !reader.buffer().contains(&b'\n') {
                    break;
                }
            }
            let target = |i: usize| match &entries[i] {
                Entry::Misformatted { .. } => None,
                Entry::File {
                    parsed,
                    algo,
                    digest_bits,
                    ..
                } => Some(Target {
                    name: Cow::Owned(osstr::from_bytes(&parsed.file_name)),
                    algo: *algo,
                    digest_bits: *digest_bits,
                }),
            };
            let opts = self.opts;
            let prog = opts.mode.prog();
            let (utf8, base64) = (self.utf8, self.base64);
            parallel::run(entries.len(), target, digester, |i, result| {
                let (parsed, digest_bits, digest_hex_bytes) = match &entries[i] {
                    Entry::Misformatted { line_number, algo } => {
                        n_misformatted += 1;
                        if opts.warn {
                            fsh_common::report_error(
                                prog,
                                format!(
                                    "{shown}: {line_number}: improperly formatted {} checksum line",
                                    algo.tag()
                                ),
                            );
                        }
                        return;
                    }
                    Entry::File {
                        parsed,
                        digest_bits,
                        digest_hex_bytes,
                        ..
                    } => (parsed, *digest_bits, *digest_hex_bytes),
                };
                properly_formatted = true;
                let needs_escape = !opts.status_only && problematic_chars(&parsed.file_name);
                text.clear();
                match result {
                    Some(Err(DigestError::Open(e)))
                        if opts.ignore_missing && e.kind() == io::ErrorKind::NotFound => {}
                    Some(Err(e)) => {
                        e.report(prog, &osstr::from_bytes(&parsed.file_name), utf8);
                        n_open_or_read_failures += 1;
                        if !opts.status_only {
                            if needs_escape {
                                text.push(b'\\');
                            }
                            push_filename(&mut text, &parsed.file_name, needs_escape);
                            text.extend_from_slice(b": FAILED open or read\n");
                        }
                    }
                    Some(Ok((output, _))) => {
                        let digest = match output {
                            Output::Digest(d) => d,
                            // bsd・sysv・crc は検証できない (解析の段階で除いている)
                            _ => Vec::new(),
                        };
                        let ok = digest_matches(
                            &parsed.digest,
                            &digest,
                            digest_bits,
                            digest_hex_bytes,
                            base64,
                        );
                        if ok {
                            matched = true;
                        } else {
                            n_mismatched += 1;
                        }
                        if !opts.status_only {
                            if !ok || !opts.quiet {
                                if needs_escape {
                                    text.push(b'\\');
                                }
                                push_filename(&mut text, &parsed.file_name, needs_escape);
                            }
                            if !ok {
                                text.extend_from_slice(b": FAILED\n");
                            } else if !opts.quiet {
                                text.extend_from_slice(b": OK\n");
                            }
                        }
                    }
                    None => {}
                }
                out.write(&text);
            });
        }

        if read_error {
            fsh_common::report_error(self.opts.mode.prog(), format!("{shown}: read error"));
            return false;
        }

        if !properly_formatted {
            fsh_common::report_error(
                self.opts.mode.prog(),
                format!("{shown}: no properly formatted checksum lines found"),
            );
        } else if !self.opts.status_only {
            let plural = |n: u64, one: &str, many: &str| {
                if n == 1 {
                    one.replace('#', "1")
                } else {
                    many.replace('#', &n.to_string())
                }
            };
            if n_misformatted != 0 {
                fsh_common::report_error(
                    self.opts.mode.prog(),
                    plural(
                        n_misformatted,
                        "WARNING: # line is improperly formatted",
                        "WARNING: # lines are improperly formatted",
                    ),
                );
            }
            if n_open_or_read_failures != 0 {
                fsh_common::report_error(
                    self.opts.mode.prog(),
                    plural(
                        n_open_or_read_failures,
                        "WARNING: # listed file could not be read",
                        "WARNING: # listed files could not be read",
                    ),
                );
            }
            if n_mismatched != 0 {
                fsh_common::report_error(
                    self.opts.mode.prog(),
                    plural(
                        n_mismatched,
                        "WARNING: # computed checksum did NOT match",
                        "WARNING: # computed checksums did NOT match",
                    ),
                );
            }
            if self.opts.ignore_missing && !matched {
                fsh_common::report_error(
                    self.opts.mode.prog(),
                    format!("{shown}: no file was verified"),
                );
            }
        }

        properly_formatted
            && matched
            && n_mismatched == 0
            && n_open_or_read_failures == 0
            && (!self.opts.strict || n_misformatted == 0)
    }

    /// 一覧の次の 1 行を読んで解析する。空行と注釈の行は `Some(None)`、終わりなら `None`。
    fn read_entry(
        &mut self,
        reader: &mut impl BufRead,
        line_number: u64,
        is_stdin: bool,
    ) -> io::Result<Option<Option<Entry>>> {
        let mut line = Vec::new();
        if read_line(reader, &mut line)? == 0 {
            return Ok(None);
        }
        if line[0] == b'#' {
            return Ok(Some(None));
        }
        let mut len = line.len();
        if line[len - 1] == b'\n' {
            len -= 1;
        }
        if len > 0 && line[len - 1] == b'\r' {
            len -= 1;
        }
        if len == 0 {
            return Ok(Some(None));
        }
        line.truncate(len);
        line.push(0);

        let parsed = self
            .split_3(&mut line, len)
            .filter(|p| !(is_stdin && p.file_name == b"-"));
        Ok(Some(Some(match parsed {
            Some(parsed) => Entry::File {
                parsed,
                algo: self.algo,
                digest_bits: self.digest_bits,
                digest_hex_bytes: self.digest_hex_bytes,
            },
            None => Entry::Misformatted {
                line_number,
                algo: self.algo,
            },
        })))
    }

    /// GNU の `split_3`。`s` は長さ `s_len` の行の後ろに NUL を 1 つ付けたもの (書き換える)。
    fn split_3(&mut self, s: &mut [u8], s_len: usize) -> Option<Parsed> {
        let at = |s: &[u8], i: usize| s.get(i).copied().unwrap_or(0);
        let mut escaped = false;
        let mut i = 0;
        while is_blank(at(s, i)) {
            i += 1;
        }
        if at(s, i) == b'\\' {
            i += 1;
            escaped = true;
        }

        if !self.opts.algorithm_specified {
            match algorithm_from_tag(&s[i..]) {
                Some(a) if a <= Algo::Crc => return None,
                Some(a) => self.algo = a,
                None => return None,
            }
        }

        let tag = self.algo.tag().as_bytes();
        if s[i..].starts_with(tag) {
            i += tag.len();
            if self.tag_length {
                i = self.parse_tag_length(s, i)?;
            }
            if at(s, i) == b' ' {
                i += 1;
            }
            if at(s, i) == b'(' {
                i += 1;
                return self.bsd_split_3(s, i, s_len.saturating_sub(i), escaped);
            }
            return None;
        }

        if s_len - i < self.min_line_len + usize::from(at(s, i) == b'\\') {
            return None;
        }
        let digest_start = i;

        if self.algo == Algo::Blake2b {
            let hex = s[i..].iter().take_while(|c| c.is_ascii_hexdigit()).count() as u64;
            if hex < 2 || hex % 2 != 0 || BLAKE2B_MAX_BITS / 4 < hex {
                return None;
            }
            self.digest_hex_bytes = hex;
            self.digest_bits = hex * 4;
        }

        while at(s, i) != 0 && !is_blank(at(s, i)) {
            i += 1;
        }
        if i == s_len {
            return None;
        }
        let d_len = i - digest_start;
        s[i] = 0;
        i += 1;
        if !self.valid_digits(&s[digest_start..], d_len) {
            return None;
        }
        let digest = s[digest_start..digest_start + d_len].to_vec();

        if s_len - i == 1 || (at(s, i) != b' ' && at(s, i) != b'*') {
            if self.bsd_reversed == 0 {
                return None;
            }
            self.bsd_reversed = 1;
        } else if self.bsd_reversed != 1 {
            self.bsd_reversed = 0;
            i += 1;
        }

        let file_name = if escaped {
            filename_unescape(&s[i..s_len])?
        } else {
            c_str(&s[i..]).to_vec()
        };
        Some(Parsed { digest, file_name })
    }

    /// BSD 形式の行のアルゴリズム名の直後 (`s[i]`) を解釈し、続きの位置を返す
    /// (GNU の `split_3` の `HASH_ALGO_BLAKE2 || HASH_ALGO_CKSUM` の部分)。
    ///
    /// アルゴリズム名の直後の 1 文字を NUL にし (`(` なら戻す)、`-BITS` があれば
    /// ダイジェスト長として読む。
    fn parse_tag_length(&mut self, s: &mut [u8], mut i: usize) -> Option<usize> {
        let at = |s: &[u8], i: usize| s.get(i).copied().unwrap_or(0);
        let length_specified = at(s, i) == b'-';
        let openssl_format = at(s, i) == b'(';
        if i < s.len() {
            s[i] = 0;
        }
        i += 1;
        if openssl_format {
            i -= 1;
            s[i] = b'(';
        }
        self.digest_bits = self.algo.bits();
        if length_specified {
            let r = xstrtoumax_base(s.get(i..).unwrap_or_default(), 0, None);
            if !(r.status == Status::Ok
                && 0 < r.value
                && r.value <= self.digest_bits
                && r.value % 8 == 0)
            {
                return None;
            }
            i += r.end;
            self.digest_bits = r.value;
        }
        self.digest_hex_bytes = self.digest_bits / 4;
        Some(i)
    }

    /// GNU の `bsd_split_3`。`s[base..base + len]` は `(` の後ろから行末まで。
    fn bsd_split_3(&self, s: &mut [u8], base: usize, len: usize, escaped: bool) -> Option<Parsed> {
        if len == 0 {
            return None;
        }
        let mut j = len - 1;
        while j > 0 && s[base + j] != b')' {
            j -= 1;
        }
        if s[base + j] != b')' {
            return None;
        }
        let file_name = if escaped {
            filename_unescape(&s[base..base + j])?
        } else {
            c_str(&s[base..base + j]).to_vec()
        };
        let at = |i: usize| s.get(base + i).copied().unwrap_or(0);
        let mut i = j + 1;
        while is_blank(at(i)) {
            i += 1;
        }
        if at(i) != b'=' {
            return None;
        }
        i += 1;
        while is_blank(at(i)) {
            i += 1;
        }
        let d_len = len.checked_sub(i)?;
        let digest = &s[base + i..];
        if !self.valid_digits(digest, d_len) {
            return None;
        }
        Some(Parsed {
            digest: digest[..d_len].to_vec(),
            file_name,
        })
    }

    /// GNU の `valid_digits`。`s` の先頭 `len` 文字が Base64 か 16 進数のダイジェストで、
    /// その直後が NUL (行末) なら真。
    fn valid_digits(&self, s: &[u8], len: usize) -> bool {
        let at = |i: usize| s.get(i).copied().unwrap_or(0);
        let len64 = len as u64;
        if self.base64 && len64 == base64_length(self.digest_bits / 8) {
            let n_chars = len.saturating_sub((self.digest_bits % 3) as usize);
            if !(0..n_chars).all(|k| is_base64(at(k))) {
                return false;
            }
            if !(n_chars..len).all(|k| at(k) == b'=') {
                return false;
            }
        } else if len64 == self.digest_hex_bytes {
            if !(0..len).all(|k| at(k).is_ascii_hexdigit()) {
                return false;
            }
        } else {
            return false;
        }
        at(len) == 0
    }
}

/// 一覧のダイジェスト文字列 `expected` と計算結果 `digest` を比べる (GNU の `b64_equal` / `hex_equal`)。
/// `digest_bits`・`digest_hex_bytes` は、その行を解析したときの値。
fn digest_matches(
    expected: &[u8],
    digest: &[u8],
    digest_bits: u64,
    digest_hex_bytes: u64,
    base64: bool,
) -> bool {
    let n_bytes = (digest_bits / 8) as usize;
    let digest = &digest[..n_bytes.min(digest.len())];
    let d_len = expected.len() as u64;
    if base64 && d_len < digest_hex_bytes {
        let mut b64 = Vec::new();
        push_base64(&mut b64, digest);
        expected == b64.as_slice()
    } else if d_len == digest_hex_bytes {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let n = (digest_hex_bytes / 2) as usize;
        digest.len() >= n
            && digest[..n].iter().enumerate().all(|(i, &b)| {
                expected[2 * i].to_ascii_lowercase() == HEX[usize::from(b >> 4)]
                    && expected[2 * i + 1].to_ascii_lowercase() == HEX[usize::from(b & 0xf)]
            })
    } else {
        false
    }
}

/// 行の先頭のアルゴリズム名 (GNU の `algorithm_from_tag`)。
fn algorithm_from_tag(s: &[u8]) -> Option<Algo> {
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let mut i = 0;
    while i <= MAX_TAG_LEN && at(i) != 0 && !is_blank(at(i)) && at(i) != b'-' && at(i) != b'(' {
        i += 1;
    }
    if i > MAX_TAG_LEN {
        return None;
    }
    argmatch_exact(&s[..i], &ALGORITHM_TAGS)
}

/// C 文字列として見た `s` (最初の NUL の手前まで)。
fn c_str(s: &[u8]) -> &[u8] {
    match s.iter().position(|&c| c == 0) {
        Some(n) => &s[..n],
        None => s,
    }
}

/// GNU の `filename_unescape`。`\\n`・`\\r`・`\\\\` を戻す。不正なら `None`。
fn filename_unescape(s: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b'\\' => {
                i += 1;
                match s.get(i) {
                    Some(b'n') => out.push(b'\n'),
                    Some(b'r') => out.push(b'\r'),
                    Some(b'\\') => out.push(b'\\'),
                    _ => return None,
                }
            }
            0 => return None,
            c => out.push(c),
        }
        i += 1;
    }
    Some(out)
}

/// 改行までの 1 行を読む (GNU の `getline`)。`EINTR` は読み直す。
fn read_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<usize> {
    loop {
        match reader.read_until(b'\n', line) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            r => return r,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_detection() {
        assert_eq!(algorithm_from_tag(b"SHA256 (f) = x"), Some(Algo::Sha256));
        assert_eq!(algorithm_from_tag(b"BLAKE2b-256 (f)"), Some(Algo::Blake2b));
        assert_eq!(algorithm_from_tag(b"MD5(f)= x"), Some(Algo::Md5));
        assert_eq!(algorithm_from_tag(b"sha256 (f)"), None);
        assert_eq!(algorithm_from_tag(b"SHA2560 (f)"), None);
    }

    #[test]
    fn unescape() {
        assert_eq!(filename_unescape(b"a\\nb\\\\"), Some(b"a\nb\\".to_vec()));
        assert_eq!(filename_unescape(b"a\\"), None);
        assert_eq!(filename_unescape(b"a\\t"), None);
        assert_eq!(filename_unescape(b"a\0"), None);
    }
}
