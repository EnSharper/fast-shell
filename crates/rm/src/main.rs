//! `rm`: ファイルやディレクトリを削除する (GNU coreutils 互換)。
//!
//! 起動時間を短くするため、Rust の標準の起動処理 (`lang_start`) を省いて `#![no_main]` で
//! C の `main` を直接定義する (`true` と同じ。理由は true の README を参照)。
//!
//! 走査 (GNU の fts) は [`fsh_common::fts`] で GNU と同じく `FTS_PHYSICAL | FTS_NOSTAT` と
//! post-order で行い、各項目の処理 ([`Rm::visit`]。GNU の remove.c の `rm_fts`・`prompt`・
//! `excise`) はプラットフォームに依存しない。ファイルごとの操作 ([`EntryOps`]) は `sys` にある
//! (Unix ではディレクトリの記述子からの相対名で `unlinkat` 等、Windows では `std::fs`)。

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
mod input;
#[cfg_attr(unix, path = "sys_unix.rs")]
#[cfg_attr(windows, path = "sys_windows.rs")]
mod sys;

use std::ffi::OsString;
use std::io::{self, Write};

use args::{Command, Interactive, Options, ParseError};
use fsh_common::filemode::{self, s_isdir, s_islnk, S_IFMT};
use fsh_common::fts::{self, Action, DevIno, Entry, Follow, Info};
use fsh_common::out::Out;
use fsh_common::quote::{shell_quote, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};
use sys::errno;

const PROG: &str = "rm";

const HELP: &str = "\
Usage: rm [OPTION]... [FILE]...
Remove (unlink) the FILE(s).

  -f, --force           ignore nonexistent files and arguments, never prompt
  -i                    prompt before every removal
  -I                    prompt once before removing more than three files, or
                          when removing recursively; less intrusive than -i,
                          while still giving protection against most mistakes
      --interactive[=WHEN]  prompt according to WHEN: never, once (-I), or
                          always (-i); without WHEN, prompt always
      --one-file-system  when removing a hierarchy recursively, skip any
                          directory that is on a file system different from
                          that of the corresponding command line argument
      --no-preserve-root  do not treat '/' specially
      --preserve-root[=all]  do not remove '/' (default);
                              with 'all', reject any command line argument
                              on a separate device from its parent
  -r, -R, --recursive   remove directories and their contents recursively
  -d, --dir             remove empty directories
  -v, --verbose         explain what is being done
      --help        display this help and exit
      --version     output version information and exit

By default, rm does not remove directories.  Use the --recursive (-r or -R)
option to remove each listed directory, too, along with all of its contents.

To remove a file whose name starts with a '-', for example '-foo',
use one of these commands:
  rm -- -foo

  rm ./-foo

Note that if you use rm to remove a file, it might be possible to recover
some of its contents, given sufficient expertise and/or time.  For greater
assurance that the contents are truly unrecoverable, consider using shred(1).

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
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let opts = match args::parse(args.iter().cloned(), posixly_correct, utf8) {
        Ok(Command::Run(opts)) => opts,
        Ok(Command::Help) => return write_stdout(HELP.as_bytes()),
        Ok(Command::Version) => {
            return write_stdout(
                format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes(),
            )
        }
        Err(ParseError::Usage { error, hint }) => {
            fsh_common::report_error(PROG, &error.0);
            if hint {
                diagnose_leading_hyphen(&args, utf8);
            }
            try_help();
            return 1;
        }
        Err(ParseError::Fatal(msg)) => {
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };
    if opts.files.is_empty() {
        if opts.ignore_missing {
            return 0;
        }
        fsh_common::report_error(PROG, "missing operand");
        try_help();
        return 1;
    }
    let root_dev_ino = if opts.recursive && opts.preserve_root {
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
                return 1;
            }
        }
    } else {
        None
    };
    let mut rm = Rm::new(&opts, root_dev_ino, utf8);
    let n_files = opts.files.len();
    let mut ok = true;
    if opts.prompt_once && (opts.recursive || 3 < n_files) {
        let what = match (n_files == 1, opts.recursive) {
            (true, true) => "argument recursively",
            (false, true) => "arguments recursively",
            (true, false) => "argument",
            (false, false) => "arguments",
        };
        write_prompt(&format!("{PROG}: remove {n_files} {what}? "));
        if !rm.input.yesno() {
            return rm.finish(true);
        }
    }
    ok &= rm.remove_files(&opts.files);
    rm.finish(ok)
}

fn try_help() {
    let _ = writeln!(
        io::stderr().lock(),
        "Try '{PROG} --help' for more information."
    );
}

/// `rm -foo` のような不正な使い方で、`-foo` というファイルがあれば消し方を案内する
/// (GNU の `diagnose_leading_hyphen`)。すべての引数を調べ、最初に見つかったものだけ表示する。
fn diagnose_leading_hyphen(args: &[OsString], utf8: bool) {
    for arg in args {
        let bytes = osstr::to_bytes(arg);
        if bytes.len() < 2 || bytes[0] != b'-' {
            continue;
        }
        if std::fs::symlink_metadata(arg).is_err() {
            continue;
        }
        let _ = writeln!(
            io::stderr().lock(),
            "Try '{PROG} ./{}' to remove the file {}.",
            shell_escape(&bytes, utf8),
            shell_quote(&bytes, Style::Always, utf8)
        );
        break;
    }
}

