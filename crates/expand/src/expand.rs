//! タブを空白に変換する (GNU の `expand`)。
//!
//! GNU は 1 バイトずつ `getc` で読み、桁を数えながら `putchar` で書く。本実装は桁の数え方が
//! 特別なバイト (タブ・バックスペース・改行) を SIMD で探し ([`MaskFinder`])、その間の
//! バイトは桁をまとめて進めてそのまま書き出す。`-i` で行の最初の空白以外のバイトより後ろは
//! 変換しないため、次の改行までをまとめて書き出す。
//!
//! GNU 9.4 の expand はマルチバイト文字を扱わず、ロケールによらず 1 バイトを 1 桁と数える。
//! 空白 (`isblank`) も空白とタブだけ (UTF-8 ロケールでは 0x80 以上の 1 バイトは空白ではない)。

use fsh_common::filter::{Filter, Stop};
use fsh_common::out::Out;
use fsh_common::scan::{self, MaskFinder};
use fsh_common::tabstops::TabStops;

const TOO_LONG: &str = "input line is too long";

/// 変換の状態 (行をまたいで、ファイルの境界でも引き継ぐ)。
pub struct Expander {
    tabs: TabStops,
    /// 行全体を変換する (`-i` が無い)。
    entire_line: bool,
    /// この行で変換を続けるか (`-i` では最初の空白以外のバイトまで)。
    convert: bool,
    /// 次のバイトの桁。
    column: u64,
    /// 次に調べる明示したタブ位置。
    tab_index: usize,
}

impl Expander {
    pub fn new(tabs: TabStops, entire_line: bool) -> Self {
        Expander {
            tabs,
            entire_line,
            convert: true,
            column: 0,
            tab_index: 0,
        }
    }

    fn new_line(&mut self) {
        self.convert = true;
        self.column = 0;
        self.tab_index = 0;
    }

    /// タブの代わりに書く空白の数。
    #[inline]
    fn tab(&mut self) -> Result<u64, Stop> {
        let next = self
            .tabs
            .next_tab_column(self.column, &mut self.tab_index)
            .unwrap_or_else(|| self.column.wrapping_add(1));
        if next < self.column {
            return Err(Stop::Fatal(TOO_LONG));
        }
        let n = next - self.column;
        self.column = next;
        Ok(n)
    }

    /// 1 桁のバイトを `n` 個進める。あふれる場合は、あふれる前に書ける数を `Err` で返す。
    #[inline]
    fn advance(&mut self, n: usize) -> Result<(), usize> {
        match self.column.checked_add(n as u64) {
            Some(c) => {
                self.column = c;
                Ok(())
            }
            None => Err((u64::MAX - self.column) as usize),
        }
    }
}

/// 空行が続くとみなしてまとめて進める単位。
const BLANK_LINES: &[u8] = b"\n\n\n\n\n\n\n\n";

/// `data[pos..]` から続く空行を [`BLANK_LINES`] の単位で読み飛ばした位置。
#[inline(never)]
fn skip_blank_lines(data: &[u8], pos: usize) -> usize {
    let blanks = data[pos..].chunks_exact(BLANK_LINES.len());
    pos + BLANK_LINES.len() * blanks.take_while(|c| *c == BLANK_LINES).count()
}

