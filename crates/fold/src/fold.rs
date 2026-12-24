//! 行の折り返し (GNU の `fold_file`)。
//!
//! GNU は 1 バイトずつ `getc` で読み、出力する行を `line_out` に溜めてから書き出す。
//! 本実装は読み込みバッファの上で同じ判定を行い、出力は入力に改行を挿入したものになる
//! ことを利用して、改行を挿入する位置でだけ書き出す。
//!
//! - 桁の数え方が特別なバイト (`\b` `\t` `\n` `\r`。`-b` では `\n` だけ) を含まない区間は、
//!   幅に収まる分だけまとめて読み飛ばす ([`MaskFinder`])。
//! - 現在の行 (最後の改行より後ろ) は、読み込みバッファの先頭に移してから続きを読む
//!   (`-s` で行の中の最後の空白を探せるようにするため)。改行が無く桁が幅を超えない行
//!   (`\b` や `\r` が続く等) では、GNU と同じく行の長さだけバッファを大きくする。
//!
//! GNU 9.4 の fold はマルチバイト文字を扱わず、ロケールによらず 1 バイトを 1 桁と数える。
//! 空白 (`isblank`) も空白とタブだけ (UTF-8 ロケールでは 0x80 以上の 1 バイトは空白ではない)。

use std::ffi::OsStr;
use std::io;

use crate::args::{Options, TAB_WIDTH};
use fsh_common::ctype::is_blank;
use fsh_common::out::Out;
use fsh_common::pipegrow::InputPipe;
use fsh_common::safeio::safe_read;
use fsh_common::scan::MaskFinder;

/// 桁の数え方が特別なバイト (`\b` `\t` `\n` `\r`)。
const SPECIAL: &[u8; 4] = b"\x08\t\n\r";

/// 読み込みバッファの大きさ (行が長い場合はさらに大きくする)。
const BUF_SIZE: usize = fsh_common::IN_BUF_SIZE;

/// 1 ファイルの結果。
pub enum Outcome {
    /// 正常に読めた。
    Ok,
    /// 開けなかった。
    Open(io::Error),
    /// 読み込みエラー (読めた分は出力済み)。
    Read(io::Error),
}

/// `c` を表示した後の桁 (GNU の `adjust_column`)。
#[inline(always)]
fn adjust_column(column: usize, c: u8, count_bytes: bool) -> usize {
    if count_bytes {
        return column + 1;
    }
    match c {
        0x08 => column.saturating_sub(1),
        b'\r' => 0,
        b'\t' => column + TAB_WIDTH - column % TAB_WIDTH,
        _ => column + 1,
    }
}

/// 読み込みバッファの上の折り返しの状態。
struct State {
    buf: Vec<u8>,
    /// 読み込んだデータの終わり。
    end: usize,
    /// 書き出していない部分の先頭。
    emitted: usize,
    /// 現在の行 (GNU の `line_out`) の先頭。
    line: usize,
    /// 次に調べる位置。
    pos: usize,
    /// `buf[line..pos]` を表示した後の桁 (GNU の `column`)。
    column: usize,
}

impl State {
    /// `buf[pos..end]` を折り返す。行を確定させた位置で改行を挿入して書き出す。
    fn process(&mut self, opts: &Options, out: &mut Out) -> io::Result<()> {
        if opts.count_bytes {
            self.process_with(MaskFinder::new(*b"\n"), opts, out)
        } else {
            self.process_with(MaskFinder::new(*SPECIAL), opts, out)
        }
    }

