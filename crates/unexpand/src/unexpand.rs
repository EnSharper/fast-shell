//! 空白をタブに変換する (GNU の `unexpand`)。
//!
//! GNU は 1 バイトずつ `getc` で読み、空白 (空白とタブ) を溜めておき、タブ位置に達したら
//! タブに置き換えて書く。本実装は同じ結果になるように、次の単位でまとめて処理する。
//!
//! - 空白・タブ・バックスペース・改行以外のバイトの並びは SIMD で探して ([`MaskFinder`])
//!   桁をまとめて進め、そのまま書き出す。
//! - 空白の並びはタブ位置ごとに処理する。溜める空白は (C・UTF-8 ロケールでは空白とタブ
//!   以外に空白が無く、タブは溜めないため) 空白だけなので、個数だけを数える。
//! - 行の先頭の空白だけを変換する場合 (`-a` が無い等) は、最初の空白以外のバイトより後ろを
//!   次の改行までまとめて書き出す。
//!
//! GNU 9.4 の unexpand はマルチバイト文字を扱わず、ロケールによらず 1 バイトを 1 桁と数える。
//! 空白 (`isblank`) も空白とタブだけ (UTF-8 ロケールでは 0x80 以上の 1 バイトは空白ではない)。

use fsh_common::filter::{Filter, Stop};
use fsh_common::out::Out;
use fsh_common::scan::{self, MaskFinder};
use fsh_common::tabstops::TabStops;

const TOO_LONG: &str = "input line is too long";

/// 変換の状態 (行をまたいで、ファイルの境界でも引き継ぐ)。
pub struct Unexpander {
    tabs: TabStops,
    /// 行全体の空白を変換する (`-a`。`-t` でも有効になり、`--first-only` で無効になる)。
    entire_line: bool,
    /// この行で変換を続けるか。
    convert: bool,
    /// 次のバイトの桁。
    column: u64,
    /// 次に調べる明示したタブ位置。
    tab_index: usize,
    /// 溜めている最初の空白がタブ位置の直前にあった。
    one_blank_before_tab_stop: bool,
    /// 直前のバイトが空白だった (行の先頭では真)。
    prev_blank: bool,
    /// 溜めている空白の数 (タブに置き換えるかがまだ決まっていないもの)。
    pending: u64,
}

impl Unexpander {
    pub fn new(tabs: TabStops, entire_line: bool) -> Self {
        Unexpander {
            tabs,
            entire_line,
            convert: true,
            column: 0,
            tab_index: 0,
            one_blank_before_tab_stop: false,
            prev_blank: true,
            pending: 0,
        }
    }

    fn new_line(&mut self) {
        self.convert = true;
        self.column = 0;
        self.tab_index = 0;
        self.one_blank_before_tab_stop = false;
        self.prev_blank = true;
    }

    /// 溜めている空白を書き出す。タブ位置の直前の 1 つの空白に続けて溜めたものなら、
    /// 最初の空白はタブにする (GNU と同じ)。
    #[inline(always)]
    fn flush_pending(&mut self, out: &mut Out) -> Result<(), Stop> {
        if self.pending > 0 {
            let mut n = self.pending;
            if n > 1 && self.one_blank_before_tab_stop {
                out.push(b'\t')?;
                n -= 1;
            }
            out.spaces(n)?;
            self.pending = 0;
            self.one_blank_before_tab_stop = false;
        }
        Ok(())
    }

    /// タブ位置に達した: 溜めた空白をタブ 1 つ (タブ位置の直前の 1 つの空白があれば 2 つ)
    /// に置き換える。
    #[inline(always)]
    fn reach_tab_stop(&mut self, out: &mut Out) -> Result<(), Stop> {
        out.push2(*b"\t\t", 1 + usize::from(self.one_blank_before_tab_stop))?;
        self.pending = 0;
        self.one_blank_before_tab_stop = false;
        self.prev_blank = true;
        Ok(())
    }

    /// 次のタブ位置。明示したタブ位置より後ろなら、この行の変換をやめて `None`。
    #[inline(always)]
    fn next_tab_column(&mut self) -> Result<Option<u64>, Stop> {
        match self.tabs.next_tab_column(self.column, &mut self.tab_index) {
            Some(next) if next < self.column => Err(Stop::Fatal(TOO_LONG)),
            Some(next) => Ok(Some(next)),
            None => {
                self.convert = false;
                Ok(None)
            }
        }
    }

    /// タブ 1 つを処理する。
    #[inline]
    fn tab(&mut self, out: &mut Out) -> Result<(), Stop> {
        match self.next_tab_column()? {
            Some(next) => {
                self.column = next;
                self.reach_tab_stop(out)
            }
            None => {
                self.flush_pending(out)?;
                out.push(b'\t')?;
                Ok(())
            }
        }
    }

