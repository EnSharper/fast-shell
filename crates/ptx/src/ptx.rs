//! 順列索引の本体 (GNU ptx の `find_occurs_in_text`・`sort_found_occurs`・
//! `fix_output_parameters`・`define_all_fields`・`output_one_*_line`)。
//!
//! GNU 9.4 の ptx はバイト単位で動く。語の文字 (`isalpha`)・空白 (`isspace`)・大文字への変換
//! (`toupper`) は C と UTF-8 のロケールではどれも ASCII の文字だけが対象なので、ここでも
//! ASCII だけを扱う。テキスト中の位置は GNU のポインタの代わりに、ファイルの内容の先頭からの
//! 位置 (`i64`。GNU と同じく範囲外や負の値になる計算もそのまま行う) で表す。

use std::cmp::Ordering;
use std::io::{self, Write};

use fsh_common::out::Out;
use fsh_common::regex::Regex;

use crate::args::Format;

/// 正規表現の照合のエラー (GNU の `matcher_error`)。
#[derive(Debug)]
pub struct MatcherError;

/// 語の表 (`-i` `-o` のファイル。GNU の `WORD_TABLE`)。
#[derive(Debug, Default)]
pub struct WordTable {
    /// [`compare_words`] の順に並べた語。
    words: Vec<Vec<u8>>,
}

impl WordTable {
    /// GNU の `digest_word_file`: 1 行に 1 語。空行は無視する。
    pub fn new(contents: &[u8], fold: bool) -> WordTable {
        let mut words: Vec<Vec<u8>> = contents
            .split(|&c| c == b'\n')
            .filter(|w| !w.is_empty())
            .map(<[u8]>::to_vec)
            .collect();
        words.sort_unstable_by(|a, b| compare_words(a, b, fold));
        WordTable { words }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// GNU の `search_table`。
    fn contains(&self, word: &[u8], fold: bool) -> bool {
        self.words
            .binary_search_by(|w| compare_words(w, word, fold))
            .is_ok()
    }
}

/// `isspace` (C ロケールと UTF-8 ロケールの 1 バイト)。
#[inline]
fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// GNU の `compare_words`: バイト (`-f` なら英小文字を大文字にしたもの) の辞書順。
/// 一方が他方の接頭辞なら短いほうが先。
fn compare_words(a: &[u8], b: &[u8], fold: bool) -> Ordering {
    if !fold {
        return a.cmp(b);
    }
    for (x, y) in a.iter().zip(b) {
        match x.to_ascii_uppercase().cmp(&y.to_ascii_uppercase()) {
            Ordering::Equal => {}
            o => return o,
        }
    }
    a.len().cmp(&b.len())
}

/// 語の先頭 8 バイト (`-f` なら大文字にしたもの) をビッグエンディアンで並べた値 (足りない分は 0)。
/// この値の大小は [`compare_words`] の順と矛盾しない (等しいときだけ全体を比べる)。
fn prefix_key(word: &[u8], fold: bool) -> u64 {
    let mut b = [0u8; 8];
    let n = word.len().min(8);
    b[..n].copy_from_slice(&word[..n]);
    if fold {
        b.make_ascii_uppercase();
    }
    u64::from_be_bytes(b)
}

/// 語の出現 (GNU の `OCCURS`)。位置はファイルの内容の先頭から数える。
#[derive(Clone, Copy, Debug)]
struct Occurs {
    /// 語の先頭。
    start: usize,
    /// 語の長さ。
    size: usize,
    /// 左の文脈の先頭。
    left: usize,
    /// 右の文脈の終わり。
    right: usize,
    /// 自動の参照 (`-A`) では全ファイルを通した行の番号 (0 から)、入力の参照 (`-r`) では行頭の位置。
    reference: i64,
    file: u32,
}

/// 語の見つけ方。
pub enum WordMatcher {
    /// `-W` の正規表現。
    Regex(Box<Regex>),
    /// 語を作る文字の表 (GNU の `word_fastmap`)。
    Fastmap(Box<[bool; 256]>),
}

/// 処理の設定。
pub struct Config {
    pub gnu_extensions: bool,
    pub auto_reference: bool,
    pub input_reference: bool,
    pub right_reference: bool,
    pub ignore_case: bool,
    pub line_width: i64,
    pub gap_size: i64,
    /// 切り詰めの印 (空なら印を付けない)。
    pub truncation: Vec<u8>,
    pub macro_name: Vec<u8>,
    pub format: Format,
    /// 文の区切りの正規表現 (`None` は入力全体を 1 つの文とする)。
    pub context_regex: Option<Box<Regex>>,
    pub word: WordMatcher,
    pub ignore: Option<WordTable>,
    pub only: Option<WordTable>,
}

/// 入力を読み終えた後の状態。
pub struct Ptx {
    cfg: Config,
    texts: Vec<Vec<u8>>,
    /// 自動の参照に使うファイル名 (標準入力は空)。
    names: Vec<Vec<u8>>,
    /// 各ファイルを読み終えた時点の行数 (GNU の `file_line_count`)。
    file_line_count: Vec<i64>,
    occurs: Vec<Occurs>,
    total_line_count: i64,
    maximum_word_length: i64,
    reference_max_width: i64,
}

/// 範囲 `[start, end)` (GNU の `BLOCK`)。`start >= end` なら空。
#[derive(Clone, Copy, Debug, Default)]
struct Block {
    start: i64,
    end: i64,
}

impl Block {
    fn len(self) -> i64 {
        self.end - self.start
    }
}

/// 1 行分の欄 (`define_all_fields` の結果)。
#[derive(Debug, Default)]
struct Fields {
    tail: Block,
    tail_truncation: bool,
    before: Block,
    before_truncation: bool,
    keyafter: Block,
    keyafter_truncation: bool,
    head: Block,
    head_truncation: bool,
}

/// 出力の設定 (`fix_output_parameters` の結果)。
struct OutputParams {
    half_line_width: i64,
    before_max_width: i64,
    keyafter_max_width: i64,
    /// 切り詰めの印の長さ (印が無ければ 0)。
    truncation_len: i64,
    /// 特別な出力をする文字 (GNU の `edited_flag`)。
    edited: [bool; 256],
}

/// テキストの読み取りと語の飛ばし方 (GNU の `SKIP_*` マクロ)。
struct Text<'a> {
    buf: &'a [u8],
    word: &'a WordMatcher,
}

