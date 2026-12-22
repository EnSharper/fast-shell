//! 行数・単語数・文字数・バイト数・最大表示幅のカウント処理。
//!
//! 指定されたカウントの組み合わせに応じて、最も軽い処理を選ぶ。
//!
//! | 指定 | 処理 |
//! |---|---|
//! | `-c` (と C ロケールの `-m`) のみ | 通常ファイルならサイズを `stat` から取得 (読み込まない) |
//! | `-l` と `-c` | ベクトル化した改行カウント ([`fsh_common::bytes::count_byte`]) |
//! | `-w` (C ロケール) | 64 バイトの塊ごとのビットマスクによる単語の開始のカウント ([`crate::classify`]) + 改行カウント |
//! | それ以外 | 1 文字ずつ処理する汎用の状態機械 (UTF-8 ロケールではデコードも行う) |
//!
//! 単語・表示幅の規則は GNU coreutils 9.x の `wc` に合わせている。
//!
//! - 単語は「印字可能な文字」の並びで、空白類 (` `, `\t`, `\n`, `\v`, `\f`, `\r`。
//!   UTF-8 ロケールでは Unicode の空白とノーブレークスペースも) で区切られる。
//! - 印字できない文字 (制御文字、不正なバイト列等) は単語を区切りも開始もしない。
//! - 最大表示幅はタブを 8 桁単位で進め、`\r` と `\f` で行頭に戻る。

use std::fs::File;
use std::io::{self, Seek, SeekFrom};

use fsh_common::bytes::{count_byte, count_if, prefetch_ahead};
use fsh_common::mapread::{for_each_chunk, Mapping};
use fsh_common::safeio::safe_read;
use unicode_width::UnicodeWidthChar;

use crate::classify::{classify, count_word_starts, popcnt_available, word_starts, CHUNK};

/// 1 つの入力のカウント結果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub lines: u64,
    pub words: u64,
    pub chars: u64,
    pub bytes: u64,
    pub max_line_length: u64,
}

impl Counts {
    /// 合計に加算する (最大表示幅は最大値をとる)。
    pub fn add(&mut self, other: &Counts) {
        self.lines += other.lines;
        self.words += other.words;
        self.chars += other.chars;
        self.bytes += other.bytes;
        self.max_line_length = self.max_line_length.max(other.max_line_length);
    }
}

/// どのカウントが必要か、および文字の解釈方法。
#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub lines: bool,
    pub words: bool,
    pub chars: bool,
    pub bytes: bool,
    pub max_line_length: bool,
    /// UTF-8 ロケールなら真 (偽なら 1 バイト = 1 文字の C ロケールとして扱う)。
    pub utf8: bool,
    /// `POSIXLY_CORRECT` が設定されていれば真 (ノーブレークスペースを区切りとしない)。
    pub posixly_correct: bool,
}

/// `file` の現在位置から終端までを読み、カウントする。
///
/// 読み込みエラーが起きた場合も、それまでのカウントとエラーを返す (GNU と同様に
/// 呼び出し側はエラーを表示したうえでカウントも出力する)。
pub fn count(file: &mut File, cfg: &Config, buf: &mut [u8]) -> (Counts, Option<io::Error>) {
    let mut counts = Counts::default();
    let needs_decode = cfg.words || cfg.max_line_length || (cfg.chars && cfg.utf8);
    let result = if !needs_decode {
        if !cfg.lines {
            count_bytes_only(file, buf, &mut counts)
        } else {
            count_lines(file, buf, &mut counts)
        }
    } else if cfg.max_line_length {
        count_general(file, buf, &mut counts, cfg)
    } else if !cfg.utf8 {
        count_words_c(file, buf, &mut counts, cfg.lines)
    } else {
        count_utf8(file, buf, &mut counts, cfg)
    };
    if !cfg.utf8 {
        counts.chars = counts.bytes;
    }
    (counts, result.err())
}

/// バイト数のみ。通常ファイルならサイズから求め、読み込みを省略する。
fn count_bytes_only(file: &mut File, buf: &mut [u8], counts: &mut Counts) -> io::Result<()> {
    if let Some(skipped) = skip_by_size(file) {
        counts.bytes = skipped.bytes;
        if skipped.done {
            return Ok(());
        }
    }
    loop {
        let n = safe_read(file, buf)?;
        if n == 0 {
            return Ok(());
        }
        counts.bytes += n as u64;
    }
}

