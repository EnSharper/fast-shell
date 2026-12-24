//! 行番号・行末表示・制御文字の可視化などを行う整形処理 (`-n -b -s -E -T -v`)。
//!
//! GNU coreutils 9.4 の `cat()` と同じ状態 (`newlines` と `pending_cr`) を持ち、
//! 複数のファイルにまたがっても状態を引き継ぐ。GNU は 1 バイトずつ処理するが、
//! ここでは「特別な処理が要るバイト」(改行、`-T` のタブ、`-v` の制御文字等) を
//! まとめて探し、その間の部分はそのままコピーする。

use crate::mask::Class;

/// 整形の設定。
#[derive(Clone, Copy, Debug, Default)]
pub struct Config {
    pub number: bool,
    pub number_nonblank: bool,
    pub squeeze_blank: bool,
    pub show_ends: bool,
    pub show_nonprinting: bool,
    pub show_tabs: bool,
}

/// 短い区間を固定長でコピーするときの長さ。出力バッファにはこの分の余裕を持たせる。
const COPY_SLACK: usize = 64;

/// [`Formatter::process`] で一度に処理する入力の大きさ。
const PART_SIZE: usize = 16 * 1024;

/// 64 バイトのブロックのうち、これ以上が変換対象なら全バイトを変換表で処理する。
const DENSE_THRESHOLD: u32 = 16;

/// 入力 1 バイトあたりの出力の最大長。
/// 改行: 行番号 (`LineNumber::LEN`) + `^M$` + 改行、それ以外: `M-^X` の 4 バイト。
const MAX_EXPANSION: usize = LineNumber::LEN + 4;

/// 整形器。入力を順に [`Formatter::process`] に渡し、[`Formatter::output`] を書き出す。
pub struct Formatter {
    cfg: Config,
    scan: Class,
    /// 連続した改行の状態 (GNU の `newlines`)。
    /// -1: 行の途中、0: 行頭、1: 空行の後、2: 2 行以上の空行の後。
    newlines: i32,
    /// `-E` (`-v` 無し) で、入力の区切りの直前が CR だった。
    /// 次が改行なら `^M` として、それ以外なら CR のまま出力する。
    pending_cr: bool,
    line_num: LineNumber,
    /// 出力バッファ。`pos` までが出力済みのデータ。
    /// 1 回の `process` で書く最大量をあらかじめ確保し、書き込みごとの伸長を避ける。
    buf: Vec<u8>,
    pos: usize,
    /// バイトごとの表示。各 4 バイトのうち先頭の `vis_len` バイトを使う。
    /// 改行の欄は行番号や空行の状態に関わらない場合 (`process_with` の `PLAIN`) だけ使う。
    vis: [[u8; 4]; 256],
    vis_len: [u8; 256],
}

impl Formatter {
    pub fn new(cfg: Config) -> Self {
        let scan = if cfg.show_nonprinting {
            Class::NonPrintable
        } else if cfg.show_tabs {
            Class::NewlineTab
        } else {
            Class::Newline
        };
        let (mut vis, mut vis_len) = ([[0; 4]; 256], [0; 256]);
        for b in 0..=u8::MAX {
            (vis[usize::from(b)], vis_len[usize::from(b)]) = visible(b, cfg);
        }
        Formatter {
            cfg,
            scan,
            newlines: 0,
            pending_cr: false,
            line_num: LineNumber::new(),
            buf: Vec::new(),
            pos: 0,
            vis,
            vis_len,
        }
    }

    /// 整形済みで、まだ書き出していない出力。
    pub fn output(&self) -> &[u8] {
        &self.buf[..self.pos]
    }

    /// 書き出し済みの出力を捨てる。
    pub fn clear_output(&mut self) {
        self.pos = 0;
    }

    /// すべての入力の終わりに呼ぶ。保留中の CR を出力する。
    pub fn finish(&mut self) {
        if self.pending_cr {
            self.reserve(1);
            self.put_byte(b'\r');
            self.pending_cr = false;
        }
    }

    fn reserve(&mut self, extra: usize) {
        let need = self.pos + extra;
        if self.buf.len() < need {
            // 伸長の回数を抑えるため、少なくとも倍に広げる
            self.buf.resize(need.max(self.buf.len() * 2), 0);
        }
    }