impl Text<'_> {
    /// 位置 `i` のバイト。範囲外は 0 (GNU が読む末尾の NUL に当たる)。
    #[inline]
    fn at(&self, i: i64) -> u8 {
        usize::try_from(i)
            .ok()
            .and_then(|i| self.buf.get(i))
            .copied()
            .unwrap_or(0)
    }

    /// `c..limit` がバッファの中に収まるなら、その範囲。
    #[inline]
    fn range(&self, c: i64, limit: i64) -> Option<&[u8]> {
        let c = usize::try_from(c).ok()?;
        let limit = usize::try_from(limit).ok()?;
        self.buf.get(c..limit)
    }

    fn skip_non_white(&self, c: i64, limit: i64) -> i64 {
        match self.range(c, limit) {
            Some(s) => c + s.iter().position(|&b| is_space(b)).unwrap_or(s.len()) as i64,
            None => {
                let mut c = c;
                while c < limit && !is_space(self.at(c)) {
                    c += 1;
                }
                c
            }
        }
    }

    fn skip_white(&self, c: i64, limit: i64) -> i64 {
        match self.range(c, limit) {
            Some(s) => c + s.iter().position(|&b| !is_space(b)).unwrap_or(s.len()) as i64,
            None => {
                let mut c = c;
                while c < limit && is_space(self.at(c)) {
                    c += 1;
                }
                c
            }
        }
    }

    fn skip_white_backwards(&self, c: i64, start: i64) -> i64 {
        match self.range(start, c) {
            Some(s) => start + s.iter().rposition(|&b| !is_space(b)).map_or(0, |p| p + 1) as i64,
            None => {
                let mut c = c;
                while c > start && is_space(self.at(c - 1)) {
                    c -= 1;
                }
                c
            }
        }
    }

    /// GNU の `SKIP_SOMETHING`: 語 1 つか、語でない 1 文字を飛ばす。
    fn skip_something(&self, c: i64, limit: i64) -> Result<i64, MatcherError> {
        match self.word {
            WordMatcher::Regex(re) => {
                // GNU は `re_match (cursor, limit - cursor, 0)`。長さが負なら一致しない
                let len = self.buf.len() as i64;
                if c < 0 || c > limit || limit > len {
                    return Ok(c + 1);
                }
                match re.match_at(&self.buf[c as usize..limit as usize], 0) {
                    Ok(Some(n)) => Ok(c + n as i64),
                    Ok(None) => Ok(c + 1),
                    Err(_) => Err(MatcherError),
                }
            }
            WordMatcher::Fastmap(map) => {
                if map[usize::from(self.at(c))] {
                    if let Some(s) = self.range(c, limit) {
                        return Ok(c + s
                            .iter()
                            .position(|&b| !map[usize::from(b)])
                            .unwrap_or(s.len()) as i64);
                    }
                    let mut c = c;
                    while c < limit && map[usize::from(self.at(c))] {
                        c += 1;
                    }
                    Ok(c)
                } else {
                    Ok(c + 1)
                }
            }
        }
    }

    /// 語を作る文字の表 (正規表現で語を探す場合は `None`)。
    fn fastmap(&self) -> Option<&[bool; 256]> {
        match self.word {
            WordMatcher::Fastmap(map) => Some(map),
            WordMatcher::Regex(_) => None,
        }
    }

    /// `p` から [`Text::skip_something`] を繰り返して `limit` へ向かうときに止まりうる位置か
    /// (`p < q < limit`)。語の途中 (前後のバイトがどちらも語の文字) でなければ止まる。
    #[inline]
    fn is_stop(&self, map: &[bool; 256], q: usize) -> bool {
        !(map[usize::from(self.buf[q - 1])] && map[usize::from(self.buf[q])])
    }

    /// GNU の `while (p + width < limit) SKIP_SOMETHING (p, limit);` の結果の `p`。
    fn advance_within(&self, p: i64, limit: i64, width: i64) -> Result<i64, MatcherError> {
        if let Some(map) = self.fastmap() {
            if width >= 0 && p >= 0 && limit <= self.buf.len() as i64 {
                // 止まりうる位置のうち、`limit - width` 以上で最小のもの
                let target = limit.saturating_sub(width);
                if target <= p {
                    return Ok(p);
                }
                let mut q = target as usize;
                while (q as i64) < limit && !self.is_stop(map, q) {
                    q += 1;
                }
                return Ok(q as i64);
            }
        }
        self.advance_within_slow(p, limit, width)
    }

    /// [`Text::advance_within`] を GNU と同じく 1 語ずつ進めて求める。
    fn advance_within_slow(&self, p: i64, limit: i64, width: i64) -> Result<i64, MatcherError> {
        let mut p = p;
        while p.saturating_add(width) < limit {
            if p >= limit {
                // `limit` 以降は 1 バイトずつ進む (GNU はここで終わらなくなる。`-G` で
                // 幅が負の場合)
                return Ok(limit.saturating_sub(width));
            }
            p = self.skip_something_progress(p, limit)?;
        }
        Ok(p)
    }

    /// GNU の
    /// `end = s; c = s; while (c < limit && c <= max) { end = c; SKIP_SOMETHING (c, limit); }
    /// if (c <= max) end = c;` の結果の `end`。
    fn extend_within(&self, s: i64, limit: i64, max: i64) -> Result<i64, MatcherError> {
        if let Some(map) = self.fastmap() {
            if s >= 0 && limit <= self.buf.len() as i64 {
                // 止まりうる位置のうち、`min(max, limit)` 以下で最大のもの (`limit` では必ず止まる)
                let m = max.min(limit);
                if m <= s {
                    return Ok(s);
                }
                let mut q = m as usize;
                while q as i64 > s && (q as i64) < limit && !self.is_stop(map, q) {
                    q -= 1;
                }
                return Ok(q as i64);
            }
        }
        self.extend_within_slow(s, limit, max)
    }

    /// [`Text::extend_within`] を GNU と同じく 1 語ずつ進めて求める。
    fn extend_within_slow(&self, s: i64, limit: i64, max: i64) -> Result<i64, MatcherError> {
        let mut end = s;
        let mut c = s;
        while c < limit && c <= max {
            end = c;
            c = self.skip_something_progress(c, limit)?;
        }
        if c <= max {
            end = c;
        }
        Ok(end)
    }

    /// ループの中の [`Text::skip_something`]。GNU は進まない場合に無限ループになるので、
    /// 少なくとも 1 進める。
    fn skip_something_progress(&self, c: i64, limit: i64) -> Result<i64, MatcherError> {
        let n = self.skip_something(c, limit)?;
        Ok(if n > c { n } else { c + 1 })
    }
}

