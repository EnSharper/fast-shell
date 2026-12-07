//! `chmod`: ファイルのモード (権限) を変える (GNU coreutils 互換)。
//!
//! 起動時間を短くするため、Rust の標準の起動処理 (`lang_start`) を省いて `#![no_main]` で
//! C の `main` を直接定義する (`true` と同じ。理由は true の README を参照)。
//!
//! 1 つのファイルの処理 ([`Chmod::visit`]。GNU の `process_file`) はプラットフォームに
//! 依存しない。ディレクトリの走査 (GNU の fts) は [`fsh_common::fts`] で行い、ファイルごとの
//! モードの変更 ([`EntryOps`]) は [`walk`] にある (Unix ではディレクトリの記述子を使った
//! `fchmodat`、Windows では `std::fs`)。

#![cfg_attr(not(test), no_main)]

// `#![no_main]` のとき std が引数を受け取れるのは、glibc の Linux (`.init_array`) と
// Apple (`_NSGetArgv`) と Windows (`GetCommandLineW`) だけ。それ以外の Unix (musl の Linux 等) では
// `args_os()` が黙って空になるため、ビルドを止める
#[cfg(all(
    unix,
    not(target_vendor = "apple"),
    not(all(target_os = "linux", target_env = "gnu"))
))]
compile_error!("#![no_main] で引数を受け取れるのは glibc の Linux・Apple・Windows だけ");

mod args;
#[cfg_attr(unix, path = "walk_unix.rs")]
#[cfg_attr(windows, path = "walk_windows.rs")]
mod walk;

use std::io;

use args::{Command, ModeSpec, Options, Verbosity};
use fsh_common::filemode::{s_isdir, s_islnk, strmode_perms, S_ISGID, S_ISUID, S_ISVTX};
use fsh_common::fts::{self, Action, DevIno, Entry, Follow, Info};
use fsh_common::modechange::{ModeChange, CHMOD_MODE_BITS};
use fsh_common::out::Out;
use fsh_common::quote::{locale_quote_bytes, shell_quote, shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale};

const PROG: &str = "chmod";

const HELP: &str = "\
Usage: chmod [OPTION]... MODE[,MODE]... FILE...
  or:  chmod [OPTION]... OCTAL-MODE FILE...
  or:  chmod [OPTION]... --reference=RFILE FILE...
Change the mode of each FILE to MODE.
With --reference, change the mode of each FILE to that of RFILE.

  -c, --changes          like verbose but report only when a change is made
  -f, --silent, --quiet  suppress most error messages
  -v, --verbose          output a diagnostic for every file processed
      --no-preserve-root  do not treat '/' specially (the default)
      --preserve-root    fail to operate recursively on '/'
      --reference=RFILE  use RFILE's mode instead of specifying MODE values.
                         RFILE is always dereferenced if a symbolic link.
  -R, --recursive        change files and directories recursively
      --help        display this help and exit
      --version     output version information and exit

Each MODE is of the form '[ugoa]*([-+=]([rwxXst]*|[ugo]))+|[-+=][0-7]+'.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    run()
}

/// コマンド本体。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    // 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに続ける
    fsh_common::signal::ignore_sigpipe();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let opts = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(Command::Run(opts)) => opts,
        Ok(Command::Help) => return write_stdout(HELP.as_bytes()),
        Ok(Command::Version) => {
            return write_stdout(
                format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes(),
            )
        }
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    let Some(mut chmod) = Chmod::new(&opts, utf8) else {
        return 1;
    };
    let ok = process_files(&mut chmod, &opts.files);
    let written = chmod.finish();
    if ok && written {
        0
    } else {
        1
    }
}

/// コマンドラインの各ファイルを処理する (GNU の `process_files`)。すべて成功したら真。
///
/// GNU の chmod と同じく `FTS_COMFOLLOW | FTS_PHYSICAL` で走査する (コマンドラインの
/// シンボリックリンクは辿り、木の中のものは辿らない)。`FTS_DP` は使わない。
fn process_files(chmod: &mut Chmod, files: &[std::ffi::OsString]) -> bool {
    let opts = fts::Options {
        follow: Follow::CommandLine,
        ..fts::Options::default()
    };
    let mut ok = true;
    let result = fts::walk(files, &opts, |ent| {
        let visit = chmod.visit(ent);
        ok &= visit.ok;
        if visit.descend {
            Action::Continue
        } else {
            Action::Skip
        }
    });
    if let Err(e) = result {
        chmod.report_unless_silent(format!("fts_read failed: {}", io_error_message(&e.error)));
        ok = false;
    }
    ok
}