/// gnulib の `shell_escape_quoting_style` (必要なときだけ引用する。`quotef` と違い `:` は
/// 引用しない)。
fn shell_escape(name: &[u8], utf8: bool) -> String {
    // `:` を引用の要らない文字に置き換えても引用が必要かで判断する
    let without_colon: Vec<u8> = name
        .iter()
        .map(|&b| if b == b':' { b'a' } else { b })
        .collect();
    if shell_quote(&without_colon, Style::IfNeeded, utf8).as_bytes() == without_colon {
        String::from_utf8_lossy(name).into_owned()
    } else {
        shell_quote(name, Style::IfNeeded, utf8)
    }
}

/// 問い合わせの文を標準エラーに書く (GNU の `fprintf (stderr, ...)`。標準出力は書き出さない)。
fn write_prompt(msg: &str) {
    let _ = io::stderr().lock().write_all(msg.as_bytes());
}

/// `lstat` の結果のうち、問い合わせに使うもの。
#[derive(Clone, Copy, Debug)]
pub struct FileInfo {
    /// 種類と権限のビット (`st_mode`)。
    pub mode: u32,
    /// 大きさ (`regular empty file` の判定に使う)。
    pub size: i64,
}

/// ディレクトリが空か (GNU の `directory_status`・`get_dir_status` の値)。
#[derive(Debug)]
pub enum DirStatus {
    /// まだ調べていない (`DS_UNKNOWN`)。
    Unknown,
    /// 空 (`DS_EMPTY`)。
    Empty,
    /// 空でない (`DS_NONEMPTY`)。
    NonEmpty,
    /// 調べられなかった (正のエラー番号)。
    Error(io::Error),
}

/// 1 つのファイルへの操作 (プラットフォームごとの実装。`sys` で [`Entry`] に実装する)。
pub trait EntryOps {
    /// シンボリックリンクを辿らない `stat` (`fstatat (AT_SYMLINK_NOFOLLOW)`)。
    fn lstat(&self) -> io::Result<FileInfo>;
    /// 実効ユーザーで書き込めるか (`faccessat (W_OK, AT_EACCESS)`)。書き込めなければ
    /// (`EACCES`) `Ok (false)`、ほかの理由で判定できなければ `Err`。
    fn access_write(&self) -> io::Result<bool>;
    /// 空のディレクトリか (`directory_status`。シンボリックリンクは辿らない)。
    fn dir_status(&self) -> DirStatus;
    /// 削除する (`unlinkat`。`is_dir` なら `AT_REMOVEDIR`)。
    fn remove(&self, is_dir: bool) -> io::Result<()>;
}

/// 1 つのファイルの処理の結果 (GNU の `enum RM_status`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Ok,
    /// 問い合わせて削除が認められた。
    Accepted,
    /// 問い合わせて断られた (または中身を消せなかったので問い合わせずに断った)。
    Declined,
    Error,
}

impl Status {
    /// 削除を続けてよいか (`RM_OK` か `RM_USER_ACCEPTED`)。
    fn proceed(self) -> bool {
        matches!(self, Status::Ok | Status::Accepted)
    }
}

/// 問い合わせの種類 (GNU の `enum Prompt_action`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromptAction {
    /// ディレクトリの中へ進むか。
    DescendIntoDir,
    /// 削除するか。
    RemoveDir,
}

/// GNU の `prompt` の `dirent_type`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DirentType {
    Unknown,
    Dir,
    Lnk,
}

/// `lstat` の結果を 1 度だけ取る (GNU の `cache_fstatat`)。
#[derive(Default)]
struct StatCache(Option<Result<FileInfo, io::Error>>);

impl StatCache {
    fn get(&mut self, ent: &impl EntryOps) -> Result<FileInfo, io::Error> {
        match self.0.get_or_insert_with(|| ent.lstat()) {
            Ok(info) => Ok(*info),
            Err(e) => Err(clone_error(e)),
        }
    }
}

/// `io::Error` の複製 (OS のエラーはエラー番号から作り直す)。
fn clone_error(e: &io::Error) -> io::Error {
    match e.raw_os_error() {
        Some(code) => io::Error::from_raw_os_error(code),
        None => io::Error::new(e.kind(), e.to_string()),
    }
}

/// ファイルの種類の名前 (gnulib の `file_type`)。
fn file_type(info: &FileInfo) -> &'static str {
    match info.mode & S_IFMT {
        filemode::S_IFREG if info.size == 0 => "regular empty file",
        filemode::S_IFREG => "regular file",
        filemode::S_IFDIR => "directory",
        filemode::S_IFLNK => "symbolic link",
        filemode::S_IFBLK => "block special file",
        filemode::S_IFCHR => "character special file",
        filemode::S_IFIFO => "fifo",
        filemode::S_IFSOCK => "socket",
        filemode::S_IFWHT => "whiteout",
        _ => "weird file",
    }
}