/// 10 進数の桁数 (符号を含む)。
fn decimal_width(v: i64) -> i64 {
    let mut n = i64::from(v < 0) + 1;
    let mut x = v.unsigned_abs();
    while x >= 10 {
        x /= 10;
        n += 1;
    }
    n
}

impl Ptx {
    pub fn new(cfg: Config) -> Ptx {
        Ptx {
            cfg,
            texts: Vec::new(),
            names: Vec::new(),
            file_line_count: Vec::new(),
            occurs: Vec::new(),
            total_line_count: 0,
            maximum_word_length: 0,
            reference_max_width: 0,
        }
    }

    /// 1 つのファイルの内容を加えて語を探す (GNU の `main` のループの本体)。`name` は自動の
    /// 参照に使うファイル名 (標準入力は空)。
    pub fn add_file(&mut self, name: Vec<u8>, text: Vec<u8>) -> Result<(), FindError> {
        let file = self.texts.len();
        self.find_occurs(file, &text)?;
        self.texts.push(text);
        self.names.push(name);
        self.total_line_count += 1;
        self.file_line_count.push(self.total_line_count);
        Ok(())
    }

    /// GNU の `find_occurs_in_text`。
    fn find_occurs(&mut self, file: usize, buf: &[u8]) -> Result<(), FindError> {
        let cfg = &self.cfg;
        let text = Text {
            buf,
            word: &cfg.word,
        };
        let end = buf.len();
        let fold = cfg.ignore_case;
        let file_u32 = u32::try_from(file).unwrap_or(u32::MAX);

        let mut line_start = 0usize;
        let mut line_scan = 0usize;
        let mut reference_length = 0usize;
        if cfg.input_reference {
            line_scan = text.skip_non_white(0, end as i64) as usize;
            reference_length = line_scan - line_start;
            line_scan = text.skip_white(line_scan as i64, end as i64) as usize;
        }

        let mut cursor = 0usize;
        while cursor < end {
            let mut context_start = cursor;
            let mut next_context_start = end;
            if let Some(re) = &cfg.context_regex {
                match re.search_forward(&buf[cursor..end], 0, end - cursor) {
                    Err(_) => return Err(FindError::Matcher),
                    Ok(None) => {}
                    Ok(Some((0, _))) => return Err(FindError::ZeroLength),
                    Ok(Some((_, e))) => next_context_start = cursor + e,
                }
            }
            let context_end =
                text.skip_white_backwards(next_context_start as i64, context_start as i64) as usize;

            loop {
                let (word_start, word_end) = match &cfg.word {
                    WordMatcher::Regex(re) => {
                        if cursor > context_end {
                            break;
                        }
                        match re.search_forward(&buf[cursor..context_end], 0, context_end - cursor)
                        {
                            Err(_) => return Err(FindError::Matcher),
                            Ok(None) => break,
                            Ok(Some((s, e))) => (cursor + s, cursor + e),
                        }
                    }
                    WordMatcher::Fastmap(map) => {
                        let hay = &buf[cursor..context_end];
                        let Some(s) = hay.iter().position(|&c| map[usize::from(c)]) else {
                            break;
                        };
                        let e = hay[s..]
                            .iter()
                            .position(|&c| !map[usize::from(c)])
                            .map_or(hay.len(), |n| s + n);
                        (cursor + s, cursor + e)
                    }
                };
                cursor = word_start;
                if word_end == word_start {
                    cursor += 1;
                    continue;
                }
                let size = word_end - word_start;
                cursor = word_end;
                let size_i = size as i64;
                if size_i > self.maximum_word_length {
                    self.maximum_word_length = size_i;
                }

                if cfg.input_reference {
                    while line_scan < word_start {
                        match memchr::memchr(b'\n', &buf[line_scan..word_start]) {
                            None => line_scan = word_start,
                            Some(p) => {
                                self.total_line_count += 1;
                                line_scan += p + 1;
                                line_start = line_scan;
                                line_scan =
                                    text.skip_non_white(line_scan as i64, end as i64) as usize;
                                reference_length = line_scan - line_start;
                            }
                        }
                    }
                    if line_scan > word_start {
                        continue;
                    }
                }

                let key = &buf[word_start..word_end];
                if let Some(t) = &cfg.ignore {
                    if t.contains(key, fold) {
                        continue;
                    }
                }
                if let Some(t) = &cfg.only {
                    if !t.contains(key, fold) {
                        continue;
                    }
                }

                let reference = if cfg.auto_reference {
                    while line_scan < word_start {
                        match memchr::memchr(b'\n', &buf[line_scan..word_start]) {
                            None => line_scan = word_start,
                            Some(p) => {
                                self.total_line_count += 1;
                                line_scan += p + 1;
                                line_start = line_scan;
                                line_scan =
                                    text.skip_non_white(line_scan as i64, end as i64) as usize;
                            }
                        }
                    }
                    self.total_line_count
                } else if cfg.input_reference {
                    let rl = reference_length as i64;
                    if rl > self.reference_max_width {
                        self.reference_max_width = rl;
                    }
                    line_start as i64
                } else {
                    0
                };

                if cfg.input_reference && line_start == context_start {
                    let c = text.skip_non_white(context_start as i64, context_end as i64);
                    context_start = text.skip_white(c, context_end as i64) as usize;
                }

                self.occurs.push(Occurs {
                    start: word_start,
                    size,
                    left: context_start,
                    right: context_end,
                    reference,
                    file: file_u32,
                });
            }
            cursor = next_context_start;
        }
        Ok(())
    }

