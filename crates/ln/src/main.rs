//! `ln`: ファイルへのハードリンク・シンボリックリンクを作る (GNU coreutils 互換)。
//!
//! 起動時間を短くするため、Rust の標準の起動処理 (`lang_start`) を省いて `#![no_main]` で
//! C の `main` を直接定義する (`true` と同じ。理由は true の README を参照)。
//!
//! 処理の流れは GNU の ln.c と同じ。2 つのオペランドならまずリンクを作ってみて (`atomic_link`)、
//! 既にある (`EEXIST`) などで失敗したら最後のオペランドをディレクトリとして開いてみる。
//! 既存のファイルの置き換え (`-f`・`-i`・`-b`) は、一時的な名前でリンクを作ってから名前を変える
//! (GNU の `force_linkat`・`force_symlinkat`)。ファイルシステムの操作は `sys` にある。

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
mod backup;
mod input;
#[cfg_attr(unix, path = "sys_unix.rs")]
#[cfg_attr(windows, path = "sys_windows.rs")]
mod sys;

use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};

use args::{Command, Options, ParseError};
use backup::{base_len, last_component_offset, BackupType};
use fsh_common::getopt::{report_usage_error, UsageError};
use fsh_common::out::Out;
use fsh_common::quote::{shell_quote, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};
use realpath::canon::{self, Canonicalizer, Mode, SysFs};
use sys::{Dir, Errno, Meta};

const PROG: &str = "ln";

const HELP: &str = "\
Usage: ln [OPTION]... [-T] TARGET LINK_NAME
  or:  ln [OPTION]... TARGET
  or:  ln [OPTION]... TARGET... DIRECTORY
  or:  ln [OPTION]... -t DIRECTORY TARGET...
In the 1st form, create a link to TARGET with the name LINK_NAME.
In the 2nd form, create a link to TARGET in the current directory.
In the 3rd and 4th forms, create links to each TARGET in DIRECTORY.
Create hard links by default, symbolic links with --symbolic.
By default, each destination (name of new link) should not already exist.
When creating hard links, each TARGET must exist.  Symbolic links
can hold arbitrary text; if later resolved, a relative link is
interpreted in relation to its parent directory.

Mandatory arguments to long options are mandatory for short options too.
      --backup[=CONTROL]      make a backup of each existing destination file
  -b                          like --backup but does not accept an argument
  -d, -F, --directory         allow the superuser to attempt to hard link
                                directories (note: will probably fail due to
                                system restrictions, even for the superuser)
  -f, --force                 remove existing destination files
  -i, --interactive           prompt whether to remove destinations
  -L, --logical               dereference TARGETs that are symbolic links
  -n, --no-dereference        treat LINK_NAME as a normal file if
                                it is a symbolic link to a directory
  -P, --physical              make hard links directly to symbolic links
  -r, --relative              with -s, create links relative to link location
  -s, --symbolic              make symbolic links instead of hard links
  -S, --suffix=SUFFIX         override the usual backup suffix
  -t, --target-directory=DIRECTORY  specify the DIRECTORY in which to create
                                the links
  -T, --no-target-directory   treat LINK_NAME as a normal file always
  -v, --verbose               print name of each linked file
      --help        display this help and exit
      --version     output version information and exit

The backup suffix is '~', unless set with --suffix or SIMPLE_BACKUP_SUFFIX.
The version control method may be selected via the --backup option or through
the VERSION_CONTROL environment variable.  Here are the values:

  none, off       never make backups (even if --backup is given)
  numbered, t     make numbered backups
  existing, nil   numbered if numbered backups exist, simple otherwise
  simple, never   always make simple backups

Using -s ignores -L and -P.  Otherwise, the last option specified controls
behavior when a TARGET is a symbolic link, defaulting to ";

const HELP_TAIL: &str = ".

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

fn bytes(s: &OsStr) -> Vec<u8> {
    osstr::to_bytes(s).into_owned()
}

/// [`bytes`] の所有権を取る版 (Unix では写さない)。
#[cfg(unix)]
fn into_bytes(s: OsString) -> Vec<u8> {
    std::os::unix::ffi::OsStringExt::into_vec(s)
}