/// 名前の区切りか (gnulib の `ISSLASH`。Windows では `/` と `\\`)。
#[cfg(windows)]
const fn is_sep(b: u8) -> bool {
    b == b'/' || b == b'\\'
}

/// 名前の区切りか (gnulib の `ISSLASH`)。
#[cfg(not(windows))]
const fn is_sep(b: u8) -> bool {
    b == b'/'
}

/// ドライブの接頭辞 (`C:`) の長さ (gnulib の `FILE_SYSTEM_PREFIX_LEN`。Windows 以外では 0)。
fn prefix_len(name: &[u8]) -> usize {
    if cfg!(windows) && name.len() >= 2 && name[1] == b':' && name[0].is_ascii_alphabetic() {
        2
    } else {
        0
    }
}

/// gnulib の `last_component` (ドライブの接頭辞と先頭の区切りを飛ばす。末尾の区切りは残す)。
fn last_component(name: &[u8]) -> &[u8] {
    let prefix = prefix_len(name);
    let mut base = name[prefix..]
        .iter()
        .position(|&b| !is_sep(b))
        .map_or(name.len(), |i| prefix + i);
    let mut last_was_slash = false;
    for (i, &b) in name.iter().enumerate().skip(base) {
        if is_sep(b) {
            last_was_slash = true;
        } else if last_was_slash {
            base = i;
            last_was_slash = false;
        }
    }
    &name[base..]
}

/// gnulib の `dot_or_dotdot`: `.`・`..` (の後に区切りが続くものを含む) か。
fn dot_or_dotdot(name: &[u8]) -> bool {
    if name.first() != Some(&b'.') {
        return false;
    }
    let sep = name.get(1 + usize::from(name.get(1) == Some(&b'.')));
    sep.is_none_or(|&b| is_sep(b))
}

/// コマンドラインの名前が `.`・`..` を指すので拒否するか (GNU の
/// `dot_or_dotdot (last_component (name))`)。Windows では、ドライブの作業ディレクトリを指す
/// `C:` (接頭辞だけ) と、`.` と空白だけの名前 ([`dots_and_spaces`]) も拒否する (GNU には無い。
/// `.` と同じく作業ディレクトリや親を丸ごと消さないため)。
fn refuse_dot(name: &[u8]) -> bool {
    let last = last_component(name);
    dot_or_dotdot(last)
        || (prefix_len(name) > 0 && prefix_len(name) == name.len())
        || (cfg!(windows) && dots_and_spaces(last))
}

/// 最後の要素 (末尾の区切りを除く) が `.` と空白だけでできているか (`...`・`. `・`.. `)。Win32 は
/// 最後の要素の末尾の `.`・空白を取り除くため、これらは `.`・`..` と同じく作業ディレクトリや親を
/// 指しうる。
fn dots_and_spaces(last: &[u8]) -> bool {
    let end = last.iter().rposition(|&b| !is_sep(b)).map_or(0, |i| i + 1);
    end > 0 && last[..end].iter().all(|&b| b == b'.' || b == b' ')
}

/// gnulib の `file_name_concat (dir, "..")`。
fn parent_name(dir: &[u8]) -> Vec<u8> {
    let base = last_component(dir);
    let base_start = dir.len() - base.len();
    // base_len: 末尾の区切りを除いた長さ (1 文字は残す)
    let mut base_len = base.len();
    while base_len > 1 && is_sep(base[base_len - 1]) {
        base_len -= 1;
    }
    let dir_len = base_start + base_len;
    let mut out = dir[..dir_len].to_vec();
    if base_len > 0 && !is_sep(dir[dir_len - 1]) {
        out.push(b'/');
    }
    out.extend_from_slice(b"..");
    out
}

/// 処理全体の状態。
struct Rm {
    ignore_missing: bool,
    interactive: Interactive,
    one_file_system: bool,
    remove_empty_dirs: bool,
    recursive: bool,
    preserve_all_root: bool,
    /// `-r --preserve-root` のときの `/` のデバイスと i-node 番号 (Windows では常に `None`)。
    root_dev_ino: Option<DevIno>,
    /// `-r --preserve-root` か (Windows ではドライブ・共有のルートの判定に使う)。
    preserve_root: bool,
    /// 標準入力が端末か (または `---presume-input-tty`)。必要になるまで調べない。
    stdin_tty: Option<bool>,
    presume_tty: bool,
    /// どのファイルにも書き込めるか (root)。必要になるまで調べない。
    can_write_any: Option<bool>,
    /// 走査中の祖先のディレクトリごとの、中身を消せなかった印 (GNU の `fts_number`)。
    /// 添字は深さ。
    marked: Vec<bool>,
    /// `-v` のときの標準出力。
    out: Option<Out>,
    /// 標準出力が端末なら行ごとに書き出す (stdio の行バッファ)。
    line_buffered: bool,
    /// 終了時の書き出しより前に起きた最初の書き込みエラー。
    write_error: Option<io::Error>,
    /// 問い合わせの応答の読み手。
    input: input::Input,
    utf8: bool,
}