    /// GNU の `sort_found_occurs`。同じ語は出現の順 (GNU はポインタの比較) にする。
    ///
    /// 出現は (ファイル, 位置) の順に作るので、同じ語の順は元の添字の順になる。
    /// (語の先頭 8 バイト, 長さ (9 以上は 9 とする), 添字) を 1 つの整数にして並べ替え、
    /// 先頭 8 バイトが等しい 9 バイト以上の語の並びだけを、9 バイト目以降で安定に並べ替える。
    fn sort(&self) -> Vec<usize> {
        let texts = &self.texts;
        let fold = self.cfg.ignore_case;
        let occurs = &self.occurs;
        let word = |i: usize| {
            let o = &occurs[i];
            &texts[o.file as usize][o.start..o.start + o.size]
        };
        let order: Vec<usize> = if let Ok(n) = u32::try_from(occurs.len()) {
            let mut keys: Vec<u128> = (0..n)
                .map(|i| {
                    let w = word(i as usize);
                    let len = w.len().min(9) as u128;
                    (u128::from(prefix_key(w, fold)) << 64) | (len << 32) | u128::from(i)
                })
                .collect();
            keys.sort_unstable();
            let mut order: Vec<usize> = keys.iter().map(|&k| (k as u32) as usize).collect();
            // 先頭 8 バイトが等しい 9 バイト以上の語の並び
            let mut i = 0;
            while i < keys.len() {
                let group = keys[i] >> 32;
                let mut j = i + 1;
                while j < keys.len() && keys[j] >> 32 == group {
                    j += 1;
                }
                if group & 0xffff_ffff == 9 && j - i > 1 {
                    order[i..j].sort_by(|&a, &b| compare_words(&word(a)[8..], &word(b)[8..], fold));
                }
                i = j;
            }
            order
        } else {
            let mut order: Vec<usize> = (0..occurs.len()).collect();
            order.sort_by(|&a, &b| compare_words(word(a), word(b), fold));
            order
        };
        order
    }