/// 1 つのファイルへの操作 (プラットフォームごとの実装。[`walk`] で [`Entry`] に実装する)。
pub trait EntryOps {
    /// モードを `mode` にする (GNU の `chmodat`)。コマンドラインのファイルはシンボリックリンクを
    /// 辿り、木の中のファイルは辿らない (走査の `stat` の後のすり替えで参照先を変えない)。
    fn chmod(&mut self, mode: u32) -> io::Result<()>;
    /// 変更後のモードを読み直す (シンボリックリンクは辿る)。
    fn stat_mode(&mut self) -> io::Result<u32>;
}

/// [`Chmod::visit`] の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Visit {
    /// 成功したか (GNU の `process_file` の戻り値)。
    pub ok: bool,
    /// ディレクトリの中へ進むか (`-R` で、`--preserve-root` に止められなかったディレクトリ)。
    pub descend: bool,
}

/// GNU の `change_status` の状態。順序に意味がある (`NotApplied` 以上なら成功)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Status {
    NoStat,
    Failed,
    NotApplied,
    NoChangeRequested,
    Succeeded,
}

/// 処理全体の状態。
pub struct Chmod {
    change: ModeChange,
    /// `ugoa` を省いた変更に掛ける umask (`--reference` では使わない)。
    umask: u32,
    recurse: bool,
    silent: bool,
    verbosity: Verbosity,
    /// モードがオプションの形 (`-w` 等) で指定されたか。umask で期待どおりにならなかった
    /// ことを警告する (GNU の `diagnose_surprises`)。
    diagnose_surprises: bool,
    /// `-R --preserve-root` のときの `/` のデバイスと i-node 番号。
    root_dev_ino: Option<DevIno>,
    /// `-c`・`-v` のときの標準出力。
    out: Option<Out>,
    /// 終了時の書き出しより前に起きた最初の書き込みエラー (GNU の `ferror (stdout)` に当たる)。
    write_error: Option<io::Error>,
    /// 表示の引用で UTF-8 の文字をそのまま出すか。
    utf8: bool,
}

impl Chmod {
    /// モードを解釈して準備する。エラーを表示したら `None` (終了コード 1)。
    fn new(opts: &Options, utf8: bool) -> Option<Chmod> {
        let (change, umask, diagnose_surprises) = match &opts.spec {
            ModeSpec::Reference(rfile) => match walk::stat_mode_follow(rfile) {
                Ok(mode) => (ModeChange::from_ref_mode(mode), 0, false),
                Err(e) => {
                    fsh_common::report_error(
                        PROG,
                        format!(
                            "failed to get attributes of {}: {}",
                            shell_quote_os(rfile, Style::Always, utf8),
                            io_error_message(&e)
                        ),
                    );
                    return None;
                }
            },
            ModeSpec::Mode { text, from_option } => match ModeChange::compile(text) {
                Some(change) => (change, fsh_common::perm::umask(), *from_option),
                None => {
                    fsh_common::getopt::report_usage_error(
                        PROG,
                        &fsh_common::getopt::UsageError(format!(
                            "invalid mode: {}",
                            locale_quote_bytes(text, utf8)
                        )),
                    );
                    return None;
                }
            },
        };
        let root_dev_ino = if opts.recurse && opts.preserve_root {
            match fts::root_dev_ino() {
                Ok(dev_ino) => dev_ino,
                Err(e) => {
                    fsh_common::report_error(
                        PROG,
                        format!(
                            "failed to get attributes of {}: {}",
                            shell_quote(b"/", Style::Always, utf8),
                            io_error_message(&e)
                        ),
                    );
                    return None;
                }
            }
        } else {
            None
        };
        // 標準出力は -c・-v のときだけ使う (GNU も表示が無ければ何も書かず、閉じた標準出力でも
        // 成功する)。複製できなくても (EMFILE 等) 処理は続け、終了時に書き込みエラーとして報告する
        let (out, write_error) =
            match (opts.verbosity != Verbosity::Off).then(fsh_common::stdout_file) {
                None => (None, None),
                Some(Ok(file)) => (Some(Out::new(PROG, file)), None),
                Some(Err(e)) => (None, Some(e)),
            };
        Some(Chmod {
            change,
            umask,
            recurse: opts.recurse,
            silent: opts.silent,
            verbosity: opts.verbosity,
            diagnose_surprises,
            root_dev_ino,
            out,
            write_error,
            utf8,
        })
    }