impl Rm {
    fn new(opts: &Options, root_dev_ino: Option<DevIno>, utf8: bool) -> Rm {
        // 標準出力は -v のときだけ使う。複製できなくても (EMFILE 等) 処理は続け、終了時に
        // 書き込みエラーとして報告する
        let (out, write_error, line_buffered) = match opts.verbose.then(fsh_common::stdout_file) {
            None => (None, None, false),
            Some(Ok(file)) => {
                use std::io::IsTerminal;
                let tty = file.is_terminal();
                (Some(Out::new(PROG, file)), None, tty)
            }
            Some(Err(e)) => (None, Some(e), false),
        };
        Rm {
            ignore_missing: opts.ignore_missing,
            interactive: opts.interactive,
            one_file_system: opts.one_file_system,
            remove_empty_dirs: opts.remove_empty_dirs,
            recursive: opts.recursive,
            preserve_all_root: opts.preserve_all_root,
            root_dev_ino,
            preserve_root: opts.recursive && opts.preserve_root,
            stdin_tty: None,
            presume_tty: opts.presume_tty,
            can_write_any: None,
            marked: Vec::new(),
            out,
            line_buffered,
            write_error,
            input: input::Input::default(),
            utf8,
        }
    }

    /// GNU の `rm`: コマンドラインの各ファイルを走査して削除する。すべて成功したら真。
    fn remove_files(&mut self, files: &[OsString]) -> bool {
        let opts = fts::Options {
            follow: Follow::Physical,
            xdev: self.one_file_system,
            postorder: true,
            nostat: true,
        };
        let mut status = Status::Ok;
        let result = fts::walk(files, &opts, |ent| {
            let (s, action) = self.visit(ent);
            // GNU の UPDATE_STATUS
            if s == Status::Error || (s == Status::Declined && status == Status::Ok) {
                status = s;
            }
            action
        });
        if let Err(e) = result {
            self.report_error(format!("fts_read failed: {}", io_error_message(&e.error)));
            status = Status::Error;
        }
        status != Status::Error
    }

    /// GNU の `quoteaf`。
    fn quote(&self, path: &[u8]) -> String {
        shell_quote(path, Style::Always, self.utf8)
    }

    /// エラーメッセージを表示する (GNU の `error` と同じく、先に溜めた出力を書き出す)。
    fn report_error(&mut self, msg: impl std::fmt::Display) {
        if let Some(out) = &mut self.out {
            if let Err(e) = out.flush() {
                self.write_error.get_or_insert(e);
            }
        }
        fsh_common::report_error(PROG, msg);
    }

    /// `cannot remove 'path': 理由`。
    fn cannot_remove(&mut self, path: &[u8], e: &io::Error) {
        let msg = format!(
            "cannot remove {}: {}",
            self.quote(path),
            io_error_message(e)
        );
        self.report_error(msg);
    }

    /// 深さ `level` の項目の祖先に、中身を消せなかった印を付ける (GNU の `mark_ancestor_dirs`)。
    fn mark_ancestors(&mut self, level: usize) {
        let end = level.min(self.marked.len());
        for m in self.marked[..end].iter_mut().rev() {
            if *m {
                break;
            }
            *m = true;
        }
    }

    fn stdin_tty(&mut self) -> bool {
        let presume = self.presume_tty;
        *self.stdin_tty.get_or_insert_with(|| {
            presume || fsh_common::stdin_file().is_ok_and(|f| std::io::IsTerminal::is_terminal(&f))
        })
    }

    fn can_write_any(&mut self) -> bool {
        *self
            .can_write_any
            .get_or_insert_with(sys::can_write_any_file)
    }

    /// 1 つの項目を処理する (GNU の `rm_fts`)。結果と走査の指示を返す。
    fn visit(&mut self, ent: &mut Entry<'_>) -> (Status, Action) {
        match ent.info() {
            Info::Dir => self.visit_dir(ent),
            Info::DirPost | Info::DirNotRead(_) => (self.visit_dir_post(ent), Action::Continue),
            Info::File | Info::NoStatNeeded | Info::NoStat(_) | Info::DanglingSymlink => {
                let mut ds = DirStatus::Unknown;
                let s = self.prompt(ent, false, PromptAction::RemoveDir, &mut ds, false);
                if !s.proceed() {
                    return (s, Action::Continue);
                }
                (self.excise(ent, false), Action::Continue)
            }
            Info::Cycle => {
                // GNU の emit_cycle_warning
                let msg = format!(
                    "WARNING: Circular directory structure.\n\
                     This almost certainly means that you have a corrupted file system.\n\
                     NOTIFY YOUR SYSTEM MANAGER.\n\
                     The following directory is part of the cycle:\n  {}\n",
                    shell_quote(ent.path(), Style::IfNeeded, self.utf8)
                );
                self.report_error(msg);
                (Status::Error, Action::Skip)
            }
            Info::Error(e) => {
                let msg = format!(
                    "traversal failed: {}: {}",
                    shell_quote(ent.path(), Style::IfNeeded, self.utf8),
                    io_error_message(e)
                );
                self.marked.truncate(ent.level());
                self.report_error(msg);
                (Status::Error, Action::Continue)
            }
        }
    }

