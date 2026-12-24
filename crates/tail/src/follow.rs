//! ファイルごとの処理と追従 (GNU の `tail_file` / `recheck` / `tail_forever`)。
//!
//! 追従はポーリング (`-s` の間隔で `fstat` して大きさ・更新時刻の変化を調べる) で行う。
//! Linux では先に inotify を試し ([`crate::inotify`])、使えない場合にこちらへ切り替える
//! (GNU と同じ)。

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, SeekFrom};
use std::path::Path;
use std::time::{Duration, SystemTime};

use fsh_common::io_error_message;
use fsh_common::InFile;

use crate::args::FollowMode;
use crate::output::{Fatal, Limit, Out};
use crate::sys::{self, Kind, Stat};
use crate::tail::{self, xlseek, Params};

/// 追従の設定。
#[derive(Clone, Debug)]
pub struct Follow {
    pub forever: bool,
    pub mode: FollowMode,
    /// `--retry`。
    pub reopen: bool,
    pub max_unchanged_stats: u64,
    pub pid: u32,
    pub sleep_interval: f64,
    pub print_headers: bool,
    pub disable_inotify: bool,
    /// 出力先がパイプで、読み手の終了を監視するか。
    pub monitor_output: bool,
}

/// 1 つの入力の状態 (GNU の `struct File_spec`)。
pub struct FileSpec {
    /// 指定された名前 (`-` は標準入力)。
    pub name: &'static OsStr,
    /// 表示用の名前 (`-` なら `standard input`)。
    pub pretty: &'static OsStr,
    /// 開いているファイル (GNU の `fd`。閉じていれば `None`)。
    pub file: Option<InFile>,
    /// `file` を開き直したり閉じたりするたびに増える番号 (記述子が変わったかの判定用)。
    pub generation: u64,
    pub size: u64,
    pub mtime: Option<SystemTime>,
    pub dev: u64,
    pub ino: u64,
    pub mode: u32,
    pub kind: Kind,
    /// 二度と調べない。
    pub ignore: bool,
    pub remote: bool,
    pub tailable: bool,
    /// 最後に調べたときのエラー番号 (0 は正常、-1 は種類等の問題)。
    pub errnum: i32,
    /// 1: ブロッキング、0: 非ブロッキング、-1: 不明。
    pub blocking: i8,
    pub n_unchanged_stats: u64,
    #[cfg(target_os = "linux")]
    pub wd: i32,
    #[cfg(target_os = "linux")]
    pub parent_wd: i32,
    #[cfg(target_os = "linux")]
    pub basename_start: usize,
}

impl FileSpec {
    pub fn new(name: &'static OsStr) -> Self {
        let pretty = if name == "-" {
            OsStr::new("standard input")
        } else {
            name
        };
        FileSpec {
            name,
            pretty,
            file: None,
            generation: 0,
            size: 0,
            mtime: None,
            dev: 0,
            ino: 0,
            mode: 0,
            kind: Kind::Other,
            ignore: false,
            remote: false,
            tailable: false,
            errnum: 0,
            blocking: -1,
            n_unchanged_stats: 0,
            #[cfg(target_os = "linux")]
            wd: -1,
            #[cfg(target_os = "linux")]
            parent_wd: -1,
            #[cfg(target_os = "linux")]
            basename_start: 0,
        }
    }

    pub fn is_stdin(&self) -> bool {
        self.name == "-"
    }

    pub fn path(&self) -> &Path {
        Path::new(self.name)
    }

    /// ファイルを閉じる。
    pub fn close(&mut self) {
        self.file = None;
        self.generation += 1;
    }

    /// 開いたファイルを記録する (GNU の `record_open_fd`)。
    fn record_open(&mut self, file: InFile, size: u64, st: &Stat, blocking: i8) {
        self.file = Some(file);
        self.generation += 1;
        self.size = size;
        self.mtime = st.mtime;
        self.dev = st.dev;
        self.ino = st.ino;
        self.mode = st.mode;
        self.kind = st.kind;
        self.blocking = blocking;
        self.n_unchanged_stats = 0;
        self.ignore = false;
    }
}