    /// [`State::process`] の本体。`special` は桁の数え方が特別なバイトを探す。
    fn process_with<const N: usize>(
        &mut self,
        mut special: MaskFinder<N>,
        opts: &Options,
        out: &mut Out,
    ) -> io::Result<()> {
        let width = opts.width;
        // 次の特別なバイトの位置 (`pos` が追い越すまで探し直さない。長い行を折り返すたびに
        // 行末まで探すと、行の長さの 2 乗の時間がかかる)
        let mut next = special
            .find_from(&self.buf[..self.end], self.pos)
            .unwrap_or(self.end);
        while self.pos < self.end {
            // 幅に収まる普通のバイトの並びをまとめて読み飛ばす
            if next < self.pos {
                next = special
                    .find_from(&self.buf[..self.end], self.pos)
                    .unwrap_or(self.end);
            }
            let run = width.saturating_sub(self.column).min(next - self.pos);
            self.pos += run;
            self.column += run;
            if self.pos == self.end {
                break;
            }
            let c = self.buf[self.pos];
            if c == b'\n' {
                let mut pos = self.pos + 1;
                next = special
                    .find_from(&self.buf[..self.end], pos)
                    .unwrap_or(self.end);
                // 幅に収まり、改行まで特別なバイトが無い行をまとめて進める
                while next < self.end && self.buf[next] == b'\n' && next - pos <= width {
                    pos = next + 1;
                    next = special
                        .find_from(&self.buf[..self.end], pos)
                        .unwrap_or(self.end);
                }
                self.pos = pos;
                self.line = pos;
                self.column = 0;
                continue;
            }
            // 幅に収まる場合は `step` を呼ばずに済ませる (タブが続く場合など)
            let column = adjust_column(self.column, c, opts.count_bytes);
            if column <= width {
                self.column = column;
                self.pos += 1;
                // 文章の中の 1 つずつのタブが遅くならないよう、8 つ以上続くときだけまとめる
                if c == b'\t' && self.buf[self.pos..self.end].starts_with(&[b'\t'; 8]) {
                    self.tab_run(width);
                }
                continue;
            }
            self.step(c, opts, out)?;
        }
        Ok(())
    }

    /// タブの直後 (桁はタブ位置) で、続くタブを幅に収まる分だけまとめて進める。
    #[inline(never)]
    fn tab_run(&mut self, width: usize) {
        debug_assert_eq!(self.column % TAB_WIDTH, 0);
        let fit = width.saturating_sub(self.column) / TAB_WIDTH;
        let rest = &self.buf[self.pos..self.end];
        let mut n = 0;
        while n < fit && rest.get(n) == Some(&b'\t') {
            n += 1;
        }
        self.pos += n;
        self.column += n * TAB_WIDTH;
    }

    /// 改行以外の 1 バイト `c` (`buf[pos]`) を行に加える (GNU の `rescan` 以降)。
    fn step(&mut self, c: u8, opts: &Options, out: &mut Out) -> io::Result<()> {
        loop {
            let column = adjust_column(self.column, c, opts.count_bytes);
            if column <= opts.width {
                self.column = column;
                self.pos += 1;
                return Ok(());
            }
            // このバイトで行が長くなりすぎる: 行を書き出し、このバイトから次の行を始める
            if opts.break_spaces {
                let line = &self.buf[self.line..self.pos];
                if let Some(b) = line.iter().rposition(|&c| is_blank(c)) {
                    // 最後の空白までを書き出し、残りを次の行の先頭にする
                    let cut = self.line + b + 1;
                    self.break_at(cut, out)?;
                    self.column = self.buf[cut..self.pos]
                        .iter()
                        .fold(0, |col, &c| adjust_column(col, c, opts.count_bytes));
                    continue;
                }
            }
            if self.pos == self.line {
                // 行の最初のバイトは幅を超えても行に入れる
                self.column = column;
                self.pos += 1;
                return Ok(());
            }
            self.break_at(self.pos, out)?;
            self.column = 0;
        }
    }

    /// `buf[at]` の直前に改行を挿入し、そこから次の行を始める。
    fn break_at(&mut self, at: usize, out: &mut Out) -> io::Result<()> {
        out.write_range_push(&self.buf, self.emitted, at, b'\n')?;
        self.emitted = at;
        self.line = at;
        Ok(())
    }

    /// 確定した部分を書き出し、現在の行をバッファの先頭に移して、続きを読む場所を空ける。
    fn make_room(&mut self, out: &mut Out) -> io::Result<()> {
        out.write(&self.buf[self.emitted..self.line])?;
        let keep = self.end - self.line;
        if self.line > 0 {
            self.buf.copy_within(self.line..self.end, 0);
        }
        self.pos -= self.line;
        self.end = keep;
        self.emitted = 0;
        self.line = 0;
        if self.end == self.buf.len() {
            // 行がバッファより長い (GNU の `line_out` と同じく大きくする)
            self.buf.resize(self.buf.len() * 2, 0);
        }
        Ok(())
    }
}

