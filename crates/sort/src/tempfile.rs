//! 一時ファイル (外部マージ用) と `--compress-program` による圧縮。
//!
//! 一時ファイルは、他の利用者が読めないモード 0600 と乱数の名前で作り
//! ([`fsh_common::tempname`]。GNU の `mkostemp` と同じ)、直後に削除する (Windows では閉じたときに
//! 削除されるように開く)。開いたままの記述子から読み書きする。作成から削除までは終了させる
//! シグナルを止めるので、シグナルを受けてもファイルが残らない。GNU は名前を記録しておき、終了時や
//! シグナルの受信時に削除する。
//!
//! ただし、開いたままの一時ファイルが記述子の上限から決めた数に達したら、それ以降の
//! 一時ファイルは名前を残して書き終えたら閉じ、読むときに名前で開き直す (GNU と同じ)。
//! これらは使い終わったときか、終了させるシグナルを受けたときに削除する ([`crate::cleanup`])。

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use fsh_common::io_error_message;
use fsh_common::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::tempname;

use crate::cleanup::{critical, Spill};
use crate::input::{die, Failure};

/// 一時ファイルを作るディレクトリ (`-T`。複数なら順番に使う) と圧縮プログラム。
pub struct TempFactory {
    dirs: Vec<OsString>,
    next: AtomicUsize,
    compress: Option<OsString>,
    utf8: bool,
    /// 開いたままにしておく一時ファイルの数の上限 (最初に作るときに調べる) と、いま開いている数。
    max_open: OnceLock<usize>,
    open: Arc<AtomicUsize>,
}

/// 書き終えた一時ファイル。
pub struct Temp {
    /// 開いたままの記述子 (`None` なら閉じてあり、`spill` の名前で開き直す)。
    file: Option<File>,
    name: OsString,
    compressed: bool,
    _slot: Option<OpenSlot>,
    spill: Option<Spill>,
}

impl Temp {
    /// 作ったときの名前 (エラーメッセージに使う)。
    pub fn name(&self) -> &OsStr {
        &self.name
    }

    /// 圧縮してあるか。
    pub fn compressed(&self) -> bool {
        self.compressed
    }

    /// 閉じてあり、名前で開き直せるか。
    pub fn is_closed(&self) -> bool {
        self.file.is_none()
    }
}

/// 開いたままの一時ファイルの数え上げ (なくなったら数を減らす)。
struct OpenSlot(Arc<AtomicUsize>);

impl Drop for OpenSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// 作っただけで書き込みを始めていない一時ファイル。
pub struct Reserved {
    file: File,
    name: OsString,
    /// 作ったディレクトリ (`-T` の何番目か)。
    dir: usize,
    spill: Option<Spill>,
}

/// 書き込み中の一時ファイル。
pub struct TempWriter {
    name: OsString,
    sink: Sink,
    spill: Option<Spill>,
}

enum Sink {
    Plain(BufWriter<File>),
    Compress {
        file: File,
        stdin: BufWriter<ChildStdin>,
        child: Child,
    },
}

/// 書き込み用のバッファの大きさ。
const WRITE_BUF: usize = 1 << 20;

/// 書き込み用のバッファの大きさを決める。並べ替えた行を持ったまま一時ファイルを作るので、
/// メモリの上限が厳しくて `WRITE_BUF` を確保できなければ小さくする (中断しない)。
fn write_buf_size() -> usize {
    let mut size = WRITE_BUF;
    while size > fsh_common::OUT_BUF_SIZE && Vec::<u8>::new().try_reserve_exact(size).is_err() {
        size /= 2;
    }
    size
}

/// 一時ファイルの名前 (`DIR/sortXXXXXX`)。Unix では GNU と同じく `DIR` の後に必ず `/` を付ける
/// (空の `DIR` はルートディレクトリになる)。
fn temp_path(dir: &OsStr, random: &str) -> PathBuf {
    if cfg!(unix) {
        let mut path = dir.to_owned();
        path.push("/sort");
        path.push(random);
        path.into()
    } else {
        Path::new(dir).join(format!("sort{random}"))
    }
}