    /// pre-order のディレクトリ (GNU の `FTS_D`)。
    fn visit_dir(&mut self, ent: &mut Entry<'_>) -> (Status, Action) {
        let level = ent.level();
        let path = ent.path();
        let mut ds = DirStatus::Unknown;
        if !self.recursive
            && !(self.remove_empty_dirs
                && !matches!(get_dir_status(ent, &mut ds), DirStatus::NonEmpty))
        {
            // 再帰でなく、(-d で) 空でもないので削除できない
            let err = if self.remove_empty_dirs {
                errno::enotempty()
            } else {
                errno::eisdir()
            };
            self.cannot_remove(path, &err);
            self.mark_ancestors(level);
            return (Status::Error, Action::Skip);
        }
        if level == 0 {
            if let Some(s) = self.check_command_line_dir(ent) {
                return (s, Action::Skip);
            }
        }
        let mut s = self.prompt(ent, true, PromptAction::DescendIntoDir, &mut ds, false);
        let mut skip = false;
        if s == Status::Accepted && matches!(ds, DirStatus::Empty) {
            // 問い合わせで空とわかったディレクトリは、もう一度問い合わせずに削除する
            s = self.excise_dir(ent, None);
            skip = s == Status::Ok;
        }
        if !s.proceed() {
            self.mark_ancestors(level);
            skip = true;
        }
        if !skip {
            self.marked.truncate(level);
            self.marked.push(false);
        }
        (s, if skip { Action::Skip } else { Action::Continue })
    }

    /// コマンドラインのディレクトリだけに行う検査 (`.`・`..`、`--preserve-root`)。
    /// 削除しないなら結果を返す。
    fn check_command_line_dir(&mut self, ent: &Entry<'_>) -> Option<Status> {
        let path = ent.path();
        let accpath = osstr::to_bytes(ent_name(ent)).into_owned();
        if refuse_dot(&accpath) {
            let msg = format!(
                "refusing to remove {} or {} directory: skipping {}",
                self.quote(b"."),
                self.quote(b".."),
                self.quote(path)
            );
            self.report_error(msg);
            return Some(Status::Error);
        }
        if self.is_root(ent) {
            for msg in fts::root_dev_ino_warning(path, self.utf8) {
                self.report_error(msg);
            }
            return Some(Status::Error);
        }
        if self.preserve_all_root {
            let parent = parent_name(&accpath);
            match sys::lstat_dev(&parent) {
                Err(_) => {
                    let msg = format!(
                        "failed to stat {}: skipping {}",
                        self.quote(&parent),
                        self.quote(&accpath)
                    );
                    self.report_error(msg);
                    return Some(Status::Error);
                }
                Ok(dev) if dev != ent.root_dev() => {
                    let msg = format!(
                        "skipping {}, since it's on a different device",
                        self.quote(path)
                    );
                    self.report_error(msg);
                    self.report_error("and --preserve-root=all is in effect");
                    return Some(Status::Error);
                }
                Ok(_) => {}
            }
        }
        None
    }

    /// `--preserve-root` で守る `/` か (GNU の `ROOT_DEV_INO_CHECK`。`/` とデバイス・i-node 番号が
    /// 同じディレクトリ)。
    #[cfg(unix)]
    fn is_root(&self, ent: &Entry<'_>) -> bool {
        match (self.root_dev_ino, ent.stat()) {
            (Some(root), Some(st)) => self.preserve_root && st.dev_ino() == root,
            _ => false,
        }
    }

    /// `--preserve-root` で守るルートか (Windows。デバイス・i-node 番号が無いため、正規化した名前が
    /// ドライブや共有のルートかで判定する。`sys::is_root_dir`)。
    #[cfg(windows)]
    fn is_root(&self, ent: &Entry<'_>) -> bool {
        // Windows の root_dev_ino は常に None (fts::root_dev_ino)
        debug_assert!(self.root_dev_ino.is_none());
        self.preserve_root && sys::is_root_dir(ent.access_path())
    }

    /// post-order のディレクトリと読めなかったディレクトリ (GNU の `FTS_DP`・`FTS_DNR`)。
    fn visit_dir_post(&mut self, ent: &mut Entry<'_>) -> Status {
        let level = ent.level();
        let marked = self.marked.get(level).copied().unwrap_or(false);
        self.marked.truncate(level);
        if matches!(ent.info(), Info::DirPost)
            && self.one_file_system
            && level > 0
            && ent.stat().is_some_and(|st| st.dev() != ent.root_dev())
        {
            self.mark_ancestors(level);
            let msg = format!(
                "skipping {}, since it's on a different device",
                self.quote(ent.path())
            );
            self.report_error(msg);
            return Status::Error;
        }
        let mut ds = DirStatus::Unknown;
        let s = self.prompt(ent, true, PromptAction::RemoveDir, &mut ds, marked);
        if !s.proceed() {
            return s;
        }
        let dnr = match ent.info() {
            Info::DirNotRead(e) => Some(clone_error(e)),
            _ => None,
        };
        self.excise_dir(ent, dnr)
    }