struct Skipped {
    /// サイズから求めたバイト数 (読み飛ばした分)。
    bytes: u64,
    /// 真なら終端まで確定している。偽なら残りを読む必要がある。
    done: bool,
}

/// 通常ファイルについて、`stat` のサイズを使って終端 (付近) まで読み飛ばす。
///
/// GNU と同様、サイズがページサイズの倍数のときは `/proc` 等のサイズが正しくない
/// ファイルの可能性があるため、末尾付近だけは実際に読む。
fn skip_by_size(file: &mut File) -> Option<Skipped> {
    const PAGE_SIZE: u64 = 4096;
    let meta = fsh_common::regular_file_metadata(file).ok()??;
    let size = meta.len();
    let pos = file.stream_position().ok()?;
    if size % PAGE_SIZE != 0 {
        let bytes = size.saturating_sub(pos);
        if bytes == 0 {
            return None;
        }
        file.seek(SeekFrom::Start(size)).ok()?;
        return Some(Skipped { bytes, done: true });
    }
    #[cfg(unix)]
    let blksize = {
        use std::os::unix::fs::MetadataExt;
        meta.blksize().max(1)
    };
    #[cfg(not(unix))]
    let blksize = PAGE_SIZE;
    let hi_pos = size - size % (blksize + 1);
    if pos < hi_pos {
        file.seek(SeekFrom::Start(hi_pos)).ok()?;
        return Some(Skipped {
            bytes: hi_pos - pos,
            done: false,
        });
    }
    None
}

/// 行数 (とバイト数)。
fn count_lines(file: &mut File, buf: &mut [u8], counts: &mut Counts) -> io::Result<()> {
    let (bytes, result) = for_each_chunk(
        file,
        buf,
        Mapping::Allowed,
        &mut counts.lines,
        |lines, data, _| {
            *lines += count_byte(data, b'\n');
            data.len()
        },
    );
    counts.bytes = bytes;
    result
}

/// C ロケールでの文字の分類 (単語の判定用)。
const SEP: u8 = 0;
const WORD: u8 = 1;
const NEUTRAL: u8 = 2;

/// C ロケールのバイト → 単語判定の分類表。
static C_WORD_CLASS: [u8; 256] = {
    let mut t = [NEUTRAL; 256];
    let mut b = 0x21;
    while b < 0x7f {
        t[b] = WORD;
        b += 1;
    }
    t[b' ' as usize] = SEP;
    t[b'\t' as usize] = SEP;
    t[b'\n' as usize] = SEP;
    t[0x0b] = SEP;
    t[0x0c] = SEP;
    t[b'\r' as usize] = SEP;
    t
};

/// C ロケールの単語数 (と行数・バイト数)。
///
/// 単語数は 64 バイトの塊ごとに分類のビットマスクを作って数え ([`crate::classify`])、
/// 行数は別に [`count_byte`] で数える。
fn count_words_c(
    file: &mut File,
    buf: &mut [u8],
    counts: &mut Counts,
    lines: bool,
) -> io::Result<()> {
    if lines {
        count_words_c_impl::<true>(file, buf, counts)
    } else {
        count_words_c_impl::<false>(file, buf, counts)
    }
}

fn count_words_c_impl<const LINES: bool>(
    file: &mut File,
    buf: &mut [u8],
    counts: &mut Counts,
) -> io::Result<()> {
    #[derive(Clone, Default)]
    struct State {
        lines: u64,
        words: u64,
        in_word: u64,
        /// 処理したバイト数。
        seen: u64,
    }
    let mut s = State::default();
    let (bytes, result) = for_each_chunk(file, buf, Mapping::Allowed, &mut s, |s, data, _| {
        let popcnt = popcnt_available(s.seen);
        s.seen += data.len() as u64;
        s.words += count_word_starts(data, &mut s.in_word, popcnt);
        if LINES {
            s.lines += count_byte(data, b'\n');
        }
        data.len()
    });
    counts.lines = s.lines;
    counts.words = s.words;
    counts.bytes = bytes;
    result
}