impl TempFactory {
    pub fn new(dirs: Vec<OsString>, compress: Option<OsString>, utf8: bool) -> TempFactory {
        TempFactory {
            dirs,
            next: AtomicUsize::new(0),
            compress,
            utf8,
            max_open: OnceLock::new(),
            open: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// 一時ファイルを作る (GNU の `create_temp_file`)。`keep` なら名前を残す (書き終えたら閉じる)。
    fn create_file(&self, keep: bool) -> Result<Reserved, Failure> {
        let i = self.next.fetch_add(1, Ordering::Relaxed) % self.dirs.len();
        let dir = &self.dirs[i];
        // 作成と、削除または記録の間にシグナルで終了してファイルが残らないようにする
        critical(|| {
            tempname::with_random_name(6, |x| {
                let path = temp_path(dir, x);
                let file = tempname::create_new(&path, !keep)?;
                // 削除できなければ、名前を残したものとして扱う (使い終わったときにもう一度試す)
                let named = keep || (cfg!(not(windows)) && std::fs::remove_file(&path).is_err());
                let name = path.clone().into_os_string();
                Ok(Reserved {
                    file,
                    name,
                    dir: i,
                    spill: named.then(|| Spill::register(path, self.utf8)),
                })
            })
        })
        .map_err(|e| {
            Failure::fatal(format!(
                "cannot create temporary file in {}: {}",
                shell_quote_os(dir, Style::Always, self.utf8),
                io_error_message(&e)
            ))
        })
    }

    /// 一時ファイルを作って書き込みを始める。
    pub fn create(&self) -> Result<TempWriter, Failure> {
        let reserved = self.reserve()?;
        self.start(reserved)
    }

    /// 書き込みを始めずに一時ファイルだけを作る (記述子を確保しておく)。
    pub fn reserve(&self) -> Result<Reserved, Failure> {
        let max_open = *self.max_open.get_or_init(crate::sys::max_open_temps);
        let keep = self.open.load(Ordering::Relaxed) >= max_open;
        self.create_file(keep)
    }

    /// 作っておいた一時ファイルに書き込みを始める。
    pub fn start(&self, reserved: Reserved) -> Result<TempWriter, Failure> {
        let Reserved {
            file,
            name,
            dir,
            spill,
        } = reserved;
        match &self.compress {
            Some(prog) => {
                // 記述子を複製できなければ、圧縮プログラムを起動できないときと同じく
                // 圧縮せずに書く (GNU は複製せずに起動するので、ここでは失敗しない)。
                // 記述子不足以外のエラーは、作れなかったものとして報告する
                let out = match file.try_clone() {
                    Ok(out) => out,
                    Err(e) if crate::input::too_many_files(&e) => {
                        return Ok(TempWriter {
                            name,
                            sink: Sink::Plain(BufWriter::with_capacity(write_buf_size(), file)),
                            spill,
                        });
                    }
                    Err(e) => {
                        return Err(Failure::fatal(format!(
                            "cannot create temporary file in {}: {}",
                            shell_quote_os(&self.dirs[dir], Style::Always, self.utf8),
                            io_error_message(&e)
                        )))
                    }
                };
                let Some(mut child) =
                    self.spawn(Command::new(prog).stdin(Stdio::Piped).stdout(out))?
                else {
                    // 記述子が足りずに起動できなければ圧縮せずに書く (GNU と同じ)
                    return Ok(TempWriter {
                        name,
                        sink: Sink::Plain(BufWriter::with_capacity(write_buf_size(), file)),
                        spill,
                    });
                };
                let stdin = child.stdin.take().expect("標準入力をパイプにした");
                Ok(TempWriter {
                    name,
                    sink: Sink::Compress {
                        file,
                        stdin: BufWriter::with_capacity(write_buf_size(), stdin),
                        child,
                    },
                    spill,
                })
            }
            None => Ok(TempWriter {
                name,
                sink: Sink::Plain(BufWriter::with_capacity(write_buf_size(), file)),
                spill,
            }),
        }
    }

    /// 圧縮プログラムを起動する。記述子が足りなければ `Ok(None)` (GNU の `pipe_fork` の失敗と
    /// 同じく、呼び出し元は圧縮せずに続けるか、開けなかったものとして扱う)。
    fn spawn(&self, cmd: &mut Command) -> Result<Option<Child>, Failure> {
        // 起動時に閉じていた標準エラー出力は、GNU と同じく閉じたまま子に渡す
        // (標準入力・標準出力は呼び出し側がパイプかファイルに付け替える)
        match cmd.close_in_child(&[2]).spawn() {
            Ok(child) => Ok(Some(child)),
            Err(e) if crate::input::too_many_files(&e) => Ok(None),
            Err(e) => {
                let errno = e.raw_os_error().unwrap_or(0);
                fsh_common::closeout::write_stderr(
                    format!("couldn't execute compress program: errno {errno}\n").as_bytes(),
                );
                Err(self.abnormal())
            }
        }
    }

    /// 圧縮プログラムの終了を待てなかった (GNU の `reap`)。
    fn wait_failure(&self, e: &io::Error) -> Failure {
        let prog = self.compress.as_deref().unwrap_or_default();
        Failure::fatal(format!(
            "waiting for {} [-d]: {}",
            shell_quote_os(prog, Style::Always, self.utf8),
            io_error_message(e)
        ))
    }

    fn abnormal(&self) -> Failure {
        let prog = self.compress.as_deref().unwrap_or_default();
        Failure::fatal(format!(
            "{} [-d] terminated abnormally",
            shell_quote_os(prog, Style::Always, self.utf8)
        ))
    }

    /// 開いたままの一時ファイルを読む (記述子をそのまま使う)。
    pub fn open(&self, temp: Temp) -> Result<Box<dyn Read + Send>, Failure> {
        let Temp {
            file,
            name,
            compressed,
            _slot,
            ..
        } = temp;
        let mut f = file.expect("閉じた一時ファイルは reopen で開く");
        f.seek(SeekFrom::Start(0))
            .map_err(|e| die("read failed", Some(&name), &e, self.utf8))?;
        // 読み終えて閉じるまで、開いている一時ファイルとして数える
        let inner = self.reader(f, compressed)?.ok_or_else(|| {
            crate::input::die(
                "open failed",
                Some(&name),
                &io::Error::from_raw_os_error(crate::input::too_many_files_errno()),
                self.utf8,
            )
        })?;
        Ok(Box::new(Counted { inner, _slot }))
    }

    /// 閉じた一時ファイルを名前で開き直す (エラーは呼び出し元で表示する)。
    pub fn reopen(&self, temp: &Temp) -> io::Result<File> {
        let spill = temp.spill.as_ref();
        File::open(spill.expect("閉じた一時ファイルには名前がある").path())
    }

    /// 一時ファイルの内容を読む (圧縮してあれば展開する)。記述子が足りずに展開する
    /// プログラムを起動できなければ `Ok(None)`。
    pub fn reader(
        &self,
        f: File,
        compressed: bool,
    ) -> Result<Option<Box<dyn Read + Send>>, Failure> {
        if !compressed {
            return Ok(Some(Box::new(f)));
        }
        let prog = self.compress.clone().unwrap_or_default();
        let Some(mut child) =
            self.spawn(Command::new(&prog).arg("-d").stdin(f).stdout(Stdio::Piped))?
        else {
            return Ok(None);
        };
        let stdout = child.stdout.take().expect("標準出力をパイプにした");
        Ok(Some(Box::new(Decompress {
            stdout,
            child,
            abnormal: format!(
                "{} [-d] terminated abnormally",
                shell_quote_os(&prog, Style::Always, self.utf8)
            ),
        })))
    }

    /// 書き終えた一時ファイル。名前を残したものは閉じ、そうでなければ開いたまま数える。
    fn finished(
        &self,
        file: File,
        name: OsString,
        compressed: bool,
        spill: Option<Spill>,
    ) -> Result<Temp, Failure> {
        if spill.is_some() {
            fsh_common::close_file(file)
                .map_err(|e| die("close failed", Some(&name), &e, self.utf8))?;
            return Ok(Temp {
                file: None,
                name,
                compressed,
                _slot: None,
                spill,
            });
        }
        self.open.fetch_add(1, Ordering::Relaxed);
        Ok(Temp {
            file: Some(file),
            name,
            compressed,
            _slot: Some(OpenSlot(Arc::clone(&self.open))),
            spill: None,
        })
    }
}

/// 開いている一時ファイルとして数えたまま読む。
struct Counted {
    inner: Box<dyn Read + Send>,
    _slot: Option<OpenSlot>,
}

impl Read for Counted {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

/// 展開するプログラムの出力。終わりで終了状態を確かめる。
struct Decompress {
    stdout: ChildStdout,
    child: Child,
    abnormal: String,
}

impl Read for Decompress {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.stdout.read(buf)?;
        if n == 0 && !buf.is_empty() {
            let status = self.child.wait()?;
            if !status.success() {
                return Err(io::Error::other(AbnormalExit(self.abnormal.clone())));
            }
        }
        Ok(n)
    }
}

/// 圧縮プログラムが異常終了した (エラーの表示は `sort: MSG` だけにする)。
#[derive(Debug)]
pub struct AbnormalExit(pub String);

impl std::fmt::Display for AbnormalExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AbnormalExit {}

impl Write for TempWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.sink {
            Sink::Plain(w) => w.write(buf),
            Sink::Compress { stdin, .. } => stdin.write(buf),
        }
    }

    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        match &mut self.sink {
            Sink::Plain(w) => w.write_all(buf),
            Sink::Compress { stdin, .. } => stdin.write_all(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.sink {
            Sink::Plain(w) => w.flush(),
            Sink::Compress { stdin, .. } => stdin.flush(),
        }
    }
}

impl TempWriter {
    pub fn name(&self) -> &OsStr {
        &self.name
    }

    /// 書き込みを終える。
    pub fn finish(self, factory: &TempFactory) -> Result<Temp, Failure> {
        let TempWriter { name, sink, spill } = self;
        match sink {
            Sink::Plain(w) => {
                let file = w
                    .into_inner()
                    .map_err(|e| die("write failed", Some(&name), e.error(), factory.utf8))?;
                // GNU は書き終えると閉じ (fclose)、そこで分かった失敗を報告する。開いたまま使う
                // ファイルでも同じ時点で確かめる (閉じるファイルは finished が確かめる)
                if spill.is_none() {
                    fsh_common::check_written(&file)
                        .map_err(|e| die("close failed", Some(&name), &e, factory.utf8))?;
                }
                factory.finished(file, name, false, spill)
            }
            Sink::Compress {
                file,
                stdin,
                mut child,
            } => {
                let flushed = stdin.into_inner().map(drop);
                let status = child.wait().map_err(|e| factory.wait_failure(&e))?;
                if flushed.is_err() || !status.success() {
                    return Err(factory.abnormal());
                }
                factory.finished(file, name, true, spill)
            }
        }
    }
}
