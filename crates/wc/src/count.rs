//! 行数・単語数・文字数・バイト数・最大表示幅のカウント処理。
//!
//! 指定されたカウントの組み合わせに応じて、最も軽い処理を選ぶ。
//!
//! | 指定 | 処理 |
//! |---|---|
//! | `-c` (と C ロケールの `-m`) のみ | 通常ファイルならサイズを `stat` から取得 (読み込まない) |
//! | `-l` と `-c` | ベクトル化した改行カウント ([`fsh_common::bytes::count_byte`]) |
//! | `-w` (C ロケール) | 64 バイトの塊ごとのビットマスクによる単語の開始のカウント ([`crate::classify`]) + 改行カウント |
//! | `-w`・`-m` (UTF-8 ロケール) | 64 バイトの塊ごとの検証とビットマスク (AVX2。[`crate::utf8block`])。使えなければ、ASCII が続く部分は塊ごと、非 ASCII は 1 文字ずつ |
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
use fsh_common::mbchar::{self, Decoded};
use fsh_common::pipegrow::InputPipe;
use fsh_common::safeio::safe_read;
use fsh_common::scan::mask64;
use unicode_width::UnicodeWidthChar;

use crate::classify::{classify, count_word_starts, popcnt_available, word_starts, Masks, CHUNK};
#[cfg(target_arch = "x86_64")]
use crate::utf8block::{scan_block, Utf8Block};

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
/// 読み込みエラーが起きた場合も、それまでのカウント (行数だけか行数とバイト数なら 0) とエラーを
/// 返す (GNU と同様に呼び出し側はエラーを表示したうえでカウントも出力する)。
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
    let mut input = InputPipe::new(file);
    loop {
        let n = safe_read(&mut input, buf)?;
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
    if result.is_err() {
        // GNU の `wc_lines` は、エラーのときに途中までの数を返さない (`-w` などでは途中までを数える)
        *counts = Counts::default();
    }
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
    fn scan(&mut self, data: &[u8], eof: bool, popcnt: bool) -> usize {
        let mut i = 0;
        if !self.utf8 {
            while let Some(block) = data[i..].first_chunk::<CHUNK>() {
                i += self.ascii_run(block, popcnt);
            }
            for &b in &data[i..] {
                self.ascii(b);
            }
            return data.len();
        }
        while i < data.len() {
            let b = data[i];
            if b < 0x80 {
                let block = data[i..].first_chunk::<CHUNK>();
                if let Some(block) = block.filter(|block| starts_with_ascii_run(*block)) {
                    i += self.ascii_run(block, popcnt);
                    continue;
                }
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

    /// `block` の先頭から、まとめて処理できる部分 ([`Self::ascii_block`]) を処理して長さを返す。C ロケールでは
    /// 塊の全体、UTF-8 ロケールでは非 ASCII のバイトの手前まで。
    ///
    /// 非 ASCII の文字を 1 文字ずつ処理するループに展開すると、そのループが遅くなるので展開しない。
    #[inline(never)]
    fn ascii_run(&mut self, block: &[u8; CHUNK], popcnt: bool) -> usize {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if popcnt {
            // SAFETY: `popcnt` が真なのは、popcnt_available が cpuid で popcnt 命令が使えることを
            // 確かめた場合だけ。
            return unsafe { self.ascii_run_popcnt(block) };
        }
        let _ = popcnt;
        self.ascii_run_impl(block)
    }

    /// [`Self::ascii_run`] の popcnt 命令を使う版。
    ///
    /// # Safety
    ///
    /// popcnt 命令が使える CPU でだけ呼べる。
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    #[target_feature(enable = "popcnt")]
    unsafe fn ascii_run_popcnt(&mut self, block: &[u8; CHUNK]) -> usize {
        self.ascii_run_impl(block)
    }

    #[inline(always)]
    fn ascii_run_impl(&mut self, block: &[u8; CHUNK]) -> usize {
        let m = classify(block);
        let len = if self.utf8 {
            let len = m.high.trailing_zeros();
            self.counts.chars += u64::from(len);
            len as usize
        } else {
            CHUNK
        };
        if len > 0 {
            self.ascii_block(block, m, len);
        }
        len
    }

    /// 塊の先頭の `len` (1 以上) バイトを、[`Self::ascii`] で 1 バイトずつ処理したのと同じように処理する。
    /// `m` は塊の分類。
    ///
    /// 桁が進むのは、表示できる ASCII と空白で 1 桁ずつ (C ロケールの 0x80 以上のバイトと、その他の制御文字は
    /// 進まない) なので、改行などの間は該当するバイトの数だけ桁を進めればよい。
    #[inline(always)]
    fn ascii_block(&mut self, block: &[u8; CHUNK], mut m: Masks, len: usize) {
        // 後ろのバイトを中立として扱うと、末尾の状態は処理する部分の末尾の状態になる
        let prefix = !0 >> (CHUNK - len);
        m.word &= prefix;
        m.sep &= prefix;
        let mut in_word = u64::from(self.in_word);
        self.counts.words += u64::from(word_starts(&m, &mut in_word));
        self.in_word = in_word != 0;

        let newlines = mask64(block, *b"\n") & prefix;
        self.counts.lines += u64::from(newlines.count_ones());
        // 改行の直後の改行 (空行) では、桁は 0 のまま変わらない
        let mut stops = newlines & !(newlines << 1) | mask64(block, *b"\t\r\x0c") & prefix;
        let mut columns = m.word | (mask64(block, *b" ") & prefix);
        // 桁を進めない文字が無ければ (普通のテキスト)、数えずに位置の差で求める
        let solid = columns | stops == prefix;
        let mut from = 0;
        while stops != 0 {
            let at = stops.trailing_zeros();
            let before = (1u64 << at) - 1;
            self.line_pos += u64::from(if solid {
                at - from
            } else {
                (columns & before).count_ones()
            });
            columns &= !before;
            if block[at as usize] == b'\t' {
                self.line_pos += 8 - self.line_pos % 8;
            } else {
                self.end_line();
            }
            from = at + 1;
            stops &= stops - 1;
        }
        self.line_pos += u64::from(if solid {
            len as u32 - from
        } else {
            columns.count_ones()
        });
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
    // 計算が律速なので、写像しても速くならない
    let mut seen = 0;
    let (bytes, result) = for_each_chunk(file, buf, Mapping::Never, &mut s, |s, data, eof| {
        let popcnt = popcnt_available(seen);
        seen += data.len() as u64;
        s.scan(data, eof, popcnt)
    });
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
        used: 0,
    };
    // 文字数だけの場合は `str` として検証するので、内容が変わりうる写像は使わない (速さも変わらない)
    let mapping = if cfg.words {
        Mapping::Allowed
    } else {
        Mapping::Never
    };
    let (bytes, result) = for_each_chunk(file, buf, mapping, &mut w, |w, data, eof| {
        // 重い処理を先に行い、写像したデータをメモリーから読む待ち時間を計算と重ねる
        let used = if w.avx2_available(data.len()) {
            // SAFETY: avx2_available が真なので、AVX2 と popcnt 命令が使える。
            unsafe { w.scan_blocks(data, eof, cfg.words) }
        } else if cfg.words {
            let popcnt = popcnt_available(w.seen);
            w.scan(data, eof, popcnt)
        } else {
            w.scan_chars(data, eof)
        };
        w.used += used as u64;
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
    /// 処理したバイト数 (繰り越した分は含まない)。
    used: u64,
}

/// AVX2 が使えるかを調べる、入力の塊の大きさ (バイト数)。
///
/// CPU の機能の判定は `cpuid` を何度も実行し、VM では 1 回 5〜10 µs かかるため、短い入力では調べない。
#[cfg(target_arch = "x86_64")]
const AVX2_THRESHOLD: usize = 64 << 10;

/// まとめて処理できない塊があったときに、続けて [`Utf8WordScanner::scan_until`] で調べる長さの
/// 上限 (バイト数)。
#[cfg(target_arch = "x86_64")]
const MAX_FALLBACK: usize = 32 * CHUNK;

impl Utf8WordScanner {
    /// 次の `len` バイトを [`Self::scan_blocks`] で処理するかを返す。
    ///
    /// これまでに非 ASCII があった場合だけ使う (ASCII だけなら [`Self::scan`] で十分に速い)。
    /// 非 ASCII の文字も不正なバイトも、文字数を処理したバイト数より少なくする。
    fn avx2_available(&self, len: usize) -> bool {
        #[cfg(target_arch = "x86_64")]
        return len >= AVX2_THRESHOLD
            && self.chars != self.used
            && std::arch::is_x86_feature_detected!("avx2")
            && std::arch::is_x86_feature_detected!("popcnt");
        #[cfg(not(target_arch = "x86_64"))]
        {
            let _ = (len, self.used);
            false
        }
    }

    /// [`Self::scan`] と同じ結果を、AVX2 で 64 バイトずつまとめて求める ([`crate::utf8block`])。
    /// `words` が偽なら文字数だけを数える。
    ///
    /// # Safety
    ///
    /// AVX2 と popcnt 命令が使える CPU でだけ呼べる ([`Self::avx2_available`] が真なら使える)。
    #[cfg(target_arch = "x86_64")]
    unsafe fn scan_blocks(&mut self, data: &[u8], eof: bool, words: bool) -> usize {
        let mut done = 0;
        let mut fallback = CHUNK;
        loop {
            // SAFETY: AVX2 と popcnt 命令が使えることは呼び出し側が保証する。
            let used = unsafe {
                if words {
                    self.scan_valid_blocks::<true>(&data[done..])
                } else {
                    self.scan_valid_blocks::<false>(&data[done..])
                }
            };
            done += used;
            if data.len() - done < CHUNK {
                return done + self.scan(&data[done..], eof, true);
            }
            // 次の塊は正しい UTF-8 でないので、そこから先を従来の処理で調べる。不正なバイトが多い
            // 入力で、試して諦める時間が積み重ならないように、続けて諦めるたびに長さを倍にする。
            // データをその長さで切って渡すと、ASCII をまとめて分類する 64 バイトが残らず、
            // 1 バイトずつの処理になって遅いので、終わりの位置だけを指定する。
            // ここでは 64 バイト以上残っているので、必ず 1 バイト以上進む
            if used > 0 {
                fallback = CHUNK;
            }
            done += self.scan_until(&data[done..], fallback, eof, true);
            fallback = MAX_FALLBACK.min(fallback * 2);
        }
    }

    /// # Safety
    ///
    /// [`Self::avx2_available`] が真を返さないので、呼ばれない。
    #[cfg(not(target_arch = "x86_64"))]
    unsafe fn scan_blocks(&mut self, _data: &[u8], _eof: bool, _words: bool) -> usize {
        unreachable!("avx2_available が真を返さない")
    }

    /// `data` の先頭から、正しい UTF-8 の塊が続く間だけ処理し、処理したバイト数を返す。
    /// 残りが [`CHUNK`] バイト以上なら、次の塊は正しい UTF-8 ではない。
    ///
    /// # Safety
    ///
    /// AVX2 と popcnt 命令が使える CPU でだけ呼べる。
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,popcnt")]
    unsafe fn scan_valid_blocks<const WORDS: bool>(&mut self, data: &[u8]) -> usize {
        let mut in_word = self.in_word;
        let mut words = 0u64;
        let mut chars = 0u64;
        let mut done = 0;
        while let Some(chunk) = data.get(done..done + CHUNK) {
            prefetch_ahead(chunk);
            let chunk: &[u8; CHUNK] = chunk.try_into().expect("長さは CHUNK");
            // SAFETY: AVX2 が使えることは呼び出し側が保証する。
            let Some(mut block) = (unsafe { scan_block::<WORDS>(chunk) }) else {
                break;
            };
            chars += u64::from(block.starts.count_ones());
            if WORDS {
                self.classify_special(&mut block, chunk);
                words += u64::from(word_starts(&block.masks, &mut in_word));
            }
            done += block.len;
        }
        self.in_word = in_word;
        self.words += words;
        self.chars += chars;
        done
    }

    /// 空白か印字できない文字かもしれない文字 (`block.check`) を調べ、分類を直す。
    ///
    /// `chunk` は写像したファイルの場合があり、`block` を作った後で内容が変わりうる
    /// ([`for_each_chunk`] を参照)。文字の先頭が見つからない場合や、読み直した並びが正しい UTF-8 で
    /// ない場合は、その文字を直さずに続ける (書き換えの途中を読んだときの数え方は決まっていない)。
    #[cfg(target_arch = "x86_64")]
    #[inline(always)]
    fn classify_special(&self, block: &mut Utf8Block, chunk: &[u8; CHUNK]) {
        let mut check = block.check;
        while check != 0 {
            let at = check.trailing_zeros();
            check &= check - 1;
            // `at` は 2 バイト目以降なので、その前で最も近い先頭のバイトがこの文字の先頭
            let Some(start) = (block.starts & ((1 << at) - 1)).checked_ilog2() else {
                continue;
            };
            let Decoded::Char(cp, len) = decode_utf8(&chunk[start as usize..], true) else {
                continue;
            };
            // `start` は 62 以下、`len` は 6 以下なので、シフトの量は 64 未満
            let bits = ((1u64 << len) - 1) << start;
            match classify_wide(cp, self.posixly_correct) {
                Wide::Print => {}
                Wide::Space => {
                    block.masks.word &= !bits;
                    block.masks.sep |= bits;
                }
                Wide::NonPrintable => block.masks.word &= !bits,
            }
        }
    }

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
        self.scan_until(data, data.len(), eof, popcnt)
    }

    /// [`Self::scan`] と同じ処理を、`limit` バイト以上を処理したところで終える。
    ///
    /// `limit` の手前から始まる文字や塊は `limit` を越えて処理するので、戻り値は `limit` より
    /// 大きいことがある (`data` の長さは越えない)。
    fn scan_until(&mut self, data: &[u8], limit: usize, eof: bool, popcnt: bool) -> usize {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if popcnt {
            // SAFETY: `popcnt` が真なのは、popcnt_available が cpuid で popcnt 命令が使えることを
            // 確かめた場合だけ。
            return unsafe { self.scan_popcnt(data, limit, eof) };
        }
        let _ = popcnt;
        self.scan_impl(data, limit, eof)
    }

    /// [`Self::scan_until`] の popcnt 命令を使う版。
    ///
    /// # Safety
    ///
    /// popcnt 命令が使える CPU でだけ呼べる。
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    #[target_feature(enable = "popcnt")]
    unsafe fn scan_popcnt(&mut self, data: &[u8], limit: usize, eof: bool) -> usize {
        self.scan_impl(data, limit, eof)
    }

    /// [`Self::scan`] の本体。
    #[inline(always)]
    fn scan_impl(&mut self, data: &[u8], limit: usize, eof: bool) -> usize {
        let limit = limit.min(data.len());
        let mut in_word = self.in_word;
        let mut words = 0u64;
        let mut chars = 0u64;
        let mut i = 0;
        while i < limit {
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
                    // `ascii` は 8 (ASCII_RUN) 以上。ただし写像したファイルが途中で書き換えられると
                    // 0 のこともあるので、必ず進むようにする
                    i += ascii.max(1) as usize;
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

/// 1 文字を取り出す ([`mbchar::decode`])。入力の終わり (`eof`) で途切れた並びは不正とする
/// (そうでなければ、続きを読んでから渡し直す)。
#[inline]
fn decode_utf8(data: &[u8], eof: bool) -> Decoded {
    match mbchar::decode(data) {
        Decoded::Incomplete if eof => Decoded::Invalid,
        d => d,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scanner(utf8: bool) -> Scanner {
        Scanner {
            counts: Counts::default(),
            in_word: false,
            line_pos: 0,
            utf8,
            posixly_correct: false,
            want_width: true,
        }
    }

    fn scan_all(data: &[u8], utf8: bool) -> Counts {
        let mut s = scanner(utf8);
        let used = s.scan(data, true, false);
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

    /// 塊にまとめない処理 (1 文字ずつ)。
    fn scan_plain(data: &[u8], utf8: bool) -> Counts {
        let mut s = scanner(utf8);
        let mut i = 0;
        while i < data.len() {
            if data[i] < 0x80 || !utf8 {
                s.counts.chars += u64::from(utf8);
                s.ascii(data[i]);
                i += 1;
                continue;
            }
            match decode_utf8(&data[i..], true) {
                Decoded::Char(cp, len) => {
                    s.wide(cp);
                    i += len;
                }
                Decoded::Invalid => i += 1,
                Decoded::Incomplete => unreachable!("入力の終わりなので待たない"),
            }
        }
        s.end_line();
        s.counts
    }

    #[track_caller]
    fn assert_same_as_plain(data: &[u8]) {
        for utf8 in [false, true] {
            let want = scan_plain(data, utf8);
            for popcnt in [false, popcnt_available(u64::MAX)] {
                // 読み込みの境目で分かれても同じ
                for cut in [data.len(), data.len() / 2, 65.min(data.len())] {
                    let mut s = scanner(utf8);
                    let used = s.scan(&data[..cut], false, popcnt);
                    s.scan(&data[used..], true, popcnt);
                    s.end_line();
                    assert_eq!(s.counts, want, "{data:?} utf8={utf8} cut={cut}");
                }
            }
        }
    }

    #[test]
    fn ascii_blocks_match_bytewise() {
        // 64 バイトの塊の前後の位置に、特別な扱いの文字・不正な UTF-8 を 1 つか 2 つ置く
        let specials: [&[u8]; 14] = [
            b"\n",
            b"\t",
            b"\r",
            b"\x0c",
            b"\x0b",
            b" ",
            b"\0",
            b"\x01",
            b"\x7f",
            b"\xff",
            b"\xe6\x97",
            "日".as_bytes(),
            "\u{a0}".as_bytes(),
            "e\u{301}".as_bytes(),
        ];
        let positions = [0, 1, 7, 8, 9, 55, 56, 62, 63, 64, 65, 71, 72, 127, 128, 129];
        for len in [63, 64, 65, 128, 200] {
            for fill in *b"x \n\t\x01\x80" {
                for &at in positions.iter().filter(|&&at| at <= len) {
                    for a in specials {
                        for b in specials {
                            let mut data = vec![fill; len];
                            data.splice(at..at, [a, b"y", b].concat());
                            assert_same_as_plain(&data);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn random_text_matches_bytewise() {
        let pieces = [
            "a",
            "word",
            " ",
            "  ",
            "\n",
            "\t",
            "\r",
            "\x0c",
            "\0",
            "\x1b",
            "日本語",
            "é",
            "longer-ascii-text",
            "\u{3000}",
        ];
        let mut state = 1u32;
        let mut next = |n: usize| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) as usize % n
        };
        for _ in 0..2000 {
            let mut data = Vec::new();
            let kinds = 1 + next(pieces.len());
            for _ in 0..next(80) {
                data.extend_from_slice(pieces[next(kinds)].as_bytes());
                if next(200) == 0 {
                    data.push(0x80 + next(128) as u8);
                }
            }
            assert_same_as_plain(&data);
        }
    }

    #[test]
    fn posixly_correct_nbsp() {
        assert_eq!(classify_wide(0xa0, false), Wide::Space);
        assert_eq!(classify_wide(0xa0, true), Wide::Print);
        assert_eq!(classify_wide(0x2000, true), Wide::Space);
    }

    #[test]
    fn utf8_split_across_chunks() {
        let mut s = scanner(true);
        let data = "x日".as_bytes();
        // "日" の途中で切る
        assert_eq!(s.scan(&data[..2], false, false), 1);
        assert_eq!(s.scan(&data[1..], true, false), 3);
        assert_eq!((s.counts.chars, s.counts.words), (2, 1));
    }

    /// 塊ごとの処理と 1 文字ずつの処理を比べるテスト (AVX2 が使える環境だけ)。
    #[cfg(target_arch = "x86_64")]
    mod blocks {
        use super::*;

        fn scanner(posixly_correct: bool) -> Utf8WordScanner {
            Utf8WordScanner {
                words: 0,
                chars: 0,
                in_word: 0,
                posixly_correct,
                lines: 0,
                seen: 0,
                used: 0,
            }
        }

        /// AVX2 と popcnt 命令が使えるか。使えなければテストを省くことを表示する。
        ///
        /// 環境変数 `FSH_REQUIRE_AVX2` が `1` なら、省かずに失敗させる (CI の x86_64 のジョブで設定する)。
        #[expect(
            clippy::disallowed_macros,
            reason = "テストを省いたことの表示なので、書き込みの失敗は問題にならない"
        )]
        fn supported() -> bool {
            let ok = std::arch::is_x86_feature_detected!("avx2")
                && std::arch::is_x86_feature_detected!("popcnt");
            if !ok {
                assert!(
                    std::env::var_os("FSH_REQUIRE_AVX2").is_none_or(|x| x != "1"),
                    "FSH_REQUIRE_AVX2=1 だが、AVX2 か popcnt 命令が使えない"
                );
                eprintln!("AVX2 か popcnt 命令が使えないため、このテストを省く");
            }
            ok
        }

        /// `data` を `cuts` で区切って渡し、1 文字ずつ数えた結果と比べる。
        fn check(data: &[u8], cuts: &[usize], posixly_correct: bool) {
            let mut expected = scanner(posixly_correct);
            assert_eq!(expected.scan_impl(data, data.len(), true), data.len());
            for words in [true, false] {
                let mut s = scanner(posixly_correct);
                let mut done = 0;
                for &cut in cuts.iter().chain([&data.len()]) {
                    // SAFETY: 呼び出し元のテストが supported で確かめている。
                    done += unsafe { s.scan_blocks(&data[done..cut], cut == data.len(), words) };
                }
                assert_eq!(done, data.len());
                assert_eq!(s.chars, expected.chars, "{cuts:?} {data:x?}");
                if words {
                    assert_eq!(
                        (s.words, s.in_word),
                        (expected.words, expected.in_word),
                        "{cuts:?} {data:x?}"
                    );
                }
            }
        }

        /// すべての文字の分類 (前後の単語とのつながりを含む)。
        #[test]
        fn every_character() {
            if !supported() {
                return;
            }
            for posixly_correct in [false, true] {
                for first in (0..0x11_0000).step_by(0x400) {
                    let mut data = String::new();
                    for (i, c) in (first..first + 0x400)
                        .filter_map(char::from_u32)
                        .enumerate()
                    {
                        data.push(c);
                        data.push_str(["", "a", " ", "a "][i % 4]);
                    }
                    check(data.as_bytes(), &[], posixly_correct);
                }
            }
        }

        /// すべての 2 バイトの組に、いろいろなバイトを続けた並び (正しいものも不正なものも)。
        #[test]
        fn every_pair() {
            if !supported() {
                return;
            }
            for a in 0x80..=0xff_u8 {
                let mut data = Vec::new();
                for b in 0..=0xff_u8 {
                    for tail in [&b""[..], b"\x80", b"\xbf\xbf", b"\x80\x80\x80\x80"] {
                        data.clear();
                        data.extend_from_slice("日本 a".as_bytes());
                        data.extend_from_slice(&[a, b]);
                        data.extend_from_slice(tail);
                        data.resize(2 * CHUNK, b'x');
                        check(&data, &[], false);
                    }
                }
            }
        }

        const PIECES: [&[u8]; 34] = [
            b"a",
            b" ",
            b"\n",
            b"\x01",
            b"\x7f",
            b"word",
            "é".as_bytes(),
            "日".as_bytes(),
            "語。".as_bytes(),
            "\u{3000}".as_bytes(),
            "😀".as_bytes(),
            "\u{10ffff}".as_bytes(),
            "\u{1fffe}".as_bytes(),
            "\u{a0}".as_bytes(),
            "\u{85}".as_bytes(),
            "\u{1680}".as_bytes(),
            "\u{2007}".as_bytes(),
            "\u{2028}".as_bytes(),
            "\u{202f}".as_bytes(),
            "\u{205f}".as_bytes(),
            "\u{2060}".as_bytes(),
            "’".as_bytes(),
            "\u{fdd0}".as_bytes(),
            "\u{ffff}".as_bytes(),
            "\u{fffd}".as_bytes(),
            // 途中で切れた文字・単独の継続バイト・冗長・サロゲート
            b"\xe3\x81",
            b"\xf0\x9f\x98",
            b"\x80",
            b"\xc0\xaf",
            b"\xe0\x9f\xbf",
            b"\xed\xa0\x80",
            b"\xf0\x8f\xbf\xbf",
            // glibc は受け付ける U+10FFFF を超える並び
            b"\xf4\x90\x80\x80",
            b"\xf8\x88\x80\x80\x80",
        ];

        /// 塊の境界のどの位置に文字や不正なバイトが来ても、読み込みがどこで切れても同じ結果になる。
        #[test]
        fn pieces_at_every_offset() {
            if !supported() {
                return;
            }
            for piece in PIECES {
                for next in [&b"x"[..], "日".as_bytes(), b" ", b"\x80"] {
                    for at in 0..=CHUNK {
                        let mut data = vec![b'b'; at];
                        data.extend_from_slice(piece);
                        data.extend_from_slice(next);
                        data.extend_from_slice("本".repeat(30).as_bytes());
                        check(&data, &[], false);
                        check(&data, &[at + 1, at + 1 + CHUNK], false);
                    }
                }
            }
        }

        /// 不正なバイトがまばらにある、ほとんど ASCII の入力 (従来の処理に渡す範囲の終わりの位置)。
        #[test]
        fn sparse_invalid_bytes() {
            if !supported() {
                return;
            }
            for gap in 1..200 {
                for (bad, tail) in [
                    (&b"\xe9"[..], &b""[..]),
                    (b"\xff", b"\xe3\x81"),
                    (b"\xe9 ", b"\xe9"),
                ] {
                    let mut data = Vec::new();
                    while data.len() < 700 {
                        data.extend((0..gap).map(|i| if i % 7 == 3 { b' ' } else { b'w' }));
                        data.extend_from_slice(bad);
                    }
                    data.extend_from_slice(tail);
                    check(&data, &[], false);
                    check(&data, &[gap, 2 * CHUNK + gap], false);
                }
            }
        }

        /// 検証した後で `chunk` の内容が変わっても (写像したファイルの書き換え)、パニックしない。
        #[test]
        fn chunk_changed_after_validation() {
            if !supported() {
                return;
            }
            let repeat = |piece: &str, shift: usize| -> [u8; CHUNK] {
                let bytes = [&b"x".repeat(shift)[..], piece.repeat(CHUNK).as_bytes()].concat();
                bytes[..CHUNK].try_into().unwrap()
            };
            let mut chunks = vec![
                [0; CHUNK],
                [b'a'; CHUNK],
                [0x80; CHUNK],
                [0xe3; CHUNK],
                [0xfd; CHUNK],
            ];
            for piece in [
                "\u{3000}",
                "\u{a0}",
                "\u{2028}",
                "\u{1fffe}",
                "’",
                "日",
                "é",
            ] {
                chunks.extend((0..4).map(|shift| repeat(piece, shift)));
            }
            let s = scanner(false);
            let mut checked = 0;
            for before in &chunks {
                // SAFETY: AVX2 が使えることを確かめている。
                let Some(block) = (unsafe { scan_block::<true>(before) }) else {
                    continue;
                };
                checked += block.check.count_ones();
                for after in &chunks {
                    // `starts` と `check` も別々に読むので、`starts` だけが変わった後の内容のこともある
                    // SAFETY: AVX2 が使えることを確かめている。
                    let starts = unsafe { scan_block::<true>(after) }.map_or(0, |b| b.starts);
                    for starts in [block.starts, starts, 0, 1, 1 << 63, u64::MAX] {
                        for check in [block.check, u64::MAX] {
                            let mut block = Utf8Block {
                                len: block.len,
                                starts,
                                masks: block.masks,
                                check,
                            };
                            s.classify_special(&mut block, after);
                            let mut in_word = 0;
                            word_starts(&block.masks, &mut in_word);
                            assert!(in_word <= 1);
                        }
                    }
                }
            }
            assert!(checked > 0);
        }

        #[test]
        fn random_pieces() {
            if !supported() {
                return;
            }
            let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
            let mut below = |n: usize| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed % n as u64) as usize
            };
            for round in 0..1500 {
                // 使う部品の種類を絞ると、同じ並びが続いたり正しい塊ばかりになったりする
                let kinds = 1 + below(6);
                let pool: Vec<&[u8]> = (0..kinds)
                    .map(|_| PIECES[below(if round % 2 == 0 { 25 } else { PIECES.len() })])
                    .collect();
                let mut data = Vec::new();
                for _ in 0..below(400) {
                    data.extend_from_slice(pool[below(kinds)]);
                }
                let cut = below(data.len() + 1);
                check(&data, &[cut], round % 3 == 0);
            }
        }
    }
}