/// 汎用の状態機械 (1 文字ずつ処理する)。
#[derive(Clone)]
struct Scanner {
    counts: Counts,
    in_word: bool,
    line_pos: u64,
    utf8: bool,
    posixly_correct: bool,
    want_width: bool,
}

/// ASCII (C ロケールでは全バイト) の分類。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ascii {
    Newline,
    /// `\r`, `\f`: 行頭に戻る区切り。
    Return,
    Tab,
    Space,
    /// `\v`: 幅を持たない区切り。
    VTab,
    Print,
    /// 印字できない文字 (単語に影響しない)。
    Other,
}

static ASCII_CLASS: [Ascii; 256] = {
    let mut t = [Ascii::Other; 256];
    let mut b = 0x21;
    while b < 0x7f {
        t[b] = Ascii::Print;
        b += 1;
    }
    t[b'\n' as usize] = Ascii::Newline;
    t[b'\r' as usize] = Ascii::Return;
    t[0x0c] = Ascii::Return;
    t[b'\t' as usize] = Ascii::Tab;
    t[b' ' as usize] = Ascii::Space;
    t[0x0b] = Ascii::VTab;
    t
};

impl Scanner {
    #[inline]
    fn end_line(&mut self) {
        self.counts.max_line_length = self.counts.max_line_length.max(self.line_pos);
        self.line_pos = 0;
    }

    #[inline]
    fn separator(&mut self) {
        self.in_word = false;
    }

    #[inline]
    fn word_char(&mut self) {
        self.counts.words += u64::from(!self.in_word);
        self.in_word = true;
    }

    #[inline]
    fn ascii(&mut self, b: u8) {
        match ASCII_CLASS[usize::from(b)] {
            Ascii::Newline => {
                self.counts.lines += 1;
                self.end_line();
                self.separator();
            }
            Ascii::Return => {
                self.end_line();
                self.separator();
            }
            Ascii::Tab => {
                self.line_pos += 8 - self.line_pos % 8;
                self.separator();
            }
            Ascii::Space => {
                self.line_pos += 1;
                self.separator();
            }
            Ascii::VTab => self.separator(),
            Ascii::Print => {
                self.line_pos += 1;
                self.word_char();
            }
            Ascii::Other => {}
        }
    }

    /// UTF-8 ロケールでの非 ASCII 文字 (コードポイント) の処理。
    fn wide(&mut self, cp: u32) {
        self.counts.chars += 1;
        match classify_wide(cp, self.posixly_correct) {
            Wide::NonPrintable => {}
            Wide::Space => {
                self.line_pos += self.width(cp);
                self.separator();
            }
            Wide::Print => {
                self.line_pos += self.width(cp);
                self.word_char();
            }
        }
    }

    fn width(&self, cp: u32) -> u64 {
        if !self.want_width {
            return 0;
        }
        char::from_u32(cp)
            .and_then(UnicodeWidthChar::width)
            .unwrap_or(0) as u64
    }

    /// `data` を処理し、処理したバイト数を返す。
    ///
    /// UTF-8 ロケールで末尾が文字の途中で切れている場合、`eof` でなければその部分を
    /// 残す (次の読み込み分と合わせて再度渡す)。
    fn scan(&mut self, data: &[u8], eof: bool) -> usize {
        if !self.utf8 {
            for &b in data {
                self.ascii(b);
            }
            return data.len();
        }
        let mut i = 0;
        while i < data.len() {
            let b = data[i];
            if b < 0x80 {
                self.counts.chars += 1;
                self.ascii(b);
                i += 1;
                continue;
            }
            match decode_utf8(&data[i..], eof) {
                Decoded::Char(cp, len) => {
                    self.wide(cp);
                    i += len;
                }
                // 不正なバイトは文字として数えず、単語にも影響させない (GNU と同じ)
                Decoded::Invalid => i += 1,
                Decoded::Incomplete => return i,
            }
        }
        i
    }
}