/// `io::Error` の OS のエラー番号 (無ければ不明な番号)。
pub fn errno_of(err: &io::Error) -> i32 {
    err.raw_os_error().unwrap_or(i32::MAX)
}

/// 入力を開く (標準入力は fd 0 をそのまま使い、閉じない)。
fn open_input(f: &FileSpec, nonblocking: bool) -> io::Result<InFile> {
    if f.is_stdin() {
        fsh_common::stdin_file()
    } else {
        sys::open(f.path(), nonblocking).map(InFile::from)
    }
}

/// Windows ではディレクトリを開くとアクセス拒否になる。Unix と同じ結果にするための判定。
fn is_directory_open_error(err: &io::Error, f: &FileSpec) -> bool {
    cfg!(windows)
        && !f.is_stdin()
        && err.kind() == io::ErrorKind::PermissionDenied
        && std::fs::metadata(f.path()).is_ok_and(|m| m.is_dir())
}

/// ファイルがネットワーク上にあるか (GNU の `fremote`)。調べられなければ表示して真とする。
pub fn fremote(out: &mut Out, file: &File, pretty: &OsStr) -> Result<bool, Fatal> {
    let (remote, err) = sys::is_remote(file);
    if let Some(e) = err {
        let msg = format!(
            "cannot determine location of {}. reverting to polling: {}",
            out.quoteaf(pretty),
            io_error_message(&e)
        );
        out.error(msg)?;
    }
    Ok(remote)
}

/// 1 つの入力の末尾を出力し、追従するなら状態を記録する (GNU の `tail_file`)。
pub fn tail_file(
    out: &mut Out,
    f: &mut FileSpec,
    n_units: u64,
    p: &Params,
    fl: &Follow,
) -> Result<bool, Fatal> {
    let is_stdin = f.is_stdin();
    let opened = open_input(f, false);
    f.tailable = !(fl.reopen && opened.is_err());
    let mut file = match opened {
        Ok(file) => file,
        Err(e) if is_directory_open_error(&e, f) => return tail_directory(out, f, fl),
        Err(e) => {
            if fl.forever {
                f.close();
                f.errnum = errno_of(&e);
                f.ignore = !fl.reopen;
                f.ino = 0;
                f.dev = 0;
            }
            let msg = format!(
                "cannot open {} for reading: {}",
                out.quoteaf(f.pretty),
                io_error_message(&e)
            );
            out.error(msg)?;
            return Ok(false);
        }
    };
    if fl.print_headers {
        out.header(f.pretty)?;
    }
    let (mut ok, read_pos) = tail::tail(out, &mut file, f.pretty, n_units, p)?;
    if !fl.forever {
        return Ok(ok);
    }
    f.errnum = if ok { 0 } else { -1 };
    match sys::fstat(&file) {
        Err(e) => {
            ok = false;
            f.errnum = errno_of(&e);
            out.read_error(f.pretty, &e)?;
        }
        Ok(st) if !st.kind.is_tailable() => {
            ok = false;
            f.errnum = -1;
            f.tailable = false;
            f.ignore = !fl.reopen;
            let msg = format!(
                "{}: cannot follow end of this type of file{}",
                out.quotef(f.pretty),
                if f.ignore {
                    "; giving up on this name"
                } else {
                    ""
                }
            );
            out.error(msg)?;
        }
        Ok(st) if ok => {
            // 大きさには fstat の値ではなく読んだ位置を使う (GNU と同じく競合を避ける)
            f.record_open(file, read_pos, &st, if is_stdin { -1 } else { 1 });
            let file = f.file.as_ref().expect("記録した");
            f.remote = fremote(out, file, f.pretty)?;
            return Ok(true);
        }
        Ok(_) => {}
    }
    f.ignore = !fl.reopen;
    f.close();
    Ok(ok)
}