    #[inline(always)]
    fn put(&mut self, s: &[u8]) {
        self.buf[self.pos..self.pos + s.len()].copy_from_slice(s);
        self.pos += s.len();
    }

    #[inline(always)]
    fn put_byte(&mut self, b: u8) {
        self.buf[self.pos] = b;
        self.pos += 1;
    }

    #[inline(always)]
    fn put_line_number(&mut self) {
        self.line_num.increment();
        let n = self.line_num.as_bytes();
        self.buf[self.pos..self.pos + n.len()].copy_from_slice(n);
        self.pos += n.len();
    }

    /// 入力の一部を整形して出力に追加する。
    pub fn process(&mut self, chunk: &[u8]) {
        // 最悪の場合の出力量を確保してから処理する。一度に確保する量を抑えるため
        // 小分けにする (区切りをまたぐ状態は通常の入力の区切りと同じく引き継がれる)。
        for part in chunk.chunks(PART_SIZE) {
            self.reserve(part.len() * MAX_EXPANSION + COPY_SLACK);
            // 種類ごとに特殊化したループにする
            let plain = !self.cfg.number && !self.cfg.squeeze_blank;
            match (self.scan, plain) {
                (Class::Newline, false) => self.process_with::<false>(part, Class::Newline),
                (Class::Newline, true) => self.process_with::<true>(part, Class::Newline),
                (Class::NewlineTab, false) => self.process_with::<false>(part, Class::NewlineTab),
                (Class::NewlineTab, true) => self.process_with::<true>(part, Class::NewlineTab),
                (Class::NonPrintable, false) => {
                    self.process_with::<false>(part, Class::NonPrintable);
                }
                (Class::NonPrintable, true) => {
                    self.process_with::<true>(part, Class::NonPrintable);
                }
            }
        }
    }

    /// `class` は特別な処理が要るバイトの種類 (改行は必ず含む)。`PLAIN` は、行番号
    /// (`-n`・`-b`) も空行の圧縮 (`-s`) も無く、行頭や空行の状態が要らない場合に真にする。
    ///
    /// 64 バイトごとに特別なバイトの位置をビットマスクにし (SIMD)、
    /// 立っているビットだけを順に処理する。その間の部分はまとめてコピーする。
    #[inline(always)]
    fn process_with<const PLAIN: bool>(&mut self, chunk: &[u8], class: Class) {
        let n = chunk.len();
        // 次に処理するバイトの位置 (これより前は出力済み)
        let mut cur = 0;
        let mut base = 0;
        while base < n {
            let block_end = (base + 64).min(n);
            let block = &chunk[base..block_end];
            let mut mask = class.mask(block);
            // 空行が続くところの、全体が改行のブロック (行番号を付けない場合)。
            // `cur < base` なら、前のブロックに空行の後の未出力の中身がある
            if !PLAIN
                && mask == u64::MAX
                && cur == base
                && self.newlines == 2
                && (self.cfg.squeeze_blank || !self.cfg.number || self.cfg.number_nonblank)
                && block.iter().all(|&b| b == b'\n')
            {
                if !self.cfg.squeeze_blank {
                    if self.cfg.show_ends {
                        self.put_block(block);
                    } else {
                        self.put(block);
                    }
                }
                cur = block_end;
                base = block_end;
                continue;
            }
            // 特別なバイトが多いブロック (バイナリや短い行) は、ビットを 1 つずつ処理せず
            // 全バイトを変換表で出力する
            if mask.count_ones() >= DENSE_THRESHOLD
                && self.is_tabular::<PLAIN>(chunk, base, block, class)
            {
                if cur < base {
                    self.put_content::<PLAIN>(chunk, cur, base);
                }
                self.start_content::<PLAIN>();
                self.put_block(block);
                cur = block_end;
                base = block_end;
                continue;
            }
            while mask != 0 {
                let p = base + mask.trailing_zeros() as usize;
                mask &= mask - 1;
                if cur < p {
                    self.put_content::<PLAIN>(chunk, cur, p);
                }
                let b = chunk[p];
                if b == b'\n' && !(PLAIN && class == Class::NonPrintable) {
                    self.put_newline::<PLAIN>(chunk, p);
                } else {
                    self.start_content::<PLAIN>();
                    self.put_visible(b);
                }
                cur = p + 1;
            }
            base = block_end;
        }
        if cur < n {
            self.put_content::<PLAIN>(chunk, cur, n);
        }
        // -E で区切りの直前の CR は、次が改行かどうか分かるまで保留する
        // (CR はそのままコピーされているので、出力の最後の 1 バイトを取り消す)
        if self.cfg.show_ends && self.scan != Class::NonPrintable && chunk.last() == Some(&b'\r') {
            self.pos -= 1;
            self.pending_cr = true;
        }
    }