    /// 削除してよいか問い合わせる (GNU の `prompt`)。
    fn prompt(
        &mut self,
        ent: &Entry<'_>,
        is_dir: bool,
        mode: PromptAction,
        ds: &mut DirStatus,
        marked: bool,
    ) -> Status {
        // 中身を消せなかった (断られた・失敗した) ディレクトリは問い合わせない
        if marked {
            return Status::Declined;
        }
        if self.interactive == Interactive::Never {
            return Status::Ok;
        }
        let mut st = StatCache::default();
        let mut dirent_type = if is_dir {
            DirentType::Dir
        } else {
            DirentType::Unknown
        };
        // GNU の write_protected (1: 書き込み禁止、0: 書き込める、-1: 判定できない) と wp_errno
        let mut write_protected: i32 = 0;
        let mut wp_err: Option<io::Error> = None;
        if !self.ignore_missing && (self.interactive == Interactive::Always || self.stdin_tty()) {
            match self.write_protected_non_symlink(ent, &mut st) {
                Ok(wp) => write_protected = i32::from(wp),
                Err(e) => {
                    write_protected = -1;
                    wp_err = Some(e);
                }
            }
        }
        if write_protected == 0 && self.interactive != Interactive::Always {
            return Status::Ok;
        }
        if write_protected >= 0 && dirent_type == DirentType::Unknown {
            match st.get(ent) {
                Ok(info) if s_islnk(info.mode) => dirent_type = DirentType::Lnk,
                Ok(info) if s_isdir(info.mode) => dirent_type = DirentType::Dir,
                Ok(_) => {}
                Err(e) => {
                    // `rm ''` などで起きる
                    write_protected = -1;
                    wp_err = Some(e);
                }
            }
        }
        if write_protected >= 0 {
            match dirent_type {
                // シンボリックリンクの権限には意味が無い
                DirentType::Lnk if self.interactive != Interactive::Always => return Status::Ok,
                // ディレクトリを削除しない (再帰でも -d でもない) なら問い合わせずに EISDIR
                DirentType::Dir
                    if !(self.recursive
                        || (self.remove_empty_dirs
                            && !matches!(get_dir_status(ent, ds), DirStatus::NonEmpty))) =>
                {
                    write_protected = -1;
                    wp_err = Some(match ds {
                        DirStatus::Error(e) => clone_error(e),
                        _ => errno::eisdir(),
                    });
                }
                _ => {}
            }
        }
        let path = ent.path();
        if write_protected < 0 {
            let e = wp_err.unwrap_or_else(|| io::Error::from(io::ErrorKind::Other));
            self.cannot_remove(path, &e);
            return Status::Error;
        }
        let quoted = self.quote(path);
        let wp = if write_protected > 0 {
            "write-protected "
        } else {
            ""
        };
        if dirent_type == DirentType::Dir
            && mode == PromptAction::DescendIntoDir
            && matches!(get_dir_status(ent, ds), DirStatus::NonEmpty)
        {
            write_prompt(&format!("{PROG}: descend into {wp}directory {quoted}? "));
        } else if let DirStatus::Error(e) = ds {
            if !(self.remove_empty_dirs && errno::is_eacces(e)) {
                let e = clone_error(e);
                self.cannot_remove(path, &e);
                return Status::Error;
            }
            // -d で空の読めないディレクトリだけが削除できる。中へは進めないので、最初の
            // 問い合わせ (中へ進むか) はしない
            if mode == PromptAction::DescendIntoDir {
                return Status::Ok;
            }
            write_prompt(&format!(
                "{PROG}: attempt removal of inaccessible directory {quoted}? "
            ));
        } else {
            let info = match st.get(ent) {
                Ok(info) => info,
                Err(e) => {
                    self.cannot_remove(path, &e);
                    return Status::Error;
                }
            };
            write_prompt(&format!(
                "{PROG}: remove {wp}{} {quoted}? ",
                file_type(&info)
            ));
        }
        if self.input.yesno() {
            Status::Accepted
        } else {
            Status::Declined
        }
    }

    /// 書き込み禁止の (シンボリックリンクでない) ファイルか (GNU の
    /// `write_protected_non_symlink`)。
    fn write_protected_non_symlink(
        &mut self,
        ent: &Entry<'_>,
        st: &mut StatCache,
    ) -> io::Result<bool> {
        if self.can_write_any() {
            return Ok(false);
        }
        if s_islnk(st.get(ent)?.mode) {
            return Ok(false);
        }
        ent.access_write().map(|w| !w)
    }