/// Windows でディレクトリを指定された場合 (Unix で読み込みが `EISDIR` になるのと同じ結果にする)。
fn tail_directory(out: &mut Out, f: &mut FileSpec, fl: &Follow) -> Result<bool, Fatal> {
    if fl.print_headers {
        out.header(f.pretty)?;
    }
    let msg = format!("error reading {}: Is a directory", out.quoteaf(f.pretty));
    out.error(msg)?;
    if fl.forever {
        f.errnum = -1;
        f.tailable = false;
        f.ignore = !fl.reopen;
        let msg = format!(
            "{}: cannot follow end of this type of file{}",
            out.quotef(f.pretty),
            if f.ignore {
                "; giving up on this name"
            } else {
                ""
            }
        );
        out.error(msg)?;
        f.close();
    }
    Ok(false)
}

/// 名前を開き直して変化を調べる (GNU の `recheck`)。
pub fn recheck(out: &mut Out, f: &mut FileSpec, blocking: bool, fl: &Follow) -> Result<(), Fatal> {
    let is_stdin = f.is_stdin();
    let was_tailable = f.tailable;
    let prev_errnum = f.errnum;
    let opened = open_input(f, !blocking);
    // Windows ではディレクトリを開けない。Unix (開けて種類で判定する) と同じ結果にする
    let directory = matches!(&opened, Err(e) if is_directory_open_error(e, f));
    f.tailable = !(fl.reopen && opened.is_err() && !directory);

    let mut ok = true;
    let mut new: Option<(InFile, Stat)> = None;
    if !fl.disable_inotify && sys::is_symlink(f.path()) {
        // 通常のファイルがシンボリックリンクに変わった場合 (inotify ではリンクを扱わない)
        ok = false;
        f.errnum = -1;
        f.ignore = true;
        let msg = format!(
            "{} has been replaced with an untailable symbolic link",
            out.quoteaf(f.pretty)
        );
        out.error(msg)?;
    } else {
        let probed = if directory {
            None
        } else {
            Some(opened.and_then(|file| sys::fstat(&file).map(|st| (file, st))))
        };
        match probed {
            None => ok = untailable(out, f, was_tailable, prev_errnum, fl)?,
            Some(Err(e)) => {
                ok = false;
                f.errnum = errno_of(&e);
                if !f.tailable {
                    if was_tailable {
                        let msg = format!(
                            "{} has become inaccessible: {}",
                            out.quoteaf(f.pretty),
                            io_error_message(&e)
                        );
                        out.error(msg)?;
                    }
                } else if prev_errnum != f.errnum {
                    let msg = format!("{}: {}", out.quotef(f.pretty), io_error_message(&e));
                    out.error(msg)?;
                }
            }
            Some(Ok((file, st))) => {
                if !st.kind.is_tailable() {
                    ok = untailable(out, f, was_tailable, prev_errnum, fl)?;
                } else {
                    f.remote = fremote(out, &file, f.pretty)?;
                    if f.remote && !fl.disable_inotify {
                        ok = false;
                        f.errnum = -1;
                        let msg = format!(
                            "{} has been replaced with an untailable remote file",
                            out.quoteaf(f.pretty)
                        );
                        out.error(msg)?;
                        f.ignore = true;
                        f.remote = true;
                    } else {
                        f.errnum = 0;
                    }
                }
                new = Some((file, st));
            }
        }
    }

    let mut new_file = false;
    if !ok {
        f.close();
    } else if prev_errnum != 0 && !sys::is_enoent(prev_errnum) {
        new_file = true;
        out.error(format!("{} has become accessible", out.quoteaf(f.pretty)))?;
    } else if f.file.is_none() {
        // 前回は無かったので、inode が同じでも新しいファイルとして扱う
        new_file = true;
        out.error(format!(
            "{} has appeared;  following new file",
            out.quoteaf(f.pretty)
        ))?;
    } else if new
        .as_ref()
        .is_some_and(|(_, st)| st.ino != f.ino || st.dev != f.dev)
    {
        // ログの切り替え等で置き換えられた: 新しいファイルを追う
        new_file = true;
        out.error(format!(
            "{} has been replaced;  following new file",
            out.quoteaf(f.pretty)
        ))?;
        f.close();
    }

    if new_file {
        let (file, st) = new.expect("正常に開けた");
        f.record_open(file, 0, &st, if is_stdin { -1 } else { i8::from(blocking) });
        if st.is_regular() {
            let file = f.file.as_mut().expect("記録した");
            xlseek(out, file, SeekFrom::Start(0), f.pretty)?;
        }
    }
    Ok(())
}