    /// `k` 個の空白の並びを処理する (GNU が 1 つずつ行う処理を、タブ位置ごとにまとめる)。
    #[inline]
    fn spaces(&mut self, mut k: u64, out: &mut Out) -> Result<(), Stop> {
        while k > 0 {
            let Some(next) = self.next_tab_column()? else {
                // 残りの空白は変換しない
                self.flush_pending(out)?;
                out.spaces(k)?;
                return Ok(());
            };
            let d = next - self.column;
            if d > k {
                // タブ位置に届かない: 溜める
                self.pending += k;
                self.column += k;
                self.prev_blank = true;
                return Ok(());
            }
            if d == 1 && !self.prev_blank {
                // 空白以外の直後の 1 つの空白でタブ位置に達した: タブにするかはまだ決まらない
                self.one_blank_before_tab_stop = true;
                self.pending += 1;
                self.column = next;
                self.prev_blank = true;
                k -= 1;
                continue;
            }
            // d 個目の空白でタブ位置に達する (2 個目以降なら直前は空白)
            self.column = next;
            k -= d;
            self.reach_tab_stop(out)?;
        }
        Ok(())
    }
}

impl Filter for Unexpander {
    /// GNU と同じく、空白を溜めるバッファを最大のタブの間隔の大きさで確保できるかを確かめる
    /// (確保できなければ `memory exhausted`)。本実装は個数だけを数えるため、すぐに解放する。
    fn start(&mut self) -> Result<(), Stop> {
        let mut buf: Vec<u8> = Vec::new();
        usize::try_from(self.tabs.max_column_width)
            .ok()
            .and_then(|n| buf.try_reserve_exact(n).ok())
            .ok_or(Stop::Fatal("memory exhausted"))
    }

    fn process(&mut self, data: &[u8], out: &mut Out) -> Result<(), Stop> {
        let mut pos = 0;
        let mut special = MaskFinder::new(*b" \t\x08\n");
        while pos < data.len() {
            if !self.convert {
                // 変換しない部分: 次の改行までそのまま書き出す
                let end = match scan::find_set(&data[pos..], b"\n") {
                    Some(i) => {
                        self.new_line();
                        pos + i + 1
                    }
                    None => data.len(),
                };
                out.write_range(data, pos, end)?;
                pos = end;
                continue;
            }
            let mut next = special.find_from(data, pos).unwrap_or(data.len());
            // 改行まで空白もバックスペースも無い行は、桁を数えずにまとめて書き出す (読み込んだ
            // 長さは `isize::MAX` 以下なので、この条件なら桁はあふれない)
            if data.get(next) == Some(&b'\n') && self.pending == 0 && self.column < 1 << 63 {
                let start = pos;
                while data.get(next) == Some(&b'\n') {
                    pos = next + 1;
                    next = special.find_from(data, pos).unwrap_or(data.len());
                }
                out.write_range(data, start, pos)?;
                self.new_line();
            }
            let mut run = next - pos;
            if run > 0 {
                // 1 桁のバイトの並び。行の先頭の空白だけを変換する場合は、最初の 1 バイトで
                // 変換をやめる (残りは上でまとめて書き出す)
                if !self.entire_line {
                    run = 1;
                }
                let room = u64::MAX - self.column;
                if run as u64 > room {
                    if room > 0 {
                        self.flush_pending(out)?;
                        out.write(&data[pos..pos + room as usize])?;
                    }
                    return Err(Stop::Fatal(TOO_LONG));
                }
                self.column += run as u64;
                self.flush_pending(out)?;
                out.write_range(data, pos, pos + run)?;
                self.prev_blank = false;
                self.convert = self.entire_line;
                pos += run;
                continue;
            }
            let Some(&c) = data.get(pos) else { break };
            match c {
                b' ' => {
                    let k = data[pos..].iter().take_while(|&&c| c == b' ').count();
                    self.spaces(k as u64, out)?;
                    pos += k;
                }
                b'\t' => {
                    self.tab(out)?;
                    pos += 1;
                }
                0x08 => {
                    self.column = self.column.saturating_sub(1);
                    self.tab_index = self.tab_index.saturating_sub(1);
                    self.flush_pending(out)?;
                    self.prev_blank = false;
                    self.convert = self.entire_line;
                    out.push(0x08)?;
                    pos += 1;
                }
                _ => {
                    // 改行 (GNU は改行でも桁を進める)
                    if self.column == u64::MAX {
                        return Err(Stop::Fatal(TOO_LONG));
                    }
                    self.flush_pending(out)?;
                    out.push(b'\n')?;
                    self.new_line();
                    pos += 1;
                }
            }
        }
        Ok(())
    }