    /// GNU の `quoteaf`。
    fn quote(&self, path: &[u8]) -> String {
        shell_quote(path, Style::Always, self.utf8)
    }

    /// GNU の `quotef`。
    fn quote_if_needed(&self, path: &[u8]) -> String {
        shell_quote(path, Style::IfNeeded, self.utf8)
    }

    /// エラーメッセージを表示する (GNU の `error` と同じく、先に溜めた出力を書き出す)。
    pub fn report_error(&mut self, msg: impl std::fmt::Display) {
        if let Some(out) = &mut self.out {
            if let Err(e) = out.flush() {
                self.write_error.get_or_insert(e);
            }
        }
        fsh_common::report_error(PROG, msg);
    }

    /// `-f` でなければエラーメッセージを表示する。
    fn report_unless_silent(&mut self, msg: impl std::fmt::Display) {
        if !self.silent {
            self.report_error(msg);
        }
    }

    /// `-c`・`-v` の 1 行を書く。
    fn print(&mut self, line: &[u8]) {
        let Some(out) = &mut self.out else {
            return;
        };
        // バッファが一杯になったときの書き出しの失敗も、GNU の stdio と同じく覚えておいて続ける
        if let Err(e) = out.write(line) {
            self.write_error.get_or_insert(e);
        }
    }

    /// 1 つのファイルを処理する (GNU の `process_file`)。
    pub fn visit(&mut self, ent: &mut Entry<'_>) -> Visit {
        const STOP: Visit = Visit {
            ok: false,
            descend: false,
        };
        // 表示用の名前 (fts の `fts_path`)
        let path = ent.path();
        let mut status = Status::NoStat;
        let mut meta = None;
        match ent.info() {
            Info::Dir | Info::File => {
                status = Status::NotApplied;
                meta = ent.stat().map(|st| (st.mode(), st.dev_ino()));
            }
            // FTS_DP・FTS_NSOK (使わないオプションでだけ返る)
            Info::DirPost | Info::NoStatNeeded => {
                return Visit {
                    ok: true,
                    descend: false,
                }
            }
            Info::NoStat(e) => self.report_unless_silent(format!(
                "cannot access {}: {}",
                self.quote(path),
                io_error_message(e)
            )),
            Info::Error(e) => self.report_unless_silent(format!(
                "{}: {}",
                self.quote_if_needed(path),
                io_error_message(e)
            )),
            Info::DirNotRead(e) => self.report_unless_silent(format!(
                "cannot read directory {}: {}",
                self.quote(path),
                io_error_message(e)
            )),
            Info::DanglingSymlink => self.report_unless_silent(format!(
                "cannot operate on dangling symlink {}",
                self.quote(path)
            )),
            Info::Cycle => {
                // GNU の emit_cycle_warning (-f でも表示する)
                self.report_error(format!(
                    "WARNING: Circular directory structure.\n\
                     This almost certainly means that you have a corrupted file system.\n\
                     NOTIFY YOUR SYSTEM MANAGER.\n\
                     The following directory is part of the cycle:\n  {}\n",
                    self.quote_if_needed(path)
                ));
                return STOP;
            }
        }

        let mut old_mode = 0;
        let mut new_mode = 0;
        let mut is_dir = false;
        if let Some((mode, dev_ino)) = meta {
            if self.root_dev_ino == Some(dev_ino) {
                self.warn_root(path);
                return STOP;
            }
            is_dir = s_isdir(mode);
            if !s_islnk(mode) {
                old_mode = mode;
                new_mode = self.change.adjust(old_mode, is_dir, self.umask);
                match ent.chmod(new_mode) {
                    Ok(()) => status = Status::Succeeded,
                    Err(e) => {
                        self.report_unless_silent(format!(
                            "changing permissions of {}: {}",
                            self.quote(path),
                            io_error_message(&e)
                        ));
                        status = Status::Failed;
                    }
                }
            }
        }

        if self.verbosity != Verbosity::Off {
            if status == Status::Succeeded && !self.mode_changed(path, ent, old_mode, new_mode) {
                status = Status::NoChangeRequested;
            }
            if status == Status::Succeeded || self.verbosity == Verbosity::High {
                self.describe_change(path, status, old_mode, new_mode);
            }
        }

        if status >= Status::NoChangeRequested && self.diagnose_surprises {
            let naively_expected = self.change.adjust(old_mode, is_dir, 0);
            if new_mode & !naively_expected != 0 {
                let new_perms = strmode_perms(new_mode);
                let expected_perms = strmode_perms(naively_expected);
                self.report_error(format!(
                    "{}: new permissions are {}, not {}",
                    self.quote_if_needed(path),
                    String::from_utf8_lossy(&new_perms),
                    String::from_utf8_lossy(&expected_perms)
                ));
                status = Status::Failed;
            }
        }

        Visit {
            ok: status >= Status::NotApplied,
            descend: self.recurse && is_dir,
        }
    }