    /// ディレクトリ以外を削除する (GNU の `excise`)。
    fn excise(&mut self, ent: &Entry<'_>, is_dir: bool) -> Status {
        self.excise_inner(ent, is_dir, None)
    }

    /// ディレクトリを削除する。`dnr` は読めなかったディレクトリのときの走査のエラー。
    fn excise_dir(&mut self, ent: &Entry<'_>, dnr: Option<io::Error>) -> Status {
        self.excise_inner(ent, true, dnr)
    }

    fn excise_inner(&mut self, ent: &Entry<'_>, is_dir: bool, dnr: Option<io::Error>) -> Status {
        let path = ent.path();
        let err = match ent.remove(is_dir) {
            Ok(()) => {
                self.verbose(path, is_dir);
                return Status::Ok;
            }
            Err(e) => e,
        };
        if self.ignore_missing && errno::nonexistent(&err) {
            return Status::Ok;
        }
        // 読めないディレクトリの削除の失敗 (空でない等) は、意味の分かる走査のエラーで表示する
        let err = match dnr {
            Some(d) if errno::replace_for_unreadable(&err) => d,
            _ => err,
        };
        self.cannot_remove(path, &err);
        self.mark_ancestors(ent.level());
        Status::Error
    }

    /// `-v` の表示。
    fn verbose(&mut self, path: &[u8], is_dir: bool) {
        if self.out.is_none() {
            return;
        }
        let quoted = self.quote(path);
        let Some(out) = &mut self.out else {
            return;
        };
        let head: &[u8] = if is_dir {
            b"removed directory "
        } else {
            b"removed "
        };
        let mut r = out
            .write(head)
            .and_then(|()| out.write(quoted.as_bytes()))
            .and_then(|()| out.write(b"\n"));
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
            self.report_error(msg);
        }
        let written = self.finish_stdout();
        if ok && written && stdin_error.is_none() {
            0
        } else {
            1
        }
    }

    /// 溜めている `-v` の出力を書き出す。書き込みに失敗していれば GNU の `close_stdout` と
    /// 同じく `write error` を表示して偽を返す (EPIPE なら静かに真を返す)。
    fn finish_stdout(&mut self) -> bool {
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

/// GNU の `get_dir_status`: まだ調べていなければ調べて、結果を返す。
fn get_dir_status<'a>(ent: &Entry<'_>, ds: &'a mut DirStatus) -> &'a DirStatus {
    if matches!(ds, DirStatus::Unknown) {
        *ds = ent.dir_status();
    }
    ds
}

/// コマンドラインのファイルの、処理に使う名前 (GNU の `fts_accpath`)。
#[cfg(unix)]
fn ent_name<'a>(ent: &Entry<'a>) -> &'a std::ffi::OsStr {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::OsStr::from_bytes(ent.name().to_bytes())
}