/// [`bytes`] の所有権を取る版。
#[cfg(not(unix))]
fn into_bytes(s: OsString) -> Vec<u8> {
    bytes(&s)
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
    let quote = |s: &[u8]| shell_quote(s, Style::Always, utf8);
    // `-t DIR` の検査 (GNU は `stat` して `S_ISDIR` を確かめる)
    let mut check_target = |d: &OsStr| -> Result<(), String> {
        let name = bytes(d);
        match sys::stat(&name, true) {
            Err(e) => Err(format!(
                "failed to access {}: {}",
                quote(&name),
                io_error_message(&e)
            )),
            Ok(m) if !m.is_dir => Err(format!("target {} is not a directory", quote(&name))),
            Ok(_) => Ok(()),
        }
    };
    let opts = match args::parse(
        std::env::args_os().skip(1),
        posixly_correct,
        &mut check_target,
    ) {
        Ok(Command::Run(opts)) => opts,
        Ok(Command::Help) => {
            let default = if args::LINK_FOLLOWS_SYMLINKS {
                "-L"
            } else {
                "-P"
            };
            return write_stdout(format!("{HELP}{default}{HELP_TAIL}").as_bytes());
        }
        Ok(Command::Version) => {
            return write_stdout(
                format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes(),
            )
        }
        Err(ParseError::Usage(e)) => {
            report_usage_error(PROG, &e);
            return 1;
        }
        Err(ParseError::Fatal(msg)) => {
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };
    match prepare(opts, utf8) {
        Ok((mut ln, plan)) => {
            let ok = ln.execute(plan);
            ln.finish(ok)
        }
        Err(code) => code,
    }
}

/// 準備の段階のエラーを表示して終了コードを返す。
fn fatal(msg: impl std::fmt::Display) -> i32 {
    fsh_common::report_error(PROG, msg);
    1
}

/// リンクを作る対象。
enum Plan {
    /// `TARGET... DIRECTORY`・`-t DIRECTORY TARGET...`・`TARGET` (現在のディレクトリ)。
    Dir {
        dir: Dir,
        dir_name: Vec<u8>,
        files: Vec<Vec<u8>>,
    },
    /// `TARGET LINK_NAME` (`link_errno` は既に試した結果)。
    Single {
        source: Vec<u8>,
        dest: Vec<u8>,
        attempt: Attempt,
    },
}

/// GNU の main のオペランドの検査と、作る先のディレクトリの判定。
fn prepare(mut opts: Options, utf8: bool) -> Result<(Ln, Plan), i32> {
    let quote = |s: &[u8]| shell_quote(s, Style::Always, utf8);
    let mut files: Vec<Vec<u8>> = std::mem::take(&mut opts.files)
        .into_iter()
        .map(into_bytes)
        .collect();
    if files.is_empty() {
        report_usage_error(PROG, &UsageError("missing file operand".to_owned()));
        return Err(1);
    }
    if opts.relative && !opts.symbolic {
        return Err(fatal("cannot do --relative without --symbolic"));
    }
    let mut ln = Ln::new(&opts, utf8);
    let mut target_directory = opts.target_directory.as_deref().map(bytes);
    let n_files = files.len();
    let plan = if opts.no_target_directory {
        if target_directory.is_some() {
            return Err(fatal(
                "cannot combine --target-directory and --no-target-directory",
            ));
        }
        if n_files != 2 {
            let msg = if n_files < 2 {
                format!(
                    "missing destination file operand after {}",
                    quote(&files[0])
                )
            } else {
                format!("extra operand {}", quote(&files[2]))
            };
            report_usage_error(PROG, &UsageError(msg));
            return Err(1);
        }
        let dest = files.pop().expect("2 個");
        let source = files.pop().expect("2 個");
        Plan::Single {
            source,
            dest,
            attempt: Attempt::NotTried,
        }
    } else if n_files < 2 && target_directory.is_none() {
        Plan::Dir {
            dir: Dir::cwd(),
            dir_name: b".".to_vec(),
            files,
        }
    } else {
        let single = n_files == 2 && target_directory.is_none();
        let mut attempt = Attempt::NotTried;
        if single {
            attempt = ln.atomic_link(&files[0], &Dir::cwd(), &files[1]);
        }
        let retry = match &attempt {
            Attempt::NotTried => true,
            Attempt::Done => false,
            Attempt::Failed(e) => {
                matches!(sys::errno(e), Errno::Exist | Errno::NotDir | Errno::Inval)
            }
        };
        let mut opened = None;
        if retry {
            let d = target_directory
                .take()
                .unwrap_or_else(|| files[n_files - 1].clone());
            match Dir::open(&d, opts.dereference_dest_dir_symlinks) {
                Ok(dir) => opened = Some((dir, d)),
                Err(e) if !single => {
                    return Err(fatal(format!(
                        "target {}: {}",
                        quote(&d),
                        io_error_message(&e)
                    )))
                }
                Err(_) => {}
            }
        }
        match opened {
            Some((dir, dir_name)) => {
                if opts.target_directory.is_none() {
                    files.pop();
                }
                Plan::Dir {
                    dir,
                    dir_name,
                    files,
                }
            }
            None => {
                let dest = files.pop().expect("2 個");
                let source = files.pop().expect("2 個");
                Plan::Single {
                    source,
                    dest,
                    attempt,
                }
            }
        }
    };
    ln.backup_type = if opts.make_backups {
        let version = opts.version_control.as_deref().map(bytes);
        let env = std::env::var_os("VERSION_CONTROL").map(|v| bytes(&v));
        match backup::xget_version("backup type", version.as_deref(), env.as_deref(), utf8) {
            Ok(t) => t,
            Err(e) => {
                report_usage_error(PROG, &e);
                return Err(1);
            }
        }
    } else {
        BackupType::None
    };
    let suffix = opts.backup_suffix.as_deref().map(bytes);
    let env = std::env::var_os("SIMPLE_BACKUP_SUFFIX").map(|v| bytes(&v));
    ln.suffix = backup::simple_backup_suffix(suffix.as_deref(), env.as_deref());
    // 作ったハードリンクを覚えておき、同じ名前を続けて置き換えて元のファイルを失うのを防ぐ
    // (GNU の `dest_set`。番号付きのバックアップでは置き換えが起きない)
    if let Plan::Dir { files, .. } = &plan {
        if 2 <= files.len() && ln.force && !ln.symbolic && ln.backup_type != BackupType::Numbered {
            ln.dest_set = Some(DestSet::default());
        }
    }
    Ok((ln, plan))
}

/// リンクを作った結果 (GNU の `link_errno`)。
#[derive(Debug)]
enum Attempt {
    /// まだ試していない (`-1`)。
    NotTried,
    /// 作った (`0`)。
    Done,
    /// 失敗した (正の `errno`)。
    Failed(io::Error),
}

/// GNU の ln.c の状態。
struct Ln {
    symbolic: bool,
    relative: bool,
    logical: bool,
    interactive: bool,
    force: bool,
    hard_dir_link: bool,
    /// ハードリンクを作る前にディレクトリでないことを確かめる (ディレクトリを unlink できる
    /// かもしれない場合。macOS の root)。
    beware_hard_dir_link: bool,
    backup_type: BackupType,
    suffix: Vec<u8>,
    /// 作ったハードリンクの名前ごとの (デバイス, i ノード) (GNU の名前・i ノード・デバイスの組の集合。
    /// 探すときに名前を写さずに済むよう名前で引く)。
    dest_set: Option<DestSet>,
    /// `-v` のときの標準出力。
    out: Option<Out>,
    /// 標準出力が端末なら行ごとに書き出す (stdio の行バッファ)。
    line_buffered: bool,
    /// 終了時の書き出しより前に起きた最初の書き込みエラー。
    write_error: Option<io::Error>,
    /// 問い合わせの応答の読み手。
    input: input::Input,
    /// `-r` のパスの正規化 (最初に使うときに作る)。
    canon: Option<Canonicalizer<SysFs>>,
    /// 一時的な名前の乱数の状態。
    rng: u64,
    utf8: bool,
}

impl Ln {
    fn new(opts: &Options, utf8: bool) -> Ln {
        // 標準出力は -v のときだけ使う。複製できなくても処理は続け、終了時に書き込みエラーとして
        // 報告する
        let (out, write_error, line_buffered) = match opts.verbose.then(fsh_common::stdout_file) {
            None => (None, None, false),
            Some(Ok(file)) => {
                use std::io::IsTerminal;
                let tty = file.is_terminal();
                (Some(Out::new(PROG, file)), None, tty)
            }
            Some(Err(e)) => (None, Some(e), false),
        };
        Ln {
            symbolic: opts.symbolic,
            relative: opts.relative,
            logical: opts.logical,
            interactive: opts.interactive,
            force: opts.force,
            hard_dir_link: opts.hard_dir_link,
            beware_hard_dir_link: !opts.hard_dir_link && sys::may_unlink_dir(),
            backup_type: BackupType::None,
            suffix: b"~".to_vec(),
            dest_set: None,
            out,
            line_buffered,
            write_error,
            input: input::Input::default(),
            canon: None,
            rng: 0,
            utf8,
        }
    }

    fn quote(&self, s: &[u8]) -> String {
        shell_quote(s, Style::Always, self.utf8)
    }

    /// エラーメッセージを表示する (溜めた `-v` の出力を先に書き出す。GNU の `error`)。
    fn error(&mut self, msg: impl std::fmt::Display) {
        match &mut self.out {
            Some(out) => out.report_error(msg),
            None => fsh_common::report_error(PROG, msg),
        }
    }

    fn execute(&mut self, plan: Plan) -> bool {
        match plan {
            Plan::Dir {
                dir,
                dir_name,
                files,
            } => {
                let mut ok = true;
                let mut dest = Vec::new();
                for file in &files {
                    let base = dest_name(&dir_name, file, &mut dest);
                    ok &= self.do_link(file, &dir, base, &dest, Attempt::NotTried);
                }
                ok
            }
            Plan::Single {
                source,
                dest,
                attempt,
            } => self.do_link(&source, &Dir::cwd(), 0, &dest, attempt),
        }
    }

    /// GNU の `atomic_link`: 作る先が無い普通の場合のリンクを作る。`-r` の場合と、root が
    /// ハードリンクを作る場合 (先にディレクトリでないことを確かめる) は試さない。
    fn atomic_link(&self, source: &[u8], dir: &Dir, dest_base: &[u8]) -> Attempt {
        let r = if self.symbolic {
            if self.relative {
                return Attempt::NotTried;
            }
            sys::symlink_at(source, dir, dest_base)
        } else {
            if self.beware_hard_dir_link {
                return Attempt::NotTried;
            }
            sys::link_at(source, dir, dest_base, self.logical)
        };
        match r {
            Ok(()) => Attempt::Done,
            Err(e) => Attempt::Failed(e),
        }
    }

    /// GNU の `do_link`: `source` へのリンク `dest` (`dir` からの相対名は `dest[base..]`) を作る。
    fn do_link(
        &mut self,
        source: &[u8],
        dir: &Dir,
        base: usize,
        dest: &[u8],
        mut attempt: Attempt,
    ) -> bool {
        let dest_base = &dest[base..];
        if matches!(attempt, Attempt::NotTried) {
            attempt = self.atomic_link(source, dir, dest_base);
        }
        let failed = !matches!(attempt, Attempt::Done);
        let mut source_stats: Option<Meta> = None;
        if (failed || self.dest_set.is_some()) && !self.symbolic {
            match sys::stat(source, self.logical) {
                Ok(m) => source_stats = Some(m),
                Err(e) => {
                    let msg = format!(
                        "failed to access {}: {}",
                        self.quote(source),
                        io_error_message(&e)
                    );
                    self.error(msg);
                    return false;
                }
            }
        }
        let mut backup_base: Option<Vec<u8>> = None;
        let mut source = Cow::Borrowed(source);
        let result: Result<(), io::Error> = if failed {
            if !self.symbolic && !self.hard_dir_link && source_stats.is_some_and(|m| m.is_dir) {
                let msg = format!(
                    "{}: hard link not allowed for directory",
                    shell_quote(&source, Style::IfNeeded, self.utf8)
                );
                self.error(msg);
                return false;
            }
            if self.relative {
                source = Cow::Owned(self.convert_abs_rel(&source, dest));
            }
            let mut force = self.force || self.interactive || self.backup_type != BackupType::None;
            if force {
                match sys::lstat_at(dir, dest_base) {
                    Err(e) if sys::errno(&e) != Errno::NoEnt => {
                        let msg = format!(
                            "failed to access {}: {}",
                            self.quote(dest),
                            io_error_message(&e)
                        );
                        self.error(msg);
                        return false;
                    }
                    Err(_) => force = false,
                    Ok(ds) if ds.is_dir => {
                        let msg = format!(
                            "{}: cannot overwrite directory",
                            shell_quote(dest, Style::IfNeeded, self.utf8)
                        );
                        self.error(msg);
                        return false;
                    }
                    Ok(ds) if self.seen_file(dest, &ds) => {
                        let msg = format!(
                            "will not overwrite just-created {} with {}",
                            self.quote(dest),
                            self.quote(&source)
                        );
                        self.error(msg);
                        return false;
                    }
                    Ok(ds) => {
                        // 作る先を消すと元のファイルも消える (同じディレクトリの項目) なら止める。
                        // バックアップする場合はハードリンクだけ、そうでなければ -f のときに調べる
                        let check_same = if self.backup_type != BackupType::None {
                            !self.symbolic
                        } else {
                            self.force
                        };
                        if check_same {
                            if source_stats.is_none() {
                                source_stats = sys::stat(&source, true).ok();
                            }
                            if let Some(ss) = source_stats {
                                if ss.dev == ds.dev
                                    && ss.ino == ds.ino
                                    && (ss.nlink == 1 || same_name(&source, dir, dest_base))
                                {
                                    let msg = format!(
                                        "{} and {} are the same file",
                                        self.quote(&source),
                                        self.quote(dest)
                                    );
                                    self.error(msg);
                                    return false;
                                }
                            }
                        }
                        let exists = match &attempt {
                            Attempt::NotTried => true,
                            Attempt::Failed(e) => sys::errno(e) == Errno::Exist,
                            Attempt::Done => false,
                        };
                        if exists {
                            if self.interactive {
                                let prompt = format!("{PROG}: replace {}? ", self.quote(dest));
                                let _ = io::stderr().lock().write_all(prompt.as_bytes());
                                if !self.input.yesno() {
                                    return false;
                                }
                            }
                            if self.backup_type != BackupType::None {
                                let b = backup::find_backup_file_name(
                                    &mut sys::DirFs(dir),
                                    dest_base,
                                    self.backup_type,
                                    &self.suffix,
                                );
                                match sys::rename_at(dir, dest_base, &b) {
                                    Ok(()) => backup_base = Some(b),
                                    Err(e) if sys::errno(&e) != Errno::NoEnt => {
                                        let msg = format!(
                                            "cannot backup {}: {}",
                                            self.quote(dest),
                                            io_error_message(&e)
                                        );
                                        self.error(msg);
                                        return false;
                                    }
                                    Err(_) => force = false,
                                }
                            }
                        }
                    }
                }
            }
            if self.symbolic {
                self.force_symlinkat(&source, dir, dest_base, force, attempt)
            } else {
                self.force_linkat(&source, dir, dest_base, force, attempt)
            }
        } else {
            Ok(())
        };
        match result {
            Ok(()) => {
                if let (Some(set), Some(ss)) = (&mut self.dest_set, source_stats) {
                    let ids = set.entry(dest.to_vec()).or_default();
                    if !ids.contains(&(ss.dev, ss.ino)) {
                        ids.push((ss.dev, ss.ino));
                    }
                }
                self.verbose(dest, base, backup_base.as_deref(), &source);
                true
            }
            Err(e) => {
                let err = sys::errno(&e);
                let (d, s) = (self.quote(dest), self.quote(&source));
                let what = if self.symbolic {
                    if err != Errno::NameTooLong && !source.is_empty() {
                        format!("failed to create symbolic link {d}")
                    } else {
                        format!("failed to create symbolic link {d} -> {s}")
                    }
                } else {
                    match err {
                        Errno::MLink => format!("failed to create hard link to {s}"),
                        Errno::NoSpace | Errno::Exist => format!("failed to create hard link {d}"),
                        _ => format!("failed to create hard link {d} => {s}"),
                    }
                };
                self.error(format!("{what}: {}", io_error_message(&e)));
                if let Some(b) = backup_base {
                    if let Err(e) = sys::rename_at(dir, &b, dest_base) {
                        let msg = format!(
                            "cannot un-backup {}: {}",
                            self.quote(dest),
                            io_error_message(&e)
                        );
                        self.error(msg);
                    }
                }
                false
            }
        }
    }

    /// GNU の `seen_file`: `dest` がこの実行で作ったハードリンクか。
    fn seen_file(&self, dest: &[u8], st: &Meta) -> bool {
        self.dest_set
            .as_ref()
            .and_then(|set| set.get(dest))
            .is_some_and(|ids| ids.contains(&(st.dev, st.ino)))
    }

    /// GNU の `convert_abs_rel`: `from` を、`target` の親ディレクトリからの相対パスにする。
    /// どちらかを正規化できなければ `from` のまま。
    fn convert_abs_rel(&mut self, from: &[u8], target: &[u8]) -> Vec<u8> {
        let targetdir = dir_name(target);
        let canon = self
            .canon
            .get_or_insert_with(|| Canonicalizer::new(SysFs::new()));
        let realdest = canon.canonicalize(targetdir, Mode::Missing, false);
        let realfrom = canon.canonicalize(from, Mode::Missing, false);
        if let (Ok(realdest), Ok(realfrom)) = (realdest, realfrom) {
            let mut rel = Vec::new();
            if realpath::relpath::relpath(&realfrom, &realdest, &mut rel) {
                // GNU は PATH_MAX の大きさのバッファに組み立てる
                if sys::PATH_MAX.is_some_and(|max| rel.len() >= max) {
                    self.error("generating relative path: File name too long");
                } else {
                    canon::to_native(&mut rel);
                    return rel;
                }
            }
        }
        from.to_vec()
    }

    /// GNU の `force_linkat`: ハードリンクを作る。`force` で作る先が既にあれば、同じディレクトリの
    /// 一時的な名前でリンクを作ってから名前を変えて置き換える。
    fn force_linkat(
        &mut self,
        source: &[u8],
        dir: &Dir,
        dest_base: &[u8],
        force: bool,
        attempt: Attempt,
    ) -> Result<(), io::Error> {
        let follow = self.logical;
        let r = match attempt {
            Attempt::NotTried => sys::link_at(source, dir, dest_base, follow),
            Attempt::Done => Ok(()),
            Attempt::Failed(e) => Err(e),
        };
        match r {
            Err(e) if force && sys::errno(&e) == Errno::Exist => {}
            r => return r,
        }
        let tmp = self.try_tempname(dest_base, |tmp| sys::link_at(source, dir, tmp, follow))?;
        let r = sys::rename_at(dir, &tmp, dest_base);
        // 一時的な名前と作る先が同じファイルのハードリンクだった場合 (名前の変更が何もしない) に
        // 備えて、成功しても一時的な名前を消す
        let _ = sys::unlink_at(dir, &tmp);
        r
    }

    /// GNU の `force_symlinkat`: シンボリックリンクを作る ([`Ln::force_linkat`] と同じ置き換え方)。
    fn force_symlinkat(
        &mut self,
        source: &[u8],
        dir: &Dir,
        dest_base: &[u8],
        force: bool,
        attempt: Attempt,
    ) -> Result<(), io::Error> {
        let r = match attempt {
            Attempt::NotTried => sys::symlink_at(source, dir, dest_base),
            Attempt::Done => Ok(()),
            Attempt::Failed(e) => Err(e),
        };
        match r {
            Err(e) if force && sys::errno(&e) == Errno::Exist => {}
            r => return r,
        }
        let tmp = self.try_tempname(dest_base, |tmp| sys::symlink_at(source, dir, tmp))?;
        let r = sys::rename_at(dir, &tmp, dest_base);
        if r.is_err() {
            let _ = sys::unlink_at(dir, &tmp);
        }
        r
    }

    /// gnulib の `try_tempname_len`: `dest_base` と同じディレクトリの `CuXXXXXX` (`X` は英数字) の
    /// 名前で `create` を試し、既にある名前なら別の名前で試し直す。作った名前を返す。
    fn try_tempname(
        &mut self,
        dest_base: &[u8],
        mut create: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<Vec<u8>> {
        const LETTERS: &[u8; 62] =
            b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        // gnulib と同じ試行の回数 (62 の 3 乗)
        const ATTEMPTS: u32 = 62 * 62 * 62;
        let dirlen = last_component_offset(dest_base);
        let mut tmp = Vec::with_capacity(dirlen + 8);
        tmp.extend_from_slice(&dest_base[..dirlen]);
        tmp.extend_from_slice(b"CuXXXXXX");
        let x = tmp.len() - 6;
        if self.rng == 0 {
            self.rng = random_seed() | 1;
        }
        for _ in 0..ATTEMPTS {
            // xorshift64*
            let mut r = self.rng;
            r ^= r >> 12;
            r ^= r << 25;
            r ^= r >> 27;
            self.rng = r;
            let mut v = r.wrapping_mul(0x2545_f491_4f6c_dd1d);
            for c in &mut tmp[x..] {
                *c = LETTERS[(v % 62) as usize];
                v /= 62;
            }
            match create(&tmp) {
                Ok(()) => return Ok(tmp),
                Err(e) if sys::errno(&e) == Errno::Exist => {}
                Err(e) => return Err(e),
            }
        }
        Err(sys::exist_error())
    }

    /// `-v` の表示 (`'dest' -> 'source'`。ハードリンクは `=>`。バックアップしたら
    /// `'backup' ~ ` を前に付ける)。
    fn verbose(&mut self, dest: &[u8], base: usize, backup_base: Option<&[u8]>, source: &[u8]) {
        if self.out.is_none() {
            return;
        }
        let mut line = String::new();
        if let Some(b) = backup_base {
            let mut backup = dest[..base].to_vec();
            backup.extend_from_slice(b);
            line.push_str(&self.quote(&backup));
            line.push_str(" ~ ");
        }
        line.push_str(&self.quote(dest));
        line.push_str(if self.symbolic { " -> " } else { " => " });
        line.push_str(&self.quote(source));
        line.push('\n');
        let Some(out) = &mut self.out else {
            return;
        };
        let mut r = out.write(line.as_bytes());
        if self.line_buffered {
            r = r.and_then(|()| out.flush());
        }
        if let Err(e) = r {
            self.write_error.get_or_insert(e);
        }
    }

    /// 終了処理 (GNU の `close_stdin` と `close_stdout`)。終了コードを返す。
    fn finish(&mut self, ok: bool) -> i32 {
        let stdin_error = self.input.close();
        if let Some(msg) = &stdin_error {
            self.error(msg);
        }
        let last = match &mut self.out {
            Some(out) => out.flush(),
            None => Ok(()),
        };
        let written = match (last, self.write_error.take()) {
            (Ok(()), None) => true,
            (Err(e), _) => write_failure(&e) == 0,
            (Ok(()), Some(e)) if is_broken_pipe(&e) => true,
            // 標準出力を複製できなかった (fast-shell だけで起きる。原因を付ける)
            (Ok(()), Some(e)) if self.out.is_none() => write_failure(&e) == 0,
            (Ok(()), Some(_)) => {
                fsh_common::report_close_stdout_write_error(PROG);
                false
            }
        };
        if ok && written && stdin_error.is_none() {
            0
        } else {
            1
        }
    }
}

/// `dest_set` のキー (名前) 用の軽いハッシュ (FxHash と同じ方式。多数のファイルで SipHash の
/// 費用を避ける)。
#[derive(Default)]
struct FxHasher(u64);

impl std::hash::Hasher for FxHasher {
    fn write(&mut self, bytes: &[u8]) {
        const K: u64 = 0x51_7c_c1_b7_27_22_0a_95;
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ u64::from(b)).wrapping_mul(K);
        }
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

type DestSet = HashMap<Vec<u8>, Vec<(u64, u64)>, std::hash::BuildHasherDefault<FxHasher>>;

/// 一時的な名前の乱数の種 (std の `RandomState` の乱数の鍵で、時刻とプロセス ID をハッシュする)。
fn random_seed() -> u64 {
    use std::hash::BuildHasher;
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    std::collections::hash_map::RandomState::new().hash_one((t, std::process::id()))
}

/// gnulib の `ISSLASH`。
#[inline]
fn is_slash(c: u8) -> bool {
    c == b'/' || (cfg!(windows) && c == b'\\')
}

/// 作る先のディレクトリ `dir` の中の、`file` の最後の要素の名前 (GNU の `file_name_concat` と
/// `strip_trailing_slashes`)。名前を `dest` に入れ、その中の最後の要素の位置を返す。
fn dest_name(dir: &[u8], file: &[u8], dest: &mut Vec<u8>) -> usize {
    let mut base = &file[last_component_offset(file)..];
    // strip_trailing_slashes (最後の要素なので、末尾の `/` を除くだけ)
    base = &base[..base_len(base)];
    let dirbase = last_component_offset(dir);
    let dirbaselen = base_len(&dir[dirbase..]);
    let dirlen = dirbase + dirbaselen;
    let sep: &[u8] = if dirbaselen != 0 {
        if !is_slash(dir[dirlen - 1]) && !base.first().copied().is_some_and(is_slash) {
            b"/"
        } else {
            b""
        }
    } else if base.first().copied().is_some_and(is_slash) {
        b"."
    } else {
        b""
    };
    dest.clear();
    dest.extend_from_slice(&dir[..dirlen]);
    dest.extend_from_slice(sep);
    let pos = dest.len();
    dest.extend_from_slice(base);
    pos
}

/// gnulib の `dir_name` (最後の要素と、その前の余分な `/` を除く。残らなければ `.`)。
fn dir_name(file: &[u8]) -> &[u8] {
    let prefix = usize::from(file.first().copied().is_some_and(is_slash));
    let mut len = last_component_offset(file);
    while prefix < len && is_slash(file[len - 1]) {
        len -= 1;
    }
    if len == 0 {
        b"."
    } else {
        &file[..len]
    }
}

/// gnulib の `same_nameat`: `source` (現在のディレクトリから) と `dir` からの `dest` が同じ
/// ディレクトリの同じ名前か (最後の要素が等しく、親ディレクトリのデバイスと i ノードが等しい)。
fn same_name(source: &[u8], dir: &Dir, dest: &[u8]) -> bool {
    let sb = &source[last_component_offset(source)..];
    let db = &dest[last_component_offset(dest)..];
    if sb[..base_len(sb)] != db[..base_len(db)] {
        return false;
    }
    let (Ok(s), Ok(d)) = (
        sys::stat(dir_name(source), false),
        sys::lstat_at(dir, dir_name(dest)),
    ) else {
        return false;
    };
    s.dev == d.dev && s.ino == d.ino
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

#[cfg(test)]
mod tests {
    use super::*;

    fn dn(dir: &str, file: &str) -> (String, String) {
        let mut d = Vec::new();
        let pos = dest_name(dir.as_bytes(), file.as_bytes(), &mut d);
        let s = String::from_utf8(d).unwrap();
        let base = s[pos..].to_owned();
        (s, base)
    }

    #[test]
    fn dest_names() {
        assert_eq!(dn(".", "a"), ("./a".into(), "a".into()));
        assert_eq!(dn("d", "x/y/a/"), ("d/a".into(), "a".into()));
        assert_eq!(dn("d/", "a"), ("d/a".into(), "a".into()));
        assert_eq!(dn("d//", "a//"), ("d/a".into(), "a".into()));
        assert_eq!(dn("/", "a"), ("/a".into(), "a".into()));
        assert_eq!(dn("d", "/"), ("d/".into(), String::new()));
        assert_eq!(dn("/", "/"), ("/".into(), String::new()));
    }

    #[test]
    fn dir_names() {
        let d = |s: &str| String::from_utf8(dir_name(s.as_bytes()).to_vec()).unwrap();
        assert_eq!(d("a"), ".");
        assert_eq!(d("/a"), "/");
        assert_eq!(d("d/a"), "d");
        assert_eq!(d("d//a/"), "d");
        assert_eq!(d("//a"), "/");
        assert_eq!(d("/"), "/");
        assert_eq!(d(""), ".");
    }

    #[test]
    fn os_string_roundtrip() {
        assert_eq!(bytes(OsStr::new("abc")), b"abc");
    }
}