    /// GNU の `fix_output_parameters`。
    fn fix_output_parameters(&mut self) -> OutputParams {
        let cfg = &self.cfg;
        if cfg.auto_reference {
            let mut max = 0;
            for (i, name) in self.names.iter().enumerate() {
                let mut ordinal = self.file_line_count[i] + 1;
                if i > 0 {
                    ordinal -= self.file_line_count[i - 1];
                }
                let w = decimal_width(ordinal) + name.len() as i64;
                max = max.max(w);
            }
            self.reference_max_width = max.saturating_add(1);
        }
        let mut line_width = cfg.line_width;
        if (cfg.auto_reference || cfg.input_reference) && !cfg.right_reference {
            line_width =
                line_width.saturating_sub(self.reference_max_width.saturating_add(cfg.gap_size));
        }
        line_width = line_width.max(0);
        let half_line_width = line_width / 2;
        let mut before_max_width = half_line_width.saturating_sub(cfg.gap_size);
        let mut keyafter_max_width = half_line_width;
        let truncation_len = cfg.truncation.len() as i64;
        if cfg.gnu_extensions {
            before_max_width = before_max_width
                .saturating_sub(truncation_len.saturating_mul(2))
                .max(0);
            keyafter_max_width =
                keyafter_max_width.saturating_sub(truncation_len.saturating_mul(2));
        } else {
            keyafter_max_width = keyafter_max_width
                .saturating_sub(truncation_len.saturating_mul(2).saturating_add(1));
        }
        let mut edited = [false; 256];
        for (c, e) in edited.iter_mut().enumerate() {
            *e = is_space(c as u8);
        }
        match cfg.format {
            Format::Dumb => {}
            Format::Roff => edited[usize::from(b'"')] = true,
            Format::Tex => {
                for &c in b"$%&#_{}\\" {
                    edited[usize::from(c)] = true;
                }
            }
        }
        OutputParams {
            half_line_width,
            before_max_width,
            keyafter_max_width,
            truncation_len,
            edited,
        }
    }

    /// 並べ替えて出力する (GNU の `sort_found_occurs`・`fix_output_parameters`・
    /// `generate_all_output`)。
    pub fn output(mut self, out: &mut Out) -> Result<(), OutputError> {
        let order = self.sort();
        let params = self.fix_output_parameters();
        let mut reference_buf = Vec::new();
        let mut w = Writer {
            out,
            err: None,
            line: Vec::new(),
            dumb: self.cfg.format == Format::Dumb,
            edited: params.edited,
        };
        for &i in &order {
            let occ = &self.occurs[i];
            let buf = &self.texts[occ.file as usize][..];
            let text = Text {
                buf,
                word: &self.cfg.word,
            };
            let fields = self
                .define_all_fields(&text, occ, &params)
                .map_err(|_| OutputError::Matcher)?;
            // 参照の欄
            let reference: (&[u8], Block) = if self.cfg.auto_reference {
                let mut ordinal = occ.reference + 1;
                if occ.file > 0 {
                    ordinal -= self.file_line_count[occ.file as usize - 1];
                }
                reference_buf.clear();
                reference_buf.extend_from_slice(&self.names[occ.file as usize]);
                reference_buf.push(b':');
                // `Vec` への書き込みは失敗しない
                let _ = write!(reference_buf, "{ordinal}");
                (
                    &reference_buf[..],
                    Block {
                        start: 0,
                        end: reference_buf.len() as i64,
                    },
                )
            } else if self.cfg.input_reference {
                let start = occ.reference;
                let end = text.skip_non_white(start, occ.right as i64);
                (buf, Block { start, end })
            } else {
                (buf, Block::default())
            };
            match self.cfg.format {
                Format::Dumb => self.output_dumb(&mut w, buf, &fields, reference, &params),
                Format::Roff => self.output_roff(&mut w, buf, &fields, reference),
                Format::Tex => {
                    if self.output_tex(&mut w, &text, &fields, reference).is_err() {
                        // GNU はエラーの表示の前に、途中まで書いた行を書き出す
                        w.end_line().map_err(OutputError::Io)?;
                        return Err(OutputError::Matcher);
                    }
                }
            }
            w.end_line().map_err(OutputError::Io)?;
        }
        Ok(())
    }