/// `recheck` で名前が tail で扱えない種類 (ディレクトリ等) に置き換わっていた場合。
/// 常に `Ok(false)` (正常に開けなかった) を返す。
fn untailable(
    out: &mut Out,
    f: &mut FileSpec,
    was_tailable: bool,
    prev_errnum: i32,
    fl: &Follow,
) -> Result<bool, Fatal> {
    f.errnum = -1;
    f.tailable = false;
    f.ignore = !(fl.reopen && fl.mode == FollowMode::Name);
    if was_tailable || prev_errnum != f.errnum {
        let msg = format!(
            "{} has been replaced with an untailable file{}",
            out.quoteaf(f.pretty),
            if f.ignore {
                "; giving up on this name"
            } else {
                ""
            }
        );
        out.error(msg)?;
    }
    Ok(false)
}

/// 調べ続ける入力が残っているか (GNU の `any_live_files`)。
pub fn any_live_files(specs: &[FileSpec], fl: &Follow) -> bool {
    // inotify では無視の印が付いたファイルも後で作り直される可能性があるため、
    // -F では常に生きているとみなす
    if fl.reopen && fl.mode == FollowMode::Name {
        return true;
    }
    specs
        .iter()
        .any(|f| f.file.is_some() || (!f.ignore && fl.reopen))
}

/// 標準入力として指定されたパイプを追従の対象から外し、残りの数を返す
/// (GNU の `ignore_fifo_and_pipe`)。
pub fn ignore_fifo_and_pipe(specs: &mut [FileSpec]) -> usize {
    let mut viable = 0;
    for f in specs {
        if f.is_stdin() && !f.ignore && f.file.is_some() && f.kind == Kind::Fifo {
            f.close();
            f.ignore = true;
        } else {
            viable += 1;
        }
    }
    viable
}

/// 秒数を `Duration` にする (大きすぎる値は最大値にする)。
pub fn duration_from_secs(secs: f64) -> Duration {
    Duration::try_from_secs_f64(secs).unwrap_or(Duration::MAX)
}