/// 汎用の状態機械で数える (`-L` を含む場合)。
fn count_general(
    file: &mut File,
    buf: &mut [u8],
    counts: &mut Counts,
    cfg: &Config,
) -> io::Result<()> {
    let mut s = Scanner {
        counts: Counts::default(),
        in_word: false,
        line_pos: 0,
        utf8: cfg.utf8,
        posixly_correct: cfg.posixly_correct,
        want_width: cfg.max_line_length,
    };
    // 1 文字ずつの処理が律速なので、写像しても速くならない
    let (bytes, result) = for_each_chunk(file, buf, Mapping::Never, &mut s, Scanner::scan);
    s.end_line();
    *counts = s.counts;
    counts.bytes = bytes;
    result
}

/// UTF-8 ロケールで `-L` を含まない場合 (単語数・文字数)。
///
/// - 単語数: ASCII が続く部分は 64 バイトの塊ごとにビットマスクで一括処理し
///   ([`crate::classify`])、非 ASCII の文字だけデコードする。
/// - 文字数のみ: チャンクが (標準の) UTF-8 として正しければ、継続バイト以外の
///   バイト数をベクトル化して数える。不正なバイト列を含むチャンクは 1 文字ずつ処理する。
fn count_utf8(
    file: &mut File,
    buf: &mut [u8],
    counts: &mut Counts,
    cfg: &Config,
) -> io::Result<()> {
    let mut w = Utf8WordScanner {
        words: 0,
        chars: 0,
        in_word: 0,
        posixly_correct: cfg.posixly_correct,
        lines: 0,
        seen: 0,
    };
    // 文字数だけの場合は `str` として検証するので、内容が変わりうる写像は使わない (速さも変わらない)
    let mapping = if cfg.words {
        Mapping::Allowed
    } else {
        Mapping::Never
    };
    let (bytes, result) = for_each_chunk(file, buf, mapping, &mut w, |w, data, eof| {
        // 重い処理を先に行い、写像したデータをメモリーから読む待ち時間を計算と重ねる
        let used = if cfg.words {
            let popcnt = popcnt_available(w.seen);
            w.scan(data, eof, popcnt)
        } else {
            w.scan_chars(data, eof)
        };
        w.seen += data.len() as u64;
        if cfg.lines {
            // 次の塊に繰り越す分 (途中で切れた文字) は改行を含まないので、二重には数えない
            w.lines += count_byte(data, b'\n');
        }
        used
    });
    counts.lines = w.lines;
    counts.words = w.words;
    counts.chars = w.chars;
    counts.bytes = bytes;
    result
}

/// 正しい UTF-8 の文字数 (継続バイト 0x80..=0xBF 以外のバイト数)。
fn count_char_starts(valid: &[u8]) -> u64 {
    count_if(valid, |b| (b as i8) >= -64)
}

/// UTF-8 ロケールの単語数・文字数を数える状態機械 (`-L` 無し用)。
#[derive(Clone)]
struct Utf8WordScanner {
    words: u64,
    chars: u64,
    /// 単語の中なら 1。
    in_word: u64,
    posixly_correct: bool,
    lines: u64,
    /// 渡されたバイト数 (popcnt 命令を使うかの判断用。繰り越した分は重複して数える)。
    seen: u64,
}

impl Utf8WordScanner {
    /// 文字数だけを数える ([`Self::scan`] と同じ規則)。処理したバイト数を返す。
    fn scan_chars(&mut self, data: &[u8], eof: bool) -> usize {
        match std::str::from_utf8(data) {
            Ok(_) => {
                self.chars += count_char_starts(data);
                data.len()
            }
            // 末尾で文字が切れているだけなら、正しい部分を一括処理して残りを繰り越す
            Err(e) if e.error_len().is_none() && !eof => {
                let valid = &data[..e.valid_up_to()];
                self.chars += count_char_starts(valid);
                valid.len()
            }
            Err(_) => {
                let popcnt = popcnt_available(self.seen);
                self.scan(data, eof, popcnt)
            }
        }
    }