    /// GNU の `define_all_fields` (参照の欄を除く)。
    fn define_all_fields(
        &self,
        text: &Text<'_>,
        occ: &Occurs,
        p: &OutputParams,
    ) -> Result<Fields, MatcherError> {
        let has_trunc = !self.cfg.truncation.is_empty();
        let gap = self.cfg.gap_size;
        let buffer_end = text.buf.len() as i64;
        let mut f = Fields::default();

        let key_start = occ.start as i64;
        f.keyafter = Block {
            start: key_start,
            end: key_start + occ.size as i64,
        };
        let left_context_start = occ.left as i64;
        let right_context_end = occ.right as i64;

        f.keyafter.end = text.extend_within(
            f.keyafter.end,
            right_context_end,
            key_start.saturating_add(p.keyafter_max_width),
        )?;
        f.keyafter_truncation = has_trunc && f.keyafter.end < right_context_end;
        f.keyafter.end = text.skip_white_backwards(f.keyafter.end, f.keyafter.start);

        let jump = p.half_line_width.saturating_add(self.maximum_word_length);
        let left_field_start = if key_start - left_context_start > jump {
            text.skip_something(key_start - jump, key_start)?
        } else {
            left_context_start
        };

        f.before = Block {
            start: left_field_start,
            end: text.skip_white_backwards(key_start, left_field_start),
        };
        f.before.start = text.advance_within(f.before.start, f.before.end, p.before_max_width)?;
        f.before_truncation =
            has_trunc && text.skip_white_backwards(f.before.start, 0) > left_context_start;
        f.before.start = text.skip_white(f.before.start, buffer_end);

        let tail_max_width = p
            .before_max_width
            .saturating_sub(f.before.len())
            .saturating_sub(gap);
        if tail_max_width > 0 {
            let start = text.skip_white(f.keyafter.end, buffer_end);
            let end = text.extend_within(
                start,
                right_context_end,
                start.saturating_add(tail_max_width) - 1,
            )?;
            if end > start {
                f.keyafter_truncation = false;
                f.tail_truncation = has_trunc && end < right_context_end;
            }
            f.tail = Block {
                start,
                end: text.skip_white_backwards(end, start),
            };
        }

        let head_max_width = p
            .keyafter_max_width
            .saturating_sub(f.keyafter.len())
            .saturating_sub(gap);
        if head_max_width > 0 {
            let end = text.skip_white_backwards(f.before.start, 0);
            let start = text.advance_within(left_field_start, end, head_max_width)?;
            if end > start {
                f.before_truncation = false;
                f.head_truncation = has_trunc && start > left_context_start;
            }
            f.head = Block {
                start: text.skip_white(start, end),
                end,
            };
        }
        Ok(f)
    }

    /// GNU の `output_one_dumb_line`。
    fn output_dumb(
        &self,
        w: &mut Writer<'_>,
        buf: &[u8],
        f: &Fields,
        (rbuf, reference): (&[u8], Block),
        p: &OutputParams,
    ) {
        let cfg = &self.cfg;
        let trunc = &cfg.truncation[..];
        // 幅の計算は、巨大な `-w` `-g` でもあふれないよう `i128` で行う (GNU はあふれうる)
        let tl = |b: bool| if b { i128::from(p.truncation_len) } else { 0 };
        let l = |b: Block| i128::from(b.len());
        let has_ref = cfg.auto_reference || cfg.input_reference;
        let half = i128::from(p.half_line_width);
        let gap = i128::from(cfg.gap_size);
        let ref_width = i128::from(self.reference_max_width);
        if !cfg.right_reference {
            w.field(rbuf, reference);
            if cfg.auto_reference {
                w.push(b':');
                w.spaces(ref_width + gap - l(reference) - 1);
            } else {
                w.spaces(ref_width + gap - l(reference));
            }
        }
        if f.tail.start < f.tail.end {
            w.field(buf, f.tail);
            if f.tail_truncation {
                w.write(trunc);
            }
            w.spaces(
                half - gap
                    - l(f.before)
                    - tl(f.before_truncation)
                    - l(f.tail)
                    - tl(f.tail_truncation),
            );
        } else {
            w.spaces(half - gap - l(f.before) - tl(f.before_truncation));
        }
        if f.before_truncation {
            w.write(trunc);
        }
        w.field(buf, f.before);
        w.spaces(gap);
        w.field(buf, f.keyafter);
        if f.keyafter_truncation {
            w.write(trunc);
        }
        if f.head.start < f.head.end {
            w.spaces(
                half - l(f.keyafter)
                    - tl(f.keyafter_truncation)
                    - l(f.head)
                    - tl(f.head_truncation),
            );
            if f.head_truncation {
                w.write(trunc);
            }
            w.field(buf, f.head);
        } else if has_ref && cfg.right_reference {
            w.spaces(half - l(f.keyafter) - tl(f.keyafter_truncation));
        }
        if has_ref && cfg.right_reference {
            w.spaces(gap);
            w.field(rbuf, reference);
        }
        w.push(b'\n');
    }