    fn finish(&mut self, out: &mut Out) -> Result<(), Stop> {
        // GNU は入力の終わり (EOF) も 1 桁のバイトとして扱い、溜めた空白を書き出す
        if self.convert {
            if self.column == u64::MAX {
                return Err(Stop::Fatal(TOO_LONG));
            }
            self.flush_pending(out)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fsh_common::tabstops::Builder;

    /// GNU の unexpand をそのまま移したもの (比較用。桁のあふれは扱わない)。
    fn reference(input: &[u8], tabs: &TabStops, entire_line: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut pending: Vec<u8> = Vec::new();
        let mut convert = true;
        let mut column: u64 = 0;
        let mut tab_index = 0;
        let mut one_blank = false;
        let mut prev_blank = true;
        // `None` は入力の終わり (EOF)
        for c in input.iter().copied().map(Some).chain([None]) {
            let mut out_c = c;
            if convert {
                let blank = matches!(c, Some(b' ' | b'\t'));
                if blank {
                    let c = c.unwrap();
                    match tabs.next_tab_column(column, &mut tab_index) {
                        None => convert = false,
                        Some(next) => {
                            if c == b'\t' {
                                column = next;
                                if let Some(p) = pending.first_mut() {
                                    *p = b'\t';
                                }
                            } else {
                                column += 1;
                                if !(prev_blank && column == next) {
                                    if column == next {
                                        one_blank = true;
                                    }
                                    pending.push(c);
                                    prev_blank = true;
                                    continue;
                                }
                                if let Some(p) = pending.first_mut() {
                                    *p = b'\t';
                                }
                                out_c = Some(b'\t');
                            }
                            pending.truncate(usize::from(one_blank));
                        }
                    }
                } else if c == Some(0x08) {
                    column = column.saturating_sub(1);
                    tab_index = tab_index.saturating_sub(1);
                } else {
                    column += 1;
                }
                if !pending.is_empty() {
                    if pending.len() > 1 && one_blank {
                        pending[0] = b'\t';
                    }
                    out.append(&mut pending);
                    one_blank = false;
                }
                prev_blank = blank;
                convert &= entire_line || blank;
            }
            let Some(c) = out_c else { break };
            out.push(c);
            if c == b'\n' {
                convert = true;
                column = 0;
                tab_index = 0;
                one_blank = false;
                prev_blank = true;
            }
        }
        out
    }

    /// 出力をファイルに書いて読み戻す。`chunk` バイトずつ渡す。
    fn unexpand_chunks(input: &[u8], tabs: &TabStops, entire_line: bool, chunk: usize) -> Vec<u8> {
        let path = std::env::temp_dir().join(format!(
            "unexpand-test-{}-{chunk}-{entire_line}",
            std::process::id()
        ));
        let mut out = Out::new(crate::PROG, std::fs::File::create(&path).unwrap());
        let mut un = Unexpander::new(tabs.clone(), entire_line);
        un.start().unwrap();
        for part in input.chunks(chunk) {
            un.process(part, &mut out).unwrap();
        }
        un.finish(&mut out).unwrap();
        out.flush().unwrap();
        drop(out);
        let result = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        result
    }

    #[test]
    fn matches_reference() {
        let inputs: [&[u8]; 10] = [
            b"",
            b"        a       b        c\n",
            b"abcdefg  x\n       \tz\n a  b   c\n",
            b"ab\x08\x08       x\n \x08       y\n",
            b"  \t \tab  \tc d\te    f   \n\n",
            b"\t \t  \t   \t    \t     \t      \t       \t        \tq",
            b"x       \t       y         ",
            b"\xe3\x81\x82   \xe3\x81\x84         \n\0  \0       \n",
            b"0123456789abcdefghij      0123456789abcdefghij   \tx\r  y\n",
            b"a b  c   d    e     f      g       h        i         j\n",
        ];
        let lists: [&[&str]; 7] = [
            &[],
            &["1"],
            &["3"],
            &["2,5,9"],
            &["2,/6"],
            &["3,+4"],
            &["1,/100"],
        ];
        for input in inputs {
            for list in lists {
                let mut b = Builder::new();
                for l in list {
                    b.parse_tab_stops(l.as_bytes(), false).unwrap();
                }
                let tabs = b.finalize().unwrap();
                for entire_line in [true, false] {
                    let expected = reference(input, &tabs, entire_line);
                    for chunk in [1, 2, 3, 7, 64] {
                        assert_eq!(
                            unexpand_chunks(input, &tabs, entire_line, chunk),
                            expected,
                            "{input:?} {list:?} entire={entire_line} chunk={chunk}"
                        );
                    }
                }
            }
        }
    }
}