    /// [`Scanner::scan`] と同じ規則で `data` を処理し、処理したバイト数を返す。
    ///
    /// `popcnt` が真なら popcnt 命令を使う版を使う ([`popcnt_available`] で確かめた値を渡す)。
    fn scan(&mut self, data: &[u8], eof: bool, popcnt: bool) -> usize {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if popcnt {
            // SAFETY: `popcnt` が真なのは、popcnt_available が cpuid で popcnt 命令が使えることを
            // 確かめた場合だけ。
            return unsafe { self.scan_popcnt(data, eof) };
        }
        let _ = popcnt;
        self.scan_impl(data, eof)
    }

    /// [`Self::scan`] の popcnt 命令を使う版。
    ///
    /// # Safety
    ///
    /// popcnt 命令が使える CPU でだけ呼べる。
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    #[target_feature(enable = "popcnt")]
    unsafe fn scan_popcnt(&mut self, data: &[u8], eof: bool) -> usize {
        self.scan_impl(data, eof)
    }

    #[inline(always)]
    fn scan_impl(&mut self, data: &[u8], eof: bool) -> usize {
        let mut in_word = self.in_word;
        let mut words = 0u64;
        let mut chars = 0u64;
        let mut i = 0;
        while i < data.len() {
            let b = data[i];
            if b < 0x80 {
                // ASCII が ASCII_RUN バイト以上続くときは、64 バイトをまとめて分類し、最初の
                // 非 ASCII のバイトの手前までを一括処理する (短い ASCII の並びと非 ASCII の文字が
                // 交互に続く場合は、64 バイトの分類よりも 1 バイトずつ処理するほうが速い)
                let block = data
                    .get(i..i + CHUNK)
                    .filter(|block| starts_with_ascii_run(block));
                if let Some(block) = block {
                    prefetch_ahead(block);
                    let mut m = classify(block.try_into().expect("長さは CHUNK"));
                    if m.high == 0 {
                        // 次の位置を分類の結果に依存させない (依存させると、次の塊の読み込みが
                        // この塊の分類を待つことになり、ループが遅くなる)
                        words += u64::from(word_starts(&m, &mut in_word));
                        chars += CHUNK as u64;
                        i += CHUNK;
                        continue;
                    }
                    // 非 ASCII 以降のバイトを中立として扱うと、末尾の状態は ASCII の部分の
                    // 末尾の状態になる
                    let ascii = m.high.trailing_zeros();
                    let prefix = (1u64 << ascii) - 1;
                    m.word &= prefix;
                    m.sep &= prefix;
                    words += u64::from(word_starts(&m, &mut in_word));
                    chars += u64::from(ascii);
                    i += ascii as usize;
                    continue;
                }
                let class = u64::from(C_WORD_CLASS[usize::from(b)]);
                let next = if class == u64::from(NEUTRAL) {
                    in_word
                } else {
                    class
                };
                words += u64::from(next > in_word);
                in_word = next;
                chars += 1;
                i += 1;
                continue;
            }
            match decode_utf8(&data[i..], eof) {
                Decoded::Char(cp, len) => {
                    chars += 1;
                    match classify_wide(cp, self.posixly_correct) {
                        Wide::Space => in_word = 0,
                        Wide::Print => {
                            words += u64::from(in_word == 0);
                            in_word = 1;
                        }
                        Wide::NonPrintable => {}
                    }
                    i += len;
                }
                Decoded::Invalid => i += 1,
                Decoded::Incomplete => break,
            }
        }
        self.in_word = in_word;
        self.words += words;
        self.chars += chars;
        i
    }
}

/// [`Utf8WordScanner`] が 64 バイトの塊をまとめて処理する条件の、先頭に続く ASCII のバイト数。
///
/// 計測で決めた (`'ab日'` の繰り返しのように短い ASCII と非 ASCII が交互に続く入力では、
/// 2 バイトでは変更前の 1.6 倍遅くなり、16 バイトより 8 バイトのほうがわずかに速かった)。
const ASCII_RUN: usize = 8;

/// `block` の先頭 [`ASCII_RUN`] バイトがすべて ASCII なら真 (`block` はそれ以上の長さ)。
#[inline(always)]
fn starts_with_ascii_run(block: &[u8]) -> bool {
    let head: [u8; ASCII_RUN] = block[..ASCII_RUN].try_into().expect("長さは ASCII_RUN");
    u64::from_ne_bytes(head) & 0x8080_8080_8080_8080 == 0
}