    /// `chunk[base..]` の先頭の `block` の全バイトを変換表だけで出力できるか。
    ///
    /// 改行は `PLAIN` のときだけ表で出力できる。`-E` (`-v` 無し) では、改行の直前の CR が
    /// `^M` になるので、CR があれば (直前のバイトも含む) 使わない。
    #[inline(always)]
    fn is_tabular<const PLAIN: bool>(
        &self,
        chunk: &[u8],
        base: usize,
        block: &[u8],
        class: Class,
    ) -> bool {
        if !PLAIN {
            return class == Class::NonPrintable && !block.contains(&b'\n');
        }
        class == Class::NonPrintable
            || !self.cfg.show_ends
            || !(self.pending_cr || base > 0 && chunk[base - 1] == b'\r' || block.contains(&b'\r'))
    }

    /// 64 バイト以下の `block` の全バイトを変換表で出力する。
    #[inline(always)]
    fn put_block(&mut self, block: &[u8]) {
        // 出力の位置をローカル変数で進める (バイトごとにメモリへ書き戻さない)
        let out = &mut self.buf[self.pos..self.pos + 4 * 64];
        let mut len = 0;
        for &b in block {
            out[len..len + 4].copy_from_slice(&self.vis[usize::from(b)]);
            len += usize::from(self.vis_len[usize::from(b)]);
        }
        self.pos += len;
    }

    /// 行の中身 (改行以外) を出力する前の処理。行頭なら行番号を出力する。
    #[inline(always)]
    fn start_content<const PLAIN: bool>(&mut self) {
        if self.pending_cr {
            self.put_byte(b'\r');
            self.pending_cr = false;
        }
        if !PLAIN && self.newlines >= 0 {
            if self.cfg.number {
                self.put_line_number();
            }
            self.newlines = -1;
        }
    }

    /// 特別な処理が要らない `chunk[start..end]` (空でない) をそのまま出力する。
    #[inline(always)]
    fn put_content<const PLAIN: bool>(&mut self, chunk: &[u8], start: usize, end: usize) {
        self.start_content::<PLAIN>();
        let len = end - start;
        if len <= COPY_SLACK && start + COPY_SLACK <= chunk.len() {
            // 短い区間は固定長でコピーする (可変長の memcpy より速い)。
            // 余分に書いた部分は後続の出力で上書きされる。
            self.buf[self.pos..self.pos + COPY_SLACK]
                .copy_from_slice(&chunk[start..start + COPY_SLACK]);
            self.pos += len;
        } else {
            self.put(&chunk[start..end]);
        }
    }

    /// `chunk[i]` の改行を処理する。
    #[inline(always)]
    fn put_newline<const PLAIN: bool>(&mut self, chunk: &[u8], i: usize) {
        let cfg = self.cfg;
        if !PLAIN {
            self.newlines += 1;
        }
        if !PLAIN && self.newlines > 0 {
            // 空行
            if self.newlines >= 2 {
                self.newlines = 2;
                if cfg.squeeze_blank {
                    return;
                }
            }
            if cfg.number && !cfg.number_nonblank {
                self.put_line_number();
            }
        }
        if cfg.show_ends {
            // 改行の直前の CR は ^M と表示する (GNU 9.0 以降。-v では CR は常に ^M)
            if self.pending_cr {
                self.put(b"^M");
                self.pending_cr = false;
            } else if self.scan != Class::NonPrintable && i > 0 && chunk[i - 1] == b'\r' {
                // 直前にそのままコピーした CR を置き換える
                self.pos -= 1;
                self.put(b"^M");
            }
            self.put_byte(b'$');
        }
        self.put_byte(b'\n');
    }