/// ポーリングで追従する (GNU の `tail_forever`)。
pub fn tail_forever(out: &mut Out, specs: &mut [FileSpec], fl: &Follow) -> Result<(), Fatal> {
    let n_files = specs.len();
    // 1 つの非通常ファイルをファイル記述子で追う場合はブロッキングで読む
    let blocking = fl.pid == 0
        && fl.mode == FollowMode::Descriptor
        && n_files == 1
        && specs[0].file.is_some()
        && specs[0].kind != Kind::Regular;
    let mut last = n_files - 1;
    let mut writer_is_dead = false;

    loop {
        let mut any_input = false;
        for (i, f) in specs.iter_mut().enumerate() {
            if f.ignore {
                continue;
            }
            if f.file.is_none() {
                recheck(out, f, blocking, fl)?;
                continue;
            }
            let generation = f.generation;
            let kind = f.kind;

            if f.blocking != i8::from(blocking) {
                // GNU と同じく O_NONBLOCK を付けることはあっても外すことはしない
                let r = if blocking {
                    Ok(())
                } else {
                    sys::set_nonblocking(f.file.as_ref().expect("開いている"))
                };
                match r {
                    Ok(()) => f.blocking = i8::from(blocking),
                    // 追記のみの属性を持つファイルでは変更できない
                    Err(e) if kind == Kind::Regular && sys::is_eperm(&e) => {}
                    Err(e) => {
                        let msg = format!(
                            "{}: cannot change nonblocking mode: {}",
                            out.quotef(f.pretty),
                            io_error_message(&e)
                        );
                        out.error(msg)?;
                        return Err(Fatal::Exit(1));
                    }
                }
            }

            let mut read_unchanged = false;
            let mut stats = None;
            if f.blocking == 0 {
                let st = match sys::fstat(f.file.as_ref().expect("開いている")) {
                    Ok(st) => st,
                    Err(e) => {
                        f.close();
                        f.errnum = errno_of(&e);
                        let msg = format!("{}: {}", out.quotef(f.pretty), io_error_message(&e));
                        out.error(msg)?;
                        continue;
                    }
                };
                if f.mode == st.mode
                    && (st.kind != Kind::Regular || f.size == st.size)
                    && f.mtime == st.mtime
                {
                    let unchanged = f.n_unchanged_stats;
                    f.n_unchanged_stats += 1;
                    if fl.max_unchanged_stats <= unchanged && fl.mode == FollowMode::Name {
                        let b = f.blocking != 0;
                        recheck(out, f, b, fl)?;
                        f.n_unchanged_stats = 0;
                    }
                    if generation != f.generation || st.kind == Kind::Regular || 1 < n_files {
                        continue;
                    }
                    read_unchanged = true;
                }

                // 変化があった: 読めるだけ読む
                f.mtime = st.mtime;
                f.mode = st.mode;
                f.kind = st.kind;
                if !read_unchanged {
                    f.n_unchanged_stats = 0;
                }
                // 大きさが減っていれば切り詰められたとみなし、先頭から読み直す
                // (切り詰めた後に元以上の大きさまで書かれた場合は検出できない。GNU と同じ)
                if kind == Kind::Regular && st.size < f.size {
                    out.error(format!("{}: file truncated", out.quotef(f.pretty)))?;
                    let file = f.file.as_mut().expect("開いている");
                    xlseek(out, file, SeekFrom::Start(0), f.pretty)?;
                    f.size = 0;
                }
                if i != last {
                    if fl.print_headers {
                        out.header(f.pretty)?;
                    }
                    last = i;
                }
                stats = Some(st);
            }

            // ネットワーク上のファイルは fstat の大きさまでしか読まない (GNU と同じ)
            let limit = if f.blocking != 0 {
                Limit::OneBuffer
            } else if kind == Kind::Regular && f.remote {
                let st_size = stats.map_or(0, |s| s.size);
                if st_size >= f.size {
                    Limit::Bytes(st_size - f.size)
                } else {
                    Limit::ToEof
                }
            } else {
                Limit::ToEof
            };
            let pretty = f.pretty;
            let file = f.file.as_mut().expect("開いている");
            let bytes_read = out.dump(file, limit, pretty, None)?;
            if read_unchanged && bytes_read > 0 {
                f.n_unchanged_stats = 0;
            }
            any_input |= bytes_read != 0;
            f.size += bytes_read;
        }

        if !any_live_files(specs, fl) {
            out.error("no files remaining")?;
            break;
        }
        if !any_input || blocking {
            out.flush()?;
        }
        if fl.monitor_output && sys::output_is_broken(out.file()) {
            return Err(Fatal::BrokenPipe);
        }
        if !any_input {
            if writer_is_dead {
                break;
            }
            // 書き手が終了した後も、取りこぼしを防ぐためにもう一度だけ読む
            writer_is_dead = fl.pid != 0 && sys::process_is_dead(fl.pid);
            if !writer_is_dead {
                std::thread::sleep(duration_from_secs(fl.sleep_interval));
            }
        }
    }
    Ok(())
}