    /// `--preserve-root` で `/` を処理しようとしたときの警告 (GNU の `ROOT_DEV_INO_WARN`)。
    fn warn_root(&mut self, path: &[u8]) {
        for msg in fts::root_dev_ino_warning(path, self.utf8) {
            self.report_error(msg);
        }
    }

    /// 変更でモードのビットが変わったか (GNU の `mode_changed`)。
    ///
    /// 特殊なビット (set-user-ID 等) はカーネルが黙って落とすことがあるため、読み直して比べる。
    fn mode_changed(
        &mut self,
        path: &[u8],
        ops: &mut impl EntryOps,
        old_mode: u32,
        mut new_mode: u32,
    ) -> bool {
        if new_mode & (S_ISUID | S_ISGID | S_ISVTX) != 0 {
            match ops.stat_mode() {
                Ok(m) => new_mode = m,
                Err(e) => {
                    self.report_unless_silent(format!(
                        "getting new attributes of {}: {}",
                        self.quote(path),
                        io_error_message(&e)
                    ));
                    return false;
                }
            }
        }
        (old_mode ^ new_mode) & CHMOD_MODE_BITS != 0
    }

    /// `-c`・`-v` の表示 (GNU の `describe_change`)。
    fn describe_change(&mut self, path: &[u8], status: Status, old_mode: u32, new_mode: u32) {
        let quoted = self.quote(path);
        let line = match status {
            Status::NotApplied => {
                format!("neither symbolic link {quoted} nor referent has been changed\n")
            }
            Status::NoStat => format!("{quoted} could not be accessed\n"),
            _ => {
                let old_m = old_mode & CHMOD_MODE_BITS;
                let m = new_mode & CHMOD_MODE_BITS;
                let perms = strmode_perms(new_mode);
                let perms = String::from_utf8_lossy(&perms);
                if status == Status::NoChangeRequested {
                    format!("mode of {quoted} retained as {m:04o} ({perms})\n")
                } else {
                    let old_perms = strmode_perms(old_mode);
                    let old_perms = String::from_utf8_lossy(&old_perms);
                    if status == Status::Succeeded {
                        format!(
                            "mode of {quoted} changed from {old_m:04o} ({old_perms}) \
                             to {m:04o} ({perms})\n"
                        )
                    } else {
                        format!(
                            "failed to change mode of {quoted} from {old_m:04o} ({old_perms}) \
                             to {m:04o} ({perms})\n"
                        )
                    }
                }
            }
        };
        self.print(line.as_bytes());
    }

    /// 溜めている `-c`・`-v` の出力を書き出す。書き込みに失敗していれば GNU の `close_stdout` と
    /// 同じく `write error` を表示して偽を返す (EPIPE なら静かに真を返す)。
    fn finish(&mut self) -> bool {
        let last = match &mut self.out {
            Some(out) => out.flush(),
            None => Ok(()),
        };
        match (last, self.write_error.take()) {
            (Ok(()), None) => true,
            (Err(e), _) => write_failure(&e) == 0,
            (Ok(()), Some(e)) if is_broken_pipe(&e) => true,
            // 標準出力を複製できなかった (fast-shell だけで起きる。原因を付ける)
            (Ok(()), Some(e)) if self.out.is_none() => write_failure(&e) == 0,
            (Ok(()), Some(_)) => {
                fsh_common::report_close_stdout_write_error(PROG);
                false
            }
        }
    }
}

fn write_stdout(data: &[u8]) -> i32 {
    match fsh_common::write_stdout(data) {
        Ok(()) => 0,
        Err(e) => write_failure(&e),
    }
}

/// 書き込みエラーの終了処理 (GNU の `close_stdout`)。終了コードを返す。
fn write_failure(e: &io::Error) -> i32 {
    // 読み手が先に終了した場合は静かに終了する (SIGPIPE が無視されている場合だけ起きる)
    if is_broken_pipe(e) {
        return 0;
    }
    fsh_common::report_error(PROG, format!("write error: {}", io_error_message(e)));
    1
}