/// コマンドラインのファイルの、処理に使う名前 (GNU の `fts_accpath`)。
#[cfg(windows)]
fn ent_name<'a>(ent: &Entry<'a>) -> &'a std::ffi::OsStr {
    ent.access_path().as_os_str()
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

    #[test]
    fn last_component_like_gnulib() {
        assert_eq!(last_component(b"a/b"), b"b");
        assert_eq!(last_component(b"a/b/"), b"b/");
        assert_eq!(last_component(b"/"), b"");
        assert_eq!(last_component(b"//a//"), b"a//");
        assert_eq!(last_component(b"."), b".");
        assert_eq!(last_component(b""), b"");
    }

    #[test]
    fn dot_or_dotdot_like_gnulib() {
        for yes in [&b"."[..], b"..", b"./", b"../", b".//"] {
            assert!(dot_or_dotdot(yes), "{yes:?}");
        }
        for no in [&b""[..], b".a", b"..a", b"...", b"a", b"/"] {
            assert!(!dot_or_dotdot(no), "{no:?}");
        }
    }

    #[test]
    fn parent_name_like_file_name_concat() {
        assert_eq!(parent_name(b"a"), b"a/..");
        assert_eq!(parent_name(b"a/"), b"a/..");
        assert_eq!(parent_name(b"x/a"), b"x/a/..");
        assert_eq!(parent_name(b"/"), b"/..");
        assert_eq!(parent_name(b"//"), b"//..");
        assert_eq!(parent_name(b"/a"), b"/a/..");
    }

    /// Windows では `\\` も区切りで、ドライブの接頭辞 (`C:`) を飛ばす。
    #[cfg(windows)]
    #[test]
    fn windows_separators_and_drive_prefix() {
        assert_eq!(last_component(b"a\\b"), b"b");
        assert_eq!(last_component(b"a\\b\\"), b"b\\");
        assert_eq!(last_component(b"C:.."), b"..");
        assert_eq!(last_component(b"C:\\"), b"");
        for yes in [
            &b".."[..],
            b"..\\",
            b".\\",
            b"d\\..",
            b"d/..\\",
            b"C:..",
            b"C:.",
            b"C:",
            b"c:\\x\\..",
            b"...",
            b". ",
            b".. ",
            b"d\\...\\",
            b" .",
        ] {
            assert!(refuse_dot(yes), "{yes:?}");
        }
        for no in [
            &b"C:\\"[..],
            b"\\",
            b"C:x",
            b"..x",
            b"d\\..x",
            b"x\\",
            b".a.",
            b"a .",
        ] {
            assert!(!refuse_dot(no), "{no:?}");
        }
        // gnulib の file_name_concat は末尾の区切りを除いた長さ (base_len) まで写し、足す区切りは
        // 常に `/` (Unix の `a/` → `a/..` と同じ)
        assert_eq!(parent_name(b"a\\"), b"a/..");
        assert_eq!(parent_name(b"x\\a\\\\"), b"x\\a/..");
        assert_eq!(parent_name(b"x\\a"), b"x\\a/..");
    }

    /// Windows の `--preserve-root` の判定 (実際に削除はしない)。
    #[cfg(windows)]
    #[test]
    fn windows_root_detection() {
        use std::path::Path;
        for root in [
            "C:\\",
            "\\",
            "/",
            "C:/",
            "C:\\..",
            "\\x\\..",
            "C:\\nonexist\\..",
            "C:\\a\\b\\..\\..\\.",
            "C:\\x\\...",
        ] {
            assert!(sys::is_root_name(Path::new(root)), "{root}");
        }
        for not in ["C:\\x", "x", "..", ".", "C:", "\\x\\..\\y", "C:\\a\\b\\.."] {
            assert!(!sys::is_root_name(Path::new(not)), "{not}");
        }
        // 正規化してルートになる名前
        let drive_root = std::env::temp_dir()
            .ancestors()
            .last()
            .unwrap()
            .to_path_buf();
        assert!(sys::is_root_dir(&drive_root), "{drive_root:?}");
        assert!(sys::is_root_dir(Path::new("\\")));
        assert!(sys::is_root_dir(Path::new("/")));
        assert!(!sys::is_root_dir(&std::env::temp_dir()));
        let mut up = std::env::temp_dir();
        for _ in 0..64 {
            up.push("..");
        }
        assert!(sys::is_root_dir(&up), "{up:?}");
    }

    /// `subst` のドライブのルートは、正規化すると親を持つ名前になるが守る。
    #[cfg(windows)]
    #[test]
    fn windows_subst_drive_root() {
        use std::path::Path;
        use std::process::Command;

        /// テストの後に必ず `subst X: /D` で外す。
        struct Unsubst;
        impl Drop for Unsubst {
            fn drop(&mut self) {
                let _ = Command::new("subst").args(["X:", "/D"]).status();
            }
        }

        // X: が使用中なら飛ばす
        if Path::new("X:\\").exists() {
            return;
        }
        let target = std::env::temp_dir().join(format!("fsh-rm-subst-{}", std::process::id()));
        std::fs::create_dir_all(&target).unwrap();
        let ok = Command::new("subst")
            .arg("X:")
            .arg(&target)
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            let _guard = Unsubst;
            assert!(sys::is_root_dir(Path::new("X:\\")));
            assert!(sys::is_root_dir(Path::new("X:/")));
            assert!(!sys::is_root_dir(Path::new("X:\\sub")));
        }
        let _ = std::fs::remove_dir(&target);
    }

    #[test]
    fn shell_escape_does_not_quote_colon() {
        assert_eq!(shell_escape(b"-a:b", false), "-a:b");
        assert_eq!(shell_escape(b"-foo", false), "-foo");
        assert_eq!(shell_escape(b"-a b", false), "'-a b'");
        assert_eq!(shell_escape(b"-a:b c", false), "'-a:b c'");
    }

    #[test]
    fn file_type_names() {
        let f = |mode, size| file_type(&FileInfo { mode, size });
        assert_eq!(f(filemode::S_IFREG | 0o644, 0), "regular empty file");
        assert_eq!(f(filemode::S_IFREG | 0o644, 1), "regular file");
        assert_eq!(f(filemode::S_IFDIR, 0), "directory");
        assert_eq!(f(filemode::S_IFLNK, 3), "symbolic link");
        assert_eq!(f(filemode::S_IFIFO, 0), "fifo");
        assert_eq!(f(filemode::S_IFSOCK, 0), "socket");
        assert_eq!(f(filemode::S_IFCHR, 0), "character special file");
        assert_eq!(f(filemode::S_IFBLK, 0), "block special file");
    }

    /// `--preserve-root` の判定 (実際の `/` を削除しようとはしない)。
    #[test]
    fn root_is_detected_by_dev_ino() {
        let root = fts::root_dev_ino().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let m = std::fs::metadata("/").unwrap();
            assert_eq!(
                root,
                Some(DevIno {
                    dev: m.dev(),
                    ino: m.ino()
                })
            );
            let tmp = std::fs::metadata(std::env::temp_dir()).unwrap();
            assert_ne!(
                root,
                Some(DevIno {
                    dev: tmp.dev(),
                    ino: tmp.ino()
                })
            );
        }
        #[cfg(windows)]
        assert_eq!(root, None);
    }
}