/// 1 ファイルを折り返して出力する。書き込みエラーは `Err` で返す。
pub fn fold_file(name: &OsStr, opts: &Options, out: &mut Out) -> io::Result<Outcome> {
    let file = match fsh_common::open_input(name) {
        Ok(f) => f,
        Err(e) => return Ok(Outcome::Open(e)),
    };
    // 通常ファイル以外 (パイプ・端末) は、読み込みで待つ前に出力を書き出す
    let regular = file
        .as_ref()
        .is_some_and(|f| matches!(fsh_common::regular_file_metadata(f), Ok(Some(_))));
    let mut st = State {
        buf: vec![0; BUF_SIZE],
        end: 0,
        emitted: 0,
        line: 0,
        pos: 0,
        column: 0,
    };
    let mut input = file.as_ref().map(InputPipe::new);
    let error = loop {
        st.make_room(out)?;
        if !regular {
            out.flush()?;
        }
        let result = match input.as_mut() {
            None => Err(fsh_common::is_a_directory()),
            Some(f) => safe_read(f, &mut st.buf[st.end..]),
        };
        match result {
            Ok(0) => break None,
            Ok(n) => {
                st.end += n;
                st.process(opts, out)?;
            }
            Err(e) => break Some(e),
        }
    };
    // 行の途中で終わった分 (改行は付けない)
    out.write(&st.buf[st.emitted..st.end])?;
    Ok(match error {
        Some(e) => Outcome::Read(e),
        None => Outcome::Ok,
    })
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use super::*;

    /// GNU の fold_file をそのまま移したもの (比較用)。
    fn reference(input: &[u8], width: usize, count_bytes: bool, break_spaces: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut line: Vec<u8> = Vec::new();
        let mut column = 0;
        for &c in input {
            if c == b'\n' {
                line.push(c);
                out.append(&mut line);
                column = 0;
                continue;
            }
            loop {
                column = adjust_column(column, c, count_bytes);
                if column > width {
                    if break_spaces {
                        if let Some(b) = line.iter().rposition(|&c| is_blank(c)) {
                            out.extend_from_slice(&line[..=b]);
                            out.push(b'\n');
                            line.drain(..=b);
                            column = line
                                .iter()
                                .fold(0, |col, &c| adjust_column(col, c, count_bytes));
                            continue;
                        }
                    }
                    if line.is_empty() {
                        line.push(c);
                        break;
                    }
                    line.push(b'\n');
                    out.append(&mut line);
                    column = 0;
                    continue;
                }
                line.push(c);
                break;
            }
        }
        out.append(&mut line);
        out
    }

    /// `State` を小さなバッファで動かす (読み込みの境界をまたぐ場合を確かめる)。
    fn fold_chunks(input: &[u8], opts: &Options, chunk: usize) -> Vec<u8> {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("fold-test-{}-{chunk}", std::process::id()));
        let file = File::create(&path).unwrap();
        let mut out = Out::new(crate::PROG, file);
        let mut st = State {
            buf: vec![0; chunk],
            end: 0,
            emitted: 0,
            line: 0,
            pos: 0,
            column: 0,
        };
        let mut rest = input;
        loop {
            st.make_room(&mut out).unwrap();
            let n = rest.len().min(st.buf.len() - st.end).min(chunk);
            if n == 0 {
                break;
            }
            st.buf[st.end..st.end + n].copy_from_slice(&rest[..n]);
            rest = &rest[n..];
            st.end += n;
            st.process(opts, &mut out).unwrap();
        }
        out.write(&st.buf[st.emitted..st.end]).unwrap();
        out.flush().unwrap();
        drop(out);
        let result = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        result
    }

    #[test]
    fn matches_reference() {
        let inputs: [&[u8]; 9] = [
            b"",
            b"hello world, this is a test of folding\n",
            b"\t\tab\tc d\te f\n\n",
            b"abc\x08\x08\x08\x08defgh\rijklmnopq\n",
            b"a b c d e f g h i j k l m n o p q r s t u v w x y z",
            b"    \t   x  y\x08\x08 z\r\t\t\t\twwww wwwwwww\n",
            b"\xe3\x81\x82\xe3\x81\x84 \xe3\x81\x86\n\0\0 \0\n",
            b"verylongwordwithoutanyspacesatallinsideitreally and more\n",
            b"\x08\x08\x08\r\r\r\x08\t\x08\tq",
        ];
        for input in inputs {
            for width in [1, 2, 3, 5, 7, 8, 9, 13, 80] {
                for count_bytes in [false, true] {
                    for break_spaces in [false, true] {
                        let opts = Options {
                            width,
                            count_bytes,
                            break_spaces,
                            files: Vec::new(),
                        };
                        let expected = reference(input, width, count_bytes, break_spaces);
                        for chunk in [1, 2, 3, 7, 64] {
                            assert_eq!(
                                fold_chunks(input, &opts, chunk),
                                expected,
                                "{input:?} w={width} b={count_bytes} s={break_spaces} chunk={chunk}"
                            );
                        }
                    }
                }
            }
        }
    }
}