impl Filter for Expander {
    fn process(&mut self, data: &[u8], out: &mut Out) -> Result<(), Stop> {
        // `data[emitted..pos]` は未出力で、入力のまま書き出す部分
        let mut emitted = 0;
        let mut pos = 0;
        let mut special = MaskFinder::new(*b"\t\x08\n");
        while pos < data.len() {
            if !self.convert {
                // 変換しない部分: 次の改行まで読み飛ばす
                match scan::find_set(&data[pos..], b"\n") {
                    Some(i) => {
                        pos += i + 1;
                        self.new_line();
                    }
                    None => pos = data.len(),
                }
                continue;
            }
            let run = if self.entire_line {
                let mut next = special.find_from(data, pos).unwrap_or(data.len());
                // 改行まで特別なバイトが無い行をまとめて進める (読み込んだ長さは `isize::MAX`
                // 以下なので、この条件なら桁はあふれない。あふれは下で調べる)
                if self.column < 1 << 63 && data.get(next) == Some(&b'\n') {
                    while data.get(next) == Some(&b'\n') {
                        pos = next + 1;
                        if data[pos..].starts_with(BLANK_LINES) {
                            pos = skip_blank_lines(data, pos);
                        }
                        next = special.find_from(data, pos).unwrap_or(data.len());
                    }
                    self.new_line();
                }
                next - pos
            } else {
                // `-i`: 行の先頭の空白の並び
                usize::from(data[pos] == b' ')
            };
            if let Err(k) = self.advance(run) {
                out.write(&data[emitted..pos + k])?;
                return Err(Stop::Fatal(TOO_LONG));
            }
            pos += run;
            let Some(&c) = data.get(pos) else { break };
            match c {
                b'\t' => {
                    out.write_range(data, emitted, pos)?;
                    let n = self.tab()?;
                    out.spaces(n)?;
                    pos += 1;
                    emitted = pos;
                }
                0x08 => {
                    self.column = self.column.saturating_sub(1);
                    self.tab_index = self.tab_index.saturating_sub(1);
                    self.convert = self.entire_line;
                    pos += 1;
                }
                b'\n' => {
                    // GNU は改行でも桁を進める
                    if self.column == u64::MAX {
                        out.write(&data[emitted..pos])?;
                        return Err(Stop::Fatal(TOO_LONG));
                    }
                    pos += 1;
                    self.new_line();
                }
                b' ' => {}
                _ => {
                    // `-i` で最初の空白以外のバイト
                    if self.advance(1).is_err() {
                        out.write(&data[emitted..pos])?;
                        return Err(Stop::Fatal(TOO_LONG));
                    }
                    self.convert = false;
                    pos += 1;
                }
            }
        }
        out.write(&data[emitted..])?;
        Ok(())
    }

    fn finish(&mut self, _out: &mut Out) -> Result<(), Stop> {
        // GNU は入力の終わり (EOF) も 1 桁のバイトとして桁を進める
        if self.convert && self.column == u64::MAX {
            return Err(Stop::Fatal(TOO_LONG));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fsh_common::tabstops::Builder;

    /// GNU の expand をそのまま移したもの (比較用)。
    fn reference(input: &[u8], tabs: &TabStops, entire_line: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut convert = true;
        let mut column: u64 = 0;
        let mut tab_index = 0;
        for &c in input {
            let mut c = c;
            if convert {
                if c == b'\t' {
                    let next = tabs
                        .next_tab_column(column, &mut tab_index)
                        .unwrap_or(column + 1);
                    while column + 1 < next {
                        column += 1;
                        out.push(b' ');
                    }
                    column += 1;
                    c = b' ';
                } else if c == 0x08 {
                    column = column.saturating_sub(1);
                    tab_index = tab_index.saturating_sub(1);
                } else {
                    column += 1;
                }
                convert &= entire_line || c == b' ' || c == b'\t';
            }
            out.push(c);
            if c == b'\n' {
                convert = true;
                column = 0;
                tab_index = 0;
            }
        }
        out
    }

    /// 出力をファイルに書いて読み戻す。`chunk` バイトずつ渡す。
    fn expand_chunks(input: &[u8], tabs: &TabStops, entire_line: bool, chunk: usize) -> Vec<u8> {
        let path = std::env::temp_dir().join(format!(
            "expand-test-{}-{chunk}-{entire_line}",
            std::process::id()
        ));
        let mut out = Out::new(crate::PROG, std::fs::File::create(&path).unwrap());
        let mut ex = Expander::new(tabs.clone(), entire_line);
        for part in input.chunks(chunk) {
            ex.process(part, &mut out).unwrap();
        }
        ex.finish(&mut out).unwrap();
        out.flush().unwrap();
        drop(out);
        let result = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        result
    }

    #[test]
    fn matches_reference() {
        let inputs: [&[u8]; 8] = [
            b"",
            b"a\tb\tc\n\tx\n",
            b"  \t \tab\tc d\te f\n\n",
            b"abc\x08\x08\x08\x08\tdefgh\t\x08\tq\n",
            b"\x08\x08\t\x08\t \t\t\t\t\t\t\t\t\t\t\t\tlast",
            b" \t x\ty\n\t\t\n \x08\tz\n",
            b"\xe3\x81\x82\t\xe3\x81\x84\n\0\t\0\n",
            b"0123456789abcdefghij\t0123456789abcdefghij\tx\r\ty\n",
        ];
        let lists: [&[&str]; 6] = [&[], &["1"], &["3"], &["2,5,9"], &["2,/6"], &["3,+4"]];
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
                            expand_chunks(input, &tabs, entire_line, chunk),
                            expected,
                            "{input:?} {list:?} entire={entire_line} chunk={chunk}"
                        );
                    }
                }
            }
        }
    }
}