    /// 1 バイトを変換表に従って出力する (固定長の 4 バイトを書き、表示の長さだけ進める)。
    #[inline(always)]
    fn put_visible(&mut self, b: u8) {
        self.buf[self.pos..self.pos + 4].copy_from_slice(&self.vis[usize::from(b)]);
        self.pos += usize::from(self.vis_len[usize::from(b)]);
    }
}

/// バイト `b` の表示 (4 バイトに詰めたものと長さ)。
///
/// 改行は `-E` なら `$` を付ける (直前の CR や行番号は考えない)。
/// `-v` なら `^X`, `M-X`, `M-^X`, `^?` の表記にする (タブは `-T` のときだけ `^I`)。
/// `-v` 無しならタブ (`-T`) 以外はそのまま。
fn visible(b: u8, cfg: Config) -> ([u8; 4], u8) {
    if b == b'\n' {
        return if cfg.show_ends {
            (*b"$\n\0\0", 2)
        } else {
            (*b"\n\0\0\0", 1)
        };
    }
    if b == b'\t' {
        return if cfg.show_tabs {
            (*b"^I\0\0", 2)
        } else {
            ([b'\t', 0, 0, 0], 1)
        };
    }
    if !cfg.show_nonprinting {
        return ([b, 0, 0, 0], 1);
    }
    let mut out = [0u8; 4];
    let mut len = 0;
    let mut c = b;
    if c >= 0x80 {
        out[..2].copy_from_slice(b"M-");
        len = 2;
        c -= 0x80;
    }
    match c {
        0x20..=0x7e => {
            out[len] = c;
            len += 1;
        }
        0x7f => {
            out[len..len + 2].copy_from_slice(b"^?");
            len += 2;
        }
        _ => {
            out[len..len + 2].copy_from_slice(&[b'^', c + 64]);
            len += 2;
        }
    }
    (out, len as u8)
}

/// GNU と同じ形式の行番号 (6 桁右寄せ + タブ、7 桁以上は桁が増える)。
///
/// GNU と同じく 10 進の文字列のまま加算する。18 桁を超えると先頭が `>` になる
/// (GNU の `LINE_COUNTER_BUF_LEN` と同じ。現実的には到達しない)。
struct LineNumber {
    buf: [u8; LineNumber::LEN],
    /// 出力の開始位置
    print: usize,
    /// 最上位の桁の位置
    start: usize,
}

impl LineNumber {
    const LEN: usize = 19;
    /// 最下位の桁の位置 (直後がタブ)
    const END: usize = Self::LEN - 2;

    fn new() -> Self {
        let mut buf = [b' '; Self::LEN];
        buf[Self::END] = b'0';
        buf[Self::LEN - 1] = b'\t';
        LineNumber {
            buf,
            print: Self::LEN - 7,
            start: Self::END,
        }
    }