/// UTF-8 ロケールでの非 ASCII 文字の分類。
#[derive(Debug, PartialEq, Eq)]
enum Wide {
    /// 印字可能な空白 (単語の区切り)。
    Space,
    /// 印字可能な文字 (単語を構成する)。
    Print,
    /// 印字できない文字 (単語に影響しない)。
    NonPrintable,
}

/// glibc の `iswprint` / `iswspace` と GNU wc の `iswnbspace` に合わせた分類。
///
/// 未割り当てのコードポイントは、glibc では印字不可だがここでは印字可能として扱う
/// (Unicode の全割り当て表を持たないための既知の差異)。
fn classify_wide(cp: u32, posixly_correct: bool) -> Wide {
    match cp {
        // C1 制御文字、行/段落区切り、範囲外
        0x80..=0x9f | 0x2028 | 0x2029 | 0x11_0000.. => Wide::NonPrintable,
        // 非文字 (noncharacter)
        0xfdd0..=0xfdef => Wide::NonPrintable,
        _ if cp & 0xfffe == 0xfffe => Wide::NonPrintable,
        // iswspace が真になる印字可能な空白
        0x1680 | 0x2000..=0x2006 | 0x2008..=0x200a | 0x205f | 0x3000 => Wide::Space,
        // ノーブレークスペース (POSIXLY_CORRECT が無ければ区切りとして扱う)
        0xa0 | 0x2007 | 0x202f | 0x2060 if !posixly_correct => Wide::Space,
        _ => Wide::Print,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Decoded {
    /// コードポイントとバイト長。
    Char(u32, usize),
    /// 先頭バイトが不正 (1 バイト読み飛ばす)。
    Invalid,
    /// データ末尾で文字が切れている (続きが必要)。
    Incomplete,
}

/// glibc の UTF-8 デコーダと同じ規則で 1 文字を取り出す (`data[0] >= 0x80`)。
///
/// glibc は 5・6 バイトの旧形式や U+10FFFF を超える値も 1 文字として受け付ける
/// (ただし冗長な表現とサロゲートは不正)。文字数を GNU と一致させるために合わせている。
fn decode_utf8(data: &[u8], eof: bool) -> Decoded {
    let lead = data[0];
    let (extra, min, init) = match lead {
        0xc2..=0xdf => (1, 0x80, u32::from(lead & 0x1f)),
        0xe0..=0xef => (2, 0x800, u32::from(lead & 0x0f)),
        0xf0..=0xf7 => (3, 0x1_0000, u32::from(lead & 0x07)),
        0xf8..=0xfb => (4, 0x20_0000, u32::from(lead & 0x03)),
        0xfc..=0xfd => (5, 0x400_0000, u32::from(lead & 0x01)),
        _ => return Decoded::Invalid,
    };
    let mut cp = init;
    for k in 1..=extra {
        match data.get(k) {
            Some(&b) if b & 0xc0 == 0x80 => cp = (cp << 6) | u32::from(b & 0x3f),
            Some(_) => return Decoded::Invalid,
            None if eof => return Decoded::Invalid,
            None => return Decoded::Incomplete,
        }
    }
    if cp < min || (0xd800..=0xdfff).contains(&cp) {
        return Decoded::Invalid;
    }
    Decoded::Char(cp, extra + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan_all(data: &[u8], utf8: bool) -> Counts {
        let mut s = Scanner {
            counts: Counts::default(),
            in_word: false,
            line_pos: 0,
            utf8,
            posixly_correct: false,
            want_width: true,
        };
        let used = s.scan(data, true);
        assert_eq!(used, data.len());
        s.end_line();
        s.counts
    }

    #[test]
    fn decode_rules() {
        assert_eq!(decode_utf8("é".as_bytes(), true), Decoded::Char(0xe9, 2));
        assert_eq!(decode_utf8("日".as_bytes(), true), Decoded::Char(0x65e5, 3));
        assert_eq!(
            decode_utf8("😀".as_bytes(), true),
            Decoded::Char(0x1f600, 4)
        );
        // 不正: 単独の継続バイト、冗長表現、サロゲート、0xfe
        assert_eq!(decode_utf8(b"\x80", true), Decoded::Invalid);
        assert_eq!(decode_utf8(b"\xc0\x80", true), Decoded::Invalid);
        assert_eq!(decode_utf8(b"\xe0\x80\x80", true), Decoded::Invalid);
        assert_eq!(decode_utf8(b"\xed\xa0\x80", true), Decoded::Invalid);
        assert_eq!(decode_utf8(b"\xfe", true), Decoded::Invalid);
        assert_eq!(decode_utf8(b"\xe6x", true), Decoded::Invalid);
        // glibc は U+10FFFF 超や 5/6 バイト形式も受け付ける
        assert_eq!(
            decode_utf8(b"\xf4\x90\x80\x80", true),
            Decoded::Char(0x11_0000, 4)
        );
        assert_eq!(
            decode_utf8(b"\xf8\x88\x80\x80\x80", true),
            Decoded::Char(0x20_0000, 5)
        );
        // 途中で切れている
        assert_eq!(decode_utf8(b"\xe6\x97", false), Decoded::Incomplete);
        assert_eq!(decode_utf8(b"\xe6\x97", true), Decoded::Invalid);
    }

    #[test]
    fn c_locale_words() {
        assert_eq!(scan_all(b"hello world\n", false).words, 2);
        // 制御文字は単語を区切らない
        assert_eq!(scan_all(b"a\x01b", false).words, 1);
        assert_eq!(scan_all(b"\x01\x02", false).words, 0);
        // C ロケールでは 0x80 以上は印字不可
        assert_eq!(scan_all("日本".as_bytes(), false).words, 0);
        assert_eq!(scan_all(b"a\xffb", false).words, 1);
    }

    #[test]
    fn utf8_words_and_chars() {
        let c = scan_all("日本 語\n".as_bytes(), true);
        assert_eq!((c.words, c.chars, c.lines), (2, 5, 1));
        // ノーブレークスペースと全角スペースは区切り
        assert_eq!(scan_all("a\u{a0}b".as_bytes(), true).words, 2);
        assert_eq!(scan_all("a\u{3000}b".as_bytes(), true).words, 2);
        // C1 制御文字・U+2028 は区切らない
        assert_eq!(scan_all("a\u{85}b".as_bytes(), true).words, 1);
        assert_eq!(scan_all("a\u{2028}b".as_bytes(), true).words, 1);
        // 不正なバイトは文字として数えない
        let c = scan_all(b"a\xffb", true);
        assert_eq!((c.words, c.chars), (1, 2));
    }

    #[test]
    fn max_line_length() {
        assert_eq!(scan_all(b"a\tb", false).max_line_length, 9);
        assert_eq!(scan_all(b"abc\rd", false).max_line_length, 3);
        assert_eq!(scan_all(b"abc\x0cd", false).max_line_length, 3);
        assert_eq!(scan_all(b"a\x0bb", false).max_line_length, 2);
        assert_eq!(scan_all(b"ab\nabcd\n", false).max_line_length, 4);
        assert_eq!(scan_all("日本".as_bytes(), true).max_line_length, 4);
        assert_eq!(scan_all("e\u{301}".as_bytes(), true).max_line_length, 1);
        assert_eq!(scan_all("\u{3000}".as_bytes(), true).max_line_length, 2);
    }

    #[test]
    fn posixly_correct_nbsp() {
        assert_eq!(classify_wide(0xa0, false), Wide::Space);
        assert_eq!(classify_wide(0xa0, true), Wide::Print);
        assert_eq!(classify_wide(0x2000, true), Wide::Space);
    }

    #[test]
    fn utf8_split_across_chunks() {
        let mut s = Scanner {
            counts: Counts::default(),
            in_word: false,
            line_pos: 0,
            utf8: true,
            posixly_correct: false,
            want_width: true,
        };
        let data = "x日".as_bytes();
        // "日" の途中で切る
        assert_eq!(s.scan(&data[..2], false), 1);
        assert_eq!(s.scan(&data[1..], true), 3);
        assert_eq!((s.counts.chars, s.counts.words), (2, 1));
    }
}