    /// GNU の `output_one_roff_line`。
    fn output_roff(
        &self,
        w: &mut Writer<'_>,
        buf: &[u8],
        f: &Fields,
        (rbuf, reference): (&[u8], Block),
    ) {
        let cfg = &self.cfg;
        let trunc = &cfg.truncation[..];
        w.push(b'.');
        w.write(&cfg.macro_name);
        w.write(b" \"");
        w.field(buf, f.tail);
        if f.tail_truncation {
            w.write(trunc);
        }
        w.write(b"\" \"");
        if f.before_truncation {
            w.write(trunc);
        }
        w.field(buf, f.before);
        w.write(b"\" \"");
        w.field(buf, f.keyafter);
        if f.keyafter_truncation {
            w.write(trunc);
        }
        w.write(b"\" \"");
        if f.head_truncation {
            w.write(trunc);
        }
        w.field(buf, f.head);
        w.push(b'"');
        if cfg.auto_reference || cfg.input_reference {
            w.write(b" \"");
            w.field(rbuf, reference);
            w.push(b'"');
        }
        w.push(b'\n');
    }

    /// GNU の `output_one_tex_line`。
    fn output_tex(
        &self,
        w: &mut Writer<'_>,
        text: &Text<'_>,
        f: &Fields,
        (rbuf, reference): (&[u8], Block),
    ) -> Result<(), MatcherError> {
        let cfg = &self.cfg;
        let buf = text.buf;
        w.push(b'\\');
        w.write(&cfg.macro_name);
        w.write(b" {");
        w.field(buf, f.tail);
        w.write(b"}{");
        w.field(buf, f.before);
        w.write(b"}{");
        let key_end = text
            .skip_something(f.keyafter.start, f.keyafter.end)
            .map_err(|_| MatcherError)?;
        w.field(
            buf,
            Block {
                start: f.keyafter.start,
                end: key_end,
            },
        );
        w.write(b"}{");
        w.field(
            buf,
            Block {
                start: key_end,
                end: f.keyafter.end,
            },
        );
        w.write(b"}{");
        w.field(buf, f.head);
        w.push(b'}');
        if cfg.auto_reference || cfg.input_reference {
            w.push(b'{');
            w.field(rbuf, reference);
            w.push(b'}');
        }
        w.push(b'\n');
        Ok(())
    }
}

/// 語を探す処理のエラー。
#[derive(Debug)]
pub enum FindError {
    Matcher,
    ZeroLength,
}

/// 出力のエラー。
#[derive(Debug)]
pub enum OutputError {
    Io(io::Error),
    Matcher,
}

/// 1 行の組み立て (GNU の `print_field`・`print_spaces`)。
struct Writer<'a> {
    out: &'a mut Out,
    /// 行の途中で書き出したときのエラー (行の終わりで返す)。
    err: Option<io::Error>,
    line: Vec<u8>,
    /// 端末向けの形式 (空白を空白 1 つにするだけ)。
    dumb: bool,
    /// 特別な出力をする文字 (GNU の `edited_flag`)。
    edited: [bool; 256],
}

/// これより多い空白は、組み立て中の行を書き出してから直接書く (巨大な `-w` `-g` で
/// 1 行分の空白をまとめて確保しない)。
const LARGE_SPACES: u64 = 64 * 1024;

