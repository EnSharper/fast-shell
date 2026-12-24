//! 入力ファイルの読み込み (GNU の stdio の `getc` に当たる部分)。

use std::ffi::OsStr;
use std::io;

use fsh_common::out::Out;
use fsh_common::pipegrow::PipeGrow;
use fsh_common::safeio::safe_read;
use fsh_common::scan::MaskFinder;
use fsh_common::InFile;

/// バッファ付きの入力。
pub struct Reader {
    /// `None` は Windows で開けなかったディレクトリ (読むと `Is a directory` になる)。
    file: Option<InFile>,
    /// 大きな読み込みが続いたら、パイプの容量を広げる。
    grow: PipeGrow,
    /// 通常ファイルか (通常ファイル以外は、読み込みで待つ前に溜めた出力を書き出す)。
    regular: bool,
    buf: Vec<u8>,
    /// バッファの大きさ (最初の読み込みで確保する)。
    buf_size: usize,
    pos: usize,
    end: usize,
    /// 行の区切りを探す (`buf[..end]` を読み直したら `reset` する)。
    lines: MaskFinder<1>,
    /// 入力の終わり (かエラー) に達した。
    eof: bool,
    /// 読み込みエラー (GNU の `ferror`)。
    err: Option<io::Error>,
}

/// `name` (`-` は標準入力) を開く。Windows ではディレクトリを開くとアクセス拒否になるため、
/// Unix (開けるが読むと EISDIR) と同じく読み込みエラーになる入力にする。
pub fn open(name: &OsStr, buf_size: usize, line_delim: u8) -> io::Result<Reader> {
    fsh_common::open_input(name).map(|file| Reader::new(file, buf_size, line_delim))
}

impl Reader {
    fn new(file: Option<InFile>, buf_size: usize, line_delim: u8) -> Self {
        let regular = file
            .as_ref()
            .is_some_and(|f| matches!(fsh_common::regular_file_metadata(f), Ok(Some(_))));
        Reader {
            file,
            grow: PipeGrow::default(),
            regular,
            buf: Vec::new(),
            buf_size,
            pos: 0,
            end: 0,
            lines: MaskFinder::new([line_delim]),
            eof: false,
            err: None,
        }
    }

    /// 読んでいないデータがあるか。無ければ読み込み、入力の終わりかエラーなら偽。
    /// 待つ可能性がある入力では、読む前に `out` を書き出す (エラーはそのまま返す)。
    #[inline]
    pub fn fill(&mut self, out: &mut Out) -> io::Result<bool> {
        if self.pos < self.end {
            return Ok(true);
        }
        self.fill_slow(out)
    }

    #[cold]
    fn fill_slow(&mut self, out: &mut Out) -> io::Result<bool> {
        if self.eof {
            return Ok(false);
        }
        if !self.regular {
            out.flush()?;
        }
        if self.buf.is_empty() {
            self.buf = vec![0; self.buf_size];
        }
        self.pos = 0;
        self.end = 0;
        self.lines.reset();
        let result = match self.file.as_mut() {
            None => Err(fsh_common::is_a_directory()),
            Some(file) => {
                safe_read(file, &mut self.buf).inspect(|&n| self.grow.after_read(file, n))
            }
        };
        match result {
            Ok(0) => self.eof = true,
            Ok(n) => self.end = n,
            Err(e) => {
                self.eof = true;
                self.err = Some(e);
            }
        }
        Ok(self.end > 0)
    }

    /// 読んでいないデータ (空でないことを [`Reader::fill`] で確認してから使う)。
    #[inline]
    pub fn data_mut(&mut self) -> &mut [u8] {
        &mut self.buf[self.pos..self.end]
    }

    /// 読んでいないデータをすべて使った。
    #[inline]
    pub fn consume_all(&mut self) {
        self.pos = self.end;
    }

    /// 行の区切りの直前までを `out` に書き、区切りを読み飛ばす。区切りが無ければ入力の終わり
    /// (かエラー) まで書く。続けて `then` があれば書く。
    #[inline(always)]
    pub fn copy_line(&mut self, out: &mut Out, then: Option<u8>) -> io::Result<()> {
        while !self.copy_buffered_line(out, then)? {
            out.write(&self.buf[self.pos..self.end])?;
            self.pos = self.end;
            if !self.fill(out)? {
                return match then {
                    Some(b) => out.push(b),
                    None => Ok(()),
                };
            }
        }
        Ok(())
    }

    /// 行の区切りまで読み込み済みなら [`Reader::copy_line`] と同じことをして真を返す。
    /// 読み込み済みでなければ何もせずに偽を返す。
    #[inline(always)]
    pub fn copy_buffered_line(&mut self, out: &mut Out, then: Option<u8>) -> io::Result<bool> {
        let start = self.pos;
        let Some(i) = self.lines.find_from(&self.buf[..self.end], start) else {
            return Ok(false);
        };
        self.pos = i + 1;
        match then {
            Some(b) => out.write_range_push(&self.buf, start, i, b)?,
            None => out.write_range(&self.buf, start, i)?,
        }
        Ok(true)
    }

    /// 読み込みエラーを取り出す。
    pub fn take_error(&mut self) -> Option<io::Error> {
        self.err.take()
    }

    /// 入力の終わりの状態を消す (GNU の `clearerr`。端末なら続きを読める)。
    pub fn clear_eof(&mut self) {
        self.eof = false;
        self.err = None;
    }
}

/// 一度にまとめる行の長さの上限。
const SHORT: usize = 32;

/// [`copy_buffered_pairs`] でまとめて書く大きさ。
const PAIRS_BUF: usize = 4096;

/// 2 つの入力の対応する行を並べて `out` に書く。短い行が続く間だけ進め、どちらかの行が
/// 長いか読み込み済みでなければ、その組の手前で終わる (残りは
/// [`Reader::copy_buffered_line`] で書く)。`ends` はそれぞれの行の後ろに書くバイト。
///
/// 短い行では、行ごとに `out` の状態を読み書きする時間が大半を占めるため、手元のバッファに
/// ローカル変数だけで組み立てる。
#[inline(never)]
pub fn copy_buffered_pairs(
    a: &mut Reader,
    b: &mut Reader,
    ends: [u8; 2],
    out: &mut Out,
) -> io::Result<()> {
    let (da, db) = (&a.buf[..a.end], &b.buf[..b.end]);
    let (mut la, mut lb) = (a.lines.clone(), b.lines.clone());
    let (mut pa, mut pb) = (a.pos, b.pos);
    let mut buf = [0u8; PAIRS_BUF];
    let mut len = 0;
    while let (Some(ea), Some(eb)) = (la.find_from(da, pa), lb.find_from(db, pb)) {
        let (na, nb) = (ea - pa, eb - pb);
        if na > SHORT || nb > SHORT {
            break;
        }
        // 行の長さによらず固定長で写し、行の長さだけ進める
        let (Some(sa), Some(sb)) = (da.get(pa..pa + SHORT), db.get(pb..pb + SHORT)) else {
            break;
        };
        if len > PAIRS_BUF - 2 * (SHORT + 1) {
            out.write(&buf[..len])?;
            len = 0;
        }
        buf[len..len + SHORT].copy_from_slice(sa);
        buf[len + na] = ends[0];
        len += na + 1;
        buf[len..len + SHORT].copy_from_slice(sb);
        buf[len + nb] = ends[1];
        len += nb + 1;
        (pa, pb) = (ea + 1, eb + 1);
    }
    out.write(&buf[..len])?;
    (a.pos, a.lines) = (pa, la);
    (b.pos, b.lines) = (pb, lb);
    Ok(())
}
