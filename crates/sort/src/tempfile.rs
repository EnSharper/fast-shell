//! 一時ファイル (外部マージ用) と `--compress-program` による圧縮。
//!
//! 一時ファイルは作った直後に削除する (Windows では閉じたときに削除されるように開く)。
//! 開いたままの記述子から読み書きするので、終了のしかた (シグナル等) によらず
//! ファイルが残らない。GNU は名前を記録しておき、終了時やシグナルの受信時に削除する。

use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use fsh_common::io_error_message;
use fsh_common::quote::{shell_quote_os, Style};

use crate::input::Failure;

/// 一時ファイルを作るディレクトリ (`-T`。複数なら順番に使う) と圧縮プログラム。
pub struct TempFactory {
    dirs: Vec<OsString>,
    next: AtomicUsize,
    counter: AtomicU64,
    compress: Option<OsString>,
    utf8: bool,
}

/// 書き終えた一時ファイル。
pub struct Temp {
    file: File,
    name: OsString,
    compressed: bool,
}

impl Temp {
    /// 作ったときの名前 (エラーメッセージに使う。ファイル自体は削除済み)。
    pub fn name(&self) -> &OsStr {
        &self.name
    }
}

/// 作っただけで書き込みを始めていない一時ファイル。
pub struct Reserved {
    file: File,
    name: OsString,
    /// 作ったディレクトリ (`-T` の何番目か)。
    dir: usize,
}

/// 書き込み中の一時ファイル。
pub struct TempWriter {
    name: OsString,
    sink: Sink,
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

impl TempFactory {
    pub fn new(dirs: Vec<OsString>, compress: Option<OsString>, utf8: bool) -> TempFactory {
        TempFactory {
            dirs,
            next: AtomicUsize::new(0),
            counter: AtomicU64::new(0),
            compress,
            utf8,
        }
    }

    fn create_file(&self) -> Result<(File, OsString, usize), Failure> {
        let i = self.next.fetch_add(1, Ordering::Relaxed) % self.dirs.len();
        let dir = &self.dirs[i];
        let mut attempt = 0u32;
        loop {
            let n = self.counter.fetch_add(1, Ordering::Relaxed);
            let seed = u64::from(std::process::id())
                .wrapping_mul(0x9e37_79b9_7f4a_7c15)
                .wrapping_add(n.wrapping_mul(0xbf58_476d_1ce4_e5b9))
                .wrapping_add(u64::from(attempt).wrapping_mul(0x94d0_49bb_1331_11eb));
            let mut name = String::from("sort");
            let mut v = seed ^ (seed >> 29);
            for _ in 0..6 {
                const CHARS: &[u8] =
                    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
                name.push(char::from(CHARS[(v % 62) as usize]));
                v /= 62;
            }
            let path = PathBuf::from(dir).join(name);
            let mut opts = OpenOptions::new();
            opts.read(true).write(true).create_new(true);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                // FILE_FLAG_DELETE_ON_CLOSE
                opts.custom_flags(0x0400_0000);
            }
            match opts.open(&path) {
                Ok(f) => {
                    #[cfg(not(windows))]
                    let _ = std::fs::remove_file(&path);
                    return Ok((f, path.into_os_string(), i));
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempt < 100 => {
                    attempt += 1;
                }
                Err(e) => {
                    return Err(Failure::fatal(format!(
                        "cannot create temporary file in {}: {}",
                        shell_quote_os(dir, Style::Always, self.utf8),
                        io_error_message(&e)
                    )))
                }
            }
        }
    }

    /// 一時ファイルを作って書き込みを始める。
    pub fn create(&self) -> Result<TempWriter, Failure> {
        let reserved = self.reserve()?;
        self.start(reserved)
    }

    /// 書き込みを始めずに一時ファイルだけを作る (記述子を確保しておく)。
    pub fn reserve(&self) -> Result<Reserved, Failure> {
        let (file, name, dir) = self.create_file()?;
        Ok(Reserved { file, name, dir })
    }

    /// 作っておいた一時ファイルに書き込みを始める。
    pub fn start(&self, reserved: Reserved) -> Result<TempWriter, Failure> {
        let Reserved { file, name, dir } = reserved;
        match &self.compress {
            Some(prog) => {
                // 記述子を複製できない (EMFILE 等) 場合も、作れなかったものとして報告する
                let out = file.try_clone().map_err(|e| {
                    Failure::fatal(format!(
                        "cannot create temporary file in {}: {}",
                        shell_quote_os(&self.dirs[dir], Style::Always, self.utf8),
                        io_error_message(&e)
                    ))
                })?;
                let mut child = self.spawn(Command::new(prog).stdin(Stdio::piped()).stdout(out))?;
                let stdin = child.stdin.take().expect("標準入力をパイプにした");
                Ok(TempWriter {
                    name,
                    sink: Sink::Compress {
                        file,
                        stdin: BufWriter::with_capacity(WRITE_BUF, stdin),
                        child,
                    },
                })
            }
            None => Ok(TempWriter {
                name,
                sink: Sink::Plain(BufWriter::with_capacity(WRITE_BUF, file)),
            }),
        }
    }

    fn io_failure(&self, e: &io::Error) -> Failure {
        Failure::fatal(io_error_message(e))
    }

    fn spawn(&self, cmd: &mut Command) -> Result<Child, Failure> {
        cmd.spawn().map_err(|e| {
            let errno = e.raw_os_error().unwrap_or(0);
            let _ = writeln!(
                io::stderr(),
                "couldn't execute compress program: errno {errno}"
            );
            self.abnormal()
        })
    }

    fn abnormal(&self) -> Failure {
        let prog = self.compress.as_deref().unwrap_or_default();
        Failure::fatal(format!(
            "{} [-d] terminated abnormally",
            shell_quote_os(prog, Style::Always, self.utf8)
        ))
    }

    /// 書き終えた一時ファイルを読む。
    pub fn open(&self, temp: Temp) -> Result<Box<dyn Read + Send>, Failure> {
        let mut f = temp.file;
        f.seek(SeekFrom::Start(0))
            .map_err(|e| self.io_failure(&e))?;
        if !temp.compressed {
            return Ok(Box::new(f));
        }
        let prog = self.compress.clone().unwrap_or_default();
        let mut child = self.spawn(
            Command::new(&prog)
                .arg("-d")
                .stdin(f)
                .stdout(Stdio::piped()),
        )?;
        let stdout = child.stdout.take().expect("標準出力をパイプにした");
        Ok(Box::new(Decompress {
            stdout,
            child,
            abnormal: format!(
                "{} [-d] terminated abnormally",
                shell_quote_os(&prog, Style::Always, self.utf8)
            ),
        }))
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
        match self.sink {
            Sink::Plain(w) => {
                let file = w.into_inner().map_err(|e| factory.io_failure(e.error()))?;
                Ok(Temp {
                    file,
                    name: self.name,
                    compressed: false,
                })
            }
            Sink::Compress {
                file,
                stdin,
                mut child,
            } => {
                let flushed = stdin.into_inner().map(drop);
                let status = child.wait().map_err(|e| factory.io_failure(&e))?;
                if flushed.is_err() || !status.success() {
                    return Err(factory.abnormal());
                }
                Ok(Temp {
                    file,
                    name: self.name,
                    compressed: true,
                })
            }
        }
    }
}