impl Writer<'_> {
    /// 組み立てた行を書き出す。
    fn end_line(&mut self) -> io::Result<()> {
        if let Some(e) = self.err.take() {
            return Err(e);
        }
        let r = self.out.write(&self.line);
        self.line.clear();
        r
    }

    fn push(&mut self, c: u8) {
        self.line.push(c);
    }

    fn write(&mut self, s: &[u8]) {
        self.line.extend_from_slice(s);
    }

    fn spaces(&mut self, n: impl Into<i128>) {
        let n = n.into();
        if n <= 0 {
            return;
        }
        let n = u64::try_from(n).unwrap_or(u64::MAX);
        if n <= LARGE_SPACES {
            // LARGE_SPACES 以下なので usize に収まる
            self.line.resize(self.line.len() + n as usize, b' ');
            return;
        }
        if self.err.is_some() {
            return;
        }
        let r = self.out.write(&self.line).and_then(|()| self.out.spaces(n));
        self.line.clear();
        if let Err(e) = r {
            self.err = Some(e);
        }
    }

    /// GNU の `print_field`: 空白は 1 つの空白にし、roff・TeX の特別な文字をエスケープする。
    fn field(&mut self, buf: &[u8], b: Block) {
        if b.start >= b.end {
            return;
        }
        let start = usize::try_from(b.start.max(0)).unwrap_or(0).min(buf.len());
        let end = usize::try_from(b.end).unwrap_or(0).min(buf.len());
        if start >= end {
            return;
        }
        let field = &buf[start..end];
        if self.dumb {
            self.line
                .extend(field.iter().map(|&c| if is_space(c) { b' ' } else { c }));
            return;
        }
        let mut run = 0;
        for (i, &c) in field.iter().enumerate() {
            if !self.edited[usize::from(c)] {
                continue;
            }
            self.line.extend_from_slice(&field[run..i]);
            run = i + 1;
            match c {
                b'"' => self.line.extend_from_slice(b"\"\""),
                b'$' | b'%' | b'&' | b'#' | b'_' => self.line.extend_from_slice(&[b'\\', c]),
                b'{' | b'}' => self.line.extend_from_slice(&[b'$', b'\\', c, b'$']),
                b'\\' => self.line.extend_from_slice(b"\\backslash{}"),
                _ => self.line.push(b' '),
            }
        }
        self.line.extend_from_slice(&field[run..]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// テスト用の疑似乱数 (xorshift64)。
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    fn fastmap(f: impl Fn(u8) -> bool) -> WordMatcher {
        let mut map = Box::new([false; 256]);
        for (c, m) in map.iter_mut().enumerate() {
            *m = f(c as u8);
        }
        WordMatcher::Fastmap(map)
    }

    /// 高速経路と 1 語ずつのループの結果が一致する。
    #[test]
    fn fast_skips_match_slow_loops() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let matchers = [
            fastmap(|c| c.is_ascii_alphabetic()),
            fastmap(|c| !matches!(c, b' ' | b'\t' | b'\n')),
            fastmap(|c| !matches!(c, b'a' | b'b' | b'c')),
            fastmap(|c| c != b'.'),
        ];
        let alphabet = b"ab xY.\n\t\0-";
        for _ in 0..3000 {
            let len = rng.below(60) as usize;
            let buf: Vec<u8> = (0..len)
                .map(|_| alphabet[rng.below(alphabet.len() as u64) as usize])
                .collect();
            for word in &matchers {
                let text = Text { buf: &buf, word };
                let n = len as i64;
                let p = rng.below(len as u64 + 1) as i64;
                let limit = p + rng.below((n - p) as u64 + 1) as i64;
                let width = rng.below(n as u64 + 3) as i64;
                assert_eq!(
                    text.advance_within(p, limit, width).unwrap(),
                    text.advance_within_slow(p, limit, width).unwrap(),
                    "advance {buf:?} {p} {limit} {width}"
                );
                let s = rng.below(len as u64 + 1) as i64;
                let limit = rng.below(len as u64 + 1) as i64;
                let max = rng.below(n as u64 + 5) as i64 - 2;
                assert_eq!(
                    text.extend_within(s, limit, max).unwrap(),
                    text.extend_within_slow(s, limit, max).unwrap(),
                    "extend {buf:?} {s} {limit} {max}"
                );
            }
        }
    }

    fn config(ignore_case: bool) -> Config {
        Config {
            gnu_extensions: true,
            auto_reference: false,
            input_reference: false,
            right_reference: false,
            ignore_case,
            line_width: 72,
            gap_size: 3,
            truncation: b"/".to_vec(),
            macro_name: b"xx".to_vec(),
            format: Format::Dumb,
            context_regex: None,
            word: fastmap(|c| c.is_ascii_alphabetic()),
            ignore: None,
            only: None,
        }
    }

    /// 並べ替えが、`compare_words` と出現の順による安定な並べ替えと一致する。
    #[test]
    fn sort_matches_stable_compare_words() {
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        let pieces: [&[u8]; 9] = [
            b"a",
            b"A",
            b"b",
            b"\0",
            b"abcdefgh",
            b"ABCDEFGH",
            b"abcdefghi",
            b"z",
            b"\xe9",
        ];
        for fold in [false, true] {
            for _ in 0..200 {
                let mut ptx = Ptx::new(config(fold));
                for file in 0..3u32 {
                    let mut text = Vec::new();
                    for _ in 0..rng.below(40) {
                        let start = text.len();
                        for _ in 0..=rng.below(4) {
                            text.extend_from_slice(pieces[rng.below(pieces.len() as u64) as usize]);
                        }
                        ptx.occurs.push(Occurs {
                            start,
                            size: text.len() - start,
                            left: start,
                            right: text.len(),
                            reference: 0,
                            file,
                        });
                        text.push(b' ');
                    }
                    ptx.texts.push(text);
                }
                let word = |o: &Occurs| &ptx.texts[o.file as usize][o.start..o.start + o.size];
                let mut expected: Vec<usize> = (0..ptx.occurs.len()).collect();
                expected.sort_by(|&a, &b| {
                    compare_words(word(&ptx.occurs[a]), word(&ptx.occurs[b]), fold)
                });
                assert_eq!(ptx.sort(), expected);
            }
        }
    }
}