    fn increment(&mut self) {
        let mut pos = Self::END;
        loop {
            if self.buf[pos] < b'9' {
                self.buf[pos] += 1;
                return;
            }
            self.buf[pos] = b'0';
            if pos == self.start {
                break;
            }
            pos -= 1;
        }
        if self.start > 0 {
            self.start -= 1;
            self.buf[self.start] = b'1';
        } else {
            self.buf[0] = b'>';
        }
        if self.start < self.print {
            self.print -= 1;
        }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.buf[self.print..]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format(cfg: Config, chunks: &[&[u8]]) -> Vec<u8> {
        let mut f = Formatter::new(cfg);
        for c in chunks {
            f.process(c);
        }
        f.finish();
        f.output().to_vec()
    }

    /// 1 バイトずつ渡しても一括で渡しても同じ結果になることも確認する。
    fn check(cfg: Config, input: &[u8], expected: &[u8]) {
        assert_eq!(format(cfg, &[input]), expected, "whole");
        let bytes: Vec<&[u8]> = input.chunks(1).collect();
        assert_eq!(format(cfg, &bytes), expected, "byte by byte");
    }

    const N: Config = Config {
        number: true,
        number_nonblank: false,
        squeeze_blank: false,
        show_ends: false,
        show_nonprinting: false,
        show_tabs: false,
    };

    #[test]
    fn number_lines() {
        check(N, b"a\n\nb", b"     1\ta\n     2\t\n     3\tb");
        check(
            Config {
                number_nonblank: true,
                ..N
            },
            b"a\n\nb\n",
            b"     1\ta\n\n     2\tb\n",
        );
    }

    #[test]
    fn squeeze_blank() {
        let cfg = Config {
            squeeze_blank: true,
            ..N
        };
        check(cfg, b"\n\n\nx\n\n\n", b"     1\t\n     2\tx\n     3\t\n");
        let cfg = Config {
            squeeze_blank: true,
            ..Config::default()
        };
        check(cfg, b"a\n\n\n\nb\n\n", b"a\n\nb\n\n");
    }

    #[test]
    fn show_ends_and_cr() {
        let cfg = Config {
            show_ends: true,
            ..Config::default()
        };
        check(cfg, b"a\r\nb\r\r\nc\r", b"a^M$\nb\r^M$\nc\r");
        check(cfg, b"\r\n\r", b"^M$\n\r");
        // -v と一緒なら CR は常に ^M
        let cfg = Config {
            show_nonprinting: true,
            ..cfg
        };
        check(cfg, b"a\r\nb\r", b"a^M$\nb^M");
    }

    #[test]
    fn show_tabs_and_nonprinting() {
        let cfg = Config {
            show_tabs: true,
            ..Config::default()
        };
        check(cfg, b"\ta\tb\x01\n", b"^Ia^Ib\x01\n");
        let cfg = Config {
            show_nonprinting: true,
            ..Config::default()
        };
        check(
            cfg,
            b"\x00\x1f\t\x7f\x80\x9f\xa0\xfe\xff z\n",
            b"^@^_\t^?M-^@M-^_M- M-~M-^? z\n",
        );
    }

    #[test]
    fn visible_long_runs() {
        let cfg = Config {
            show_nonprinting: true,
            show_tabs: true,
            ..Config::default()
        };
        let mut input = vec![b'x'; 100];
        input[40] = b'\t';
        input[70] = 0x01;
        let mut expected = vec![b'x'; 40];
        expected.extend_from_slice(b"^I");
        expected.extend_from_slice(&[b'x'; 29]);
        expected.extend_from_slice(b"^A");
        expected.extend_from_slice(&[b'x'; 29]);
        check(cfg, &input, &expected);
    }

    /// 状態を 1 バイトずつ更新する素朴な参照実装 (GNU の `cat()` をそのまま移したもの)。
    fn reference(cfg: Config, chunks: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut newlines = 0i32;
        let mut pending_cr = false;
        let mut num = LineNumber::new();
        for chunk in chunks {
            for (i, &ch) in chunk.iter().enumerate() {
                if ch == b'\n' {
                    newlines += 1;
                    if newlines > 0 {
                        if newlines >= 2 {
                            newlines = 2;
                            if cfg.squeeze_blank {
                                continue;
                            }
                        }
                        if cfg.number && !cfg.number_nonblank {
                            num.increment();
                            out.extend_from_slice(num.as_bytes());
                        }
                    }
                    if cfg.show_ends {
                        if pending_cr {
                            out.extend_from_slice(b"^M");
                            pending_cr = false;
                        }
                        out.push(b'$');
                    }
                    out.push(b'\n');
                    continue;
                }
                if pending_cr {
                    out.push(b'\r');
                    pending_cr = false;
                }
                if newlines >= 0 && cfg.number {
                    num.increment();
                    out.extend_from_slice(num.as_bytes());
                }
                newlines = -1;
                if !cfg.show_nonprinting && cfg.show_ends && ch == b'\r' {
                    match chunk.get(i + 1) {
                        Some(b'\n') => out.extend_from_slice(b"^M"),
                        Some(_) => out.push(b'\r'),
                        None => pending_cr = true,
                    }
                    continue;
                }
                let (v, len) = visible(ch, cfg);
                out.extend_from_slice(&v[..usize::from(len)]);
            }
        }
        if pending_cr {
            out.push(b'\r');
        }
        out
    }

    /// 簡単な線形合同法の乱数 (テストを再現可能にするため)。
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }
    }

    #[test]
    fn matches_reference_on_random_input() {
        const ALPHABET: &[u8] = b"ab \n\n\n\r\t\x00\x01\x7f\x80\x9f\xa0\xff";
        let mut rng = Lcg(1);
        for case in 0..300 {
            let bits = rng.next();
            let cfg = Config {
                number: bits & 1 != 0,
                number_nonblank: bits & 2 != 0,
                squeeze_blank: bits & 4 != 0,
                show_ends: bits & 8 != 0,
                show_nonprinting: bits & 16 != 0,
                show_tabs: bits & 32 != 0,
            };
            let cfg = Config {
                number: cfg.number || cfg.number_nonblank,
                ..cfg
            };
            // バイナリ風 (改行の無い長い区間) とテキスト風を混ぜる
            let len = (rng.next() % 40_000) as usize;
            let dense = rng.next() % 2 == 0;
            let input: Vec<u8> = (0..len)
                .map(|_| {
                    if dense && rng.next() % 50 != 0 {
                        (rng.next() % 256) as u8
                    } else {
                        ALPHABET[(rng.next() % ALPHABET.len() as u64) as usize]
                    }
                })
                .collect();
            // ランダムな位置で区切って渡す
            let mut chunks = Vec::new();
            let mut rest = &input[..];
            while !rest.is_empty() {
                let n = ((rng.next() % 70_000) as usize + 1).min(rest.len());
                chunks.push(&rest[..n]);
                rest = &rest[n..];
            }
            assert_eq!(
                format(cfg, &chunks),
                reference(cfg, &chunks),
                "case={case} cfg={cfg:?}"
            );
        }
    }

    /// 空行・短い行・CR・タブが 64 バイトのブロックの境目をまたいで続く入力を、
    /// すべての設定で確認する。
    #[test]
    fn matches_reference_on_runs() {
        const UNITS: &[&[u8]] = &[
            b"\n", b"\n", b"a\n", b"\r\n", b"a", b"\r", b"\t", b"\x01", b"text ",
        ];
        const COUNTS: &[usize] = &[1, 1, 2, 7, 31, 63, 64, 65, 130, 200];
        let mut rng = Lcg(2);
        for round in 0..20 {
            let mut input = Vec::new();
            for _ in 0..30 {
                let unit = UNITS[(rng.next() % UNITS.len() as u64) as usize];
                let count = COUNTS[(rng.next() % COUNTS.len() as u64) as usize];
                input.extend_from_slice(&unit.repeat(count));
            }
            let split = (rng.next() % input.len() as u64) as usize;
            let chunks = [&input[..split], &input[split..]];
            for bits in 0..64 {
                let cfg = Config {
                    number: bits & 3 != 0,
                    number_nonblank: bits & 2 != 0,
                    squeeze_blank: bits & 4 != 0,
                    show_ends: bits & 8 != 0,
                    show_nonprinting: bits & 16 != 0,
                    show_tabs: bits & 32 != 0,
                };
                assert_eq!(
                    format(cfg, &chunks),
                    reference(cfg, &chunks),
                    "round={round} cfg={cfg:?}"
                );
            }
        }
    }

    #[test]
    fn cr_lf_across_part_boundary() {
        let cfg = Config {
            show_ends: true,
            number: true,
            ..Config::default()
        };
        for at in [PART_SIZE - 1, PART_SIZE, 2 * PART_SIZE - 1] {
            let mut input = vec![b'x'; at];
            input.extend_from_slice(b"\r\ny\r");
            let mut expected = b"     1\t".to_vec();
            expected.extend_from_slice(&input[..at]);
            expected.extend_from_slice(b"^M$\n     2\ty\r");
            assert_eq!(format(cfg, &[&input]), expected, "at={at}");
        }
    }

    #[test]
    fn line_number_widens() {
        let mut n = LineNumber::new();
        for _ in 0..999_999 {
            n.increment();
        }
        assert_eq!(n.as_bytes(), b"999999\t");
        n.increment();
        assert_eq!(n.as_bytes(), b"1000000\t");
        let mut n = LineNumber::new();
        n.increment();
        assert_eq!(n.as_bytes(), b"     1\t");
    }
}
