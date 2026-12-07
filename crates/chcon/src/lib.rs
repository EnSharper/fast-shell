//! `chcon`: ファイルの SELinux のセキュリティコンテキストを変える (GNU coreutils 互換)。
//!
//! 本体 ([`run`]) と、runcon と共有する SELinux の処理 ([`selinux`]。libselinux の代わり) を持つ。
//! ディレクトリの走査 (GNU の fts) は [`fsh_common::fts`] で行う。

mod args;
pub mod selinux;

use std::io;

use args::{Command, Components, Options, ParseError, Spec};
use fsh_common::fts::{self, Action, DevIno, Entry, Follow, Info};
use fsh_common::out::Out;
use fsh_common::quote::{locale_quote_bytes, shell_quote, shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale};
use selinux::Context;

const PROG: &str = "chcon";

const HELP: &str = r"Usage: chcon [OPTION]... CONTEXT FILE...
  or:  chcon [OPTION]... [-u USER] [-r ROLE] [-l RANGE] [-t TYPE] FILE...
  or:  chcon [OPTION]... --reference=RFILE FILE...
Change the SELinux security context of each FILE to CONTEXT.
With --reference, change the security context of each FILE to that of RFILE.

Mandatory arguments to long options are mandatory for short options too.
      --dereference      affect the referent of each symbolic link (this is
                         the default), rather than the symbolic link itself
  -h, --no-dereference   affect symbolic links instead of any referenced file
  -u, --user=USER        set user USER in the target security context
  -r, --role=ROLE        set role ROLE in the target security context
  -t, --type=TYPE        set type TYPE in the target security context
  -l, --range=RANGE      set range RANGE in the target security context
      --no-preserve-root  do not treat '/' specially (the default)
      --preserve-root    fail to operate recursively on '/'
      --reference=RFILE  use RFILE's security context rather than specifying
                         a CONTEXT value
  -R, --recursive        operate on files and directories recursively
  -v, --verbose          output a diagnostic for every file processed

The following options modify how a hierarchy is traversed when the -R
option is also specified.  If more than one is specified, only the final
one takes effect.

  -H                     if a command line argument is a symbolic link
                         to a directory, traverse it
  -L                     traverse every symbolic link to a directory
                         encountered
  -P                     do not traverse any symbolic links (default)

      --help        display this help and exit
      --version     output version information and exit

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// コマンド本体。終了コードを返す。
pub fn run() -> i32 {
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
        Err(ParseError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
        Err(ParseError::Fatal(msg)) => {
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };
    let Some(mut chcon) = Chcon::new(&opts, utf8) else {
        return 1;
    };
    let ok = chcon.process_files(&opts);
    let written = chcon.finish();
    if ok && written {
        0
    } else {
        1
    }
}

/// 新しいコンテキストの決め方。
enum Target {
    /// コンテキスト全体 (`CONTEXT`・`--reference`。GNU の `specified_context`)。
    Full(Vec<u8>),
    /// 今のコンテキストの一部を変える (`-u`・`-r`・`-t`・`-l`)。
    Partial(Components),
}

/// 処理全体の状態。
struct Chcon {
    /// ファイルごとに借りるため `Rc` にする (`self` の可変の借用と同時に使う)。
    target: std::rc::Rc<Target>,
    /// 作業ディレクトリを保存・復帰できなかった (GNU はそこで終了する。以降のファイルは処理しない)。
    stopped: bool,
    recurse: bool,
    verbose: bool,
    follow: Follow,
    affect_symlink_referent: bool,
    /// `-R --preserve-root` のときの `/` のデバイスと i-node 番号。
    root_dev_ino: Option<DevIno>,
    /// `-v` のときの標準出力。
    out: Option<Out>,
    /// 終了時の書き出しより前に起きた最初の書き込みエラー (GNU の `ferror (stdout)` に当たる)。
    write_error: Option<io::Error>,
    utf8: bool,
}

impl Chcon {
    /// 新しいコンテキストを決めて準備する (GNU の main の後半)。エラーを表示したら `None`。
    fn new(opts: &Options, utf8: bool) -> Option<Chcon> {
        let target = match &opts.spec {
            Spec::Reference { file, conflicting } => {
                let context = match selinux::getfilecon(file) {
                    Ok(c) => c,
                    Err(e) => {
                        fsh_common::report_error(
                            PROG,
                            format!(
                                "failed to get security context of {}: {}",
                                shell_quote_os(file, Style::Always, utf8),
                                io_error_message(&e)
                            ),
                        );
                        return None;
                    }
                };
                if *conflicting {
                    fsh_common::getopt::report_usage_error(
                        PROG,
                        &fsh_common::getopt::UsageError(
                            "conflicting security context specifiers given".to_owned(),
                        ),
                    );
                    return None;
                }
                Target::Full(context)
            }
            Spec::Components(c) => Target::Partial(c.clone()),
            Spec::Context(context) => {
                if selinux::is_enabled() {
                    if let Err(e) = selinux::check_context(context) {
                        fsh_common::report_error(
                            PROG,
                            format!(
                                "invalid context: {}: {}",
                                locale_quote_bytes(context, utf8),
                                io_error_message(&e)
                            ),
                        );
                        return None;
                    }
                }
                Target::Full(context.clone())
            }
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
        // 標準出力は -v のときだけ使う (GNU も表示が無ければ何も書かず、閉じた標準出力でも
        // 成功する)。複製できなくても (EMFILE 等) 処理は続け、終了時に書き込みエラーとして報告する
        let (out, write_error) = match opts.verbose.then(fsh_common::stdout_file) {
            None => (None, None),
            Some(Ok(file)) => (Some(Out::new(PROG, file)), None),
            Some(Err(e)) => (None, Some(e)),
        };
        Some(Chcon {
            target: std::rc::Rc::new(target),
            stopped: false,
            recurse: opts.recurse,
            verbose: opts.verbose,
            follow: opts.follow,
            affect_symlink_referent: opts.affect_symlink_referent,
            root_dev_ino,
            out,
            write_error,
            utf8,
        })
    }

    /// コマンドラインの各ファイルを処理する (GNU の `process_files`)。すべて成功したら真。
    fn process_files(&mut self, opts: &Options) -> bool {
        let fts_opts = fts::Options {
            follow: self.follow,
            // -R ではディレクトリのコンテキストを中を処理した後に変える (GNU は `FTS_DP` で変える)
            postorder: self.recurse,
            // GNU は常に `FTS_NOSTAT`
            nostat: true,
            ..fts::Options::default()
        };
        let mut ok = true;
        let result = fts::walk(&opts.files, &fts_opts, |ent| {
            let (file_ok, action) = self.visit(ent);
            ok &= file_ok;
            action
        });
        // 作業ディレクトリのエラーで止めた後は表示しない (GNU はその時点で終了している)
        if let (Err(e), false) = (result, self.stopped) {
            self.report_error(format!("fts_read failed: {}", io_error_message(&e.error)));
            ok = false;
        }
        ok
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

    /// `--preserve-root` で `/` を処理しようとしたときの警告 (GNU の `ROOT_DEV_INO_WARN`)。
    fn warn_root(&mut self, path: &[u8]) {
        for msg in fts::root_dev_ino_warning(path, self.utf8) {
            self.report_error(msg);
        }
    }

    /// `/` と同じディレクトリか (GNU の `ROOT_DEV_INO_CHECK`)。
    fn is_root(&self, ent: &Entry<'_>) -> bool {
        match (self.root_dev_ino, ent.stat()) {
            (Some(root), Some(st)) => root == st.dev_ino(),
            _ => false,
        }
    }

    /// GNU の `cycle_warning_required`。
    fn cycle_warning_required(&self, level: usize) -> bool {
        match self.follow {
            Follow::Physical => true,
            Follow::CommandLine => level != 0,
            Follow::Logical => false,
        }
    }

    /// 1 つのファイルを処理する (GNU の `process_file`)。(成功したか, 走査の指示)。
    fn visit(&mut self, ent: &mut Entry<'_>) -> (bool, Action) {
        if self.stopped {
            return (false, Action::Skip);
        }
        let path = ent.path();
        // コマンドラインのファイルの `stat` の失敗は 1 度だけ `stat` し直す (GNU の `FTS_AGAIN`)
        if matches!(ent.info(), Info::NoStat(_)) && ent.level() == 0 {
            ent.restat();
        }
        let mut ok = true;
        let mut post = false;
        match ent.info() {
            Info::Dir => {
                if self.recurse {
                    if self.is_root(ent) {
                        // `chcon -R --preserve-root ... /` や `chcon -RH --preserve-root ... link-to-root`
                        self.warn_root(path);
                        return (false, Action::Skip);
                    }
                    return (true, Action::Continue);
                }
            }
            Info::DirPost => {
                if !self.recurse {
                    return (true, Action::Skip);
                }
                post = true;
            }
            Info::NoStat(e) => {
                let msg = format!(
                    "cannot access {}: {}",
                    self.quote(path),
                    io_error_message(e)
                );
                self.report_error(msg);
                ok = false;
            }
            Info::Error(e) => {
                let msg = format!(
                    "{}: {}",
                    shell_quote(path, Style::IfNeeded, self.utf8),
                    io_error_message(e)
                );
                self.report_error(msg);
                ok = false;
            }
            Info::DirNotRead(e) => {
                let msg = format!(
                    "cannot read directory {}: {}",
                    self.quote(path),
                    io_error_message(e)
                );
                self.report_error(msg);
                ok = false;
            }
            Info::Cycle => {
                if self.cycle_warning_required(ent.level()) {
                    // GNU の emit_cycle_warning
                    let msg = format!(
                        "WARNING: Circular directory structure.\n\
                         This almost certainly means that you have a corrupted file system.\n\
                         NOTIFY YOUR SYSTEM MANAGER.\n\
                         The following directory is part of the cycle:\n  {}\n",
                        shell_quote(path, Style::IfNeeded, self.utf8)
                    );
                    self.report_error(msg);
                    return (false, Action::Skip);
                }
            }
            Info::File | Info::NoStatNeeded | Info::DanglingSymlink => {}
        }

        // `chcon -LR --preserve-root` で `/` へのシンボリックリンクを見つけた場合
        if post && ok && self.is_root(ent) {
            self.warn_root(path);
            ok = false;
        }

        if ok {
            if self.verbose {
                let mut line = b"changing security context of ".to_vec();
                line.extend_from_slice(self.quote(path).as_bytes());
                line.push(b'\n');
                self.print(&line);
            }
            if !self.change_file_context(ent) {
                ok = false;
            }
        }
        (ok, Action::Skip)
    }

    /// コンテキストを変える (GNU の `change_file_context`)。成功したら真。
    ///
    /// GNU と同じく、エラーメッセージのファイル名は fts の `fts_accpath` にする: 木の中の
    /// ファイルでは名前だけ。ただし `-L` では GNU の fts は作業ディレクトリを移さない
    /// (`FTS_NOCHDIR`) ので、表示用の名前と同じ。
    fn change_file_context(&mut self, ent: &Entry<'_>) -> bool {
        let follow = self.affect_symlink_referent;
        let logical = self.follow == Follow::Logical;
        let name = if logical {
            ent.path().to_vec()
        } else {
            accpath(ent)
        };
        let target = std::rc::Rc::clone(&self.target);
        let mut file_context = None;
        let computed;
        let context: &[u8] = match &*target {
            Target::Full(c) => c,
            Target::Partial(components) => {
                match entry_getfilecon(ent, follow, logical) {
                    Ok(c) => file_context = Some(c),
                    Err(e) if selinux::is_enodata(&e) => {}
                    Err(e) => {
                        if !self.stop_if_cwd_error(&e) {
                            let msg = format!(
                                "failed to get security context of {}: {}",
                                self.quote(&name),
                                io_error_message(&e)
                            );
                            self.report_error(msg);
                        }
                        return false;
                    }
                }
                // コンテキストの無いファイルでは、一部だけの指定から決められない
                let Some(current) = &file_context else {
                    let msg = format!(
                        "can't apply partial context to unlabeled file {}",
                        self.quote(&name)
                    );
                    self.report_error(msg);
                    return false;
                };
                match self.compute_context_from_mask(current, components) {
                    Some(c) => {
                        computed = c;
                        &computed
                    }
                    None => return false,
                }
            }
        };
        if file_context.as_deref() == Some(context) {
            return true;
        }
        match entry_setfilecon(ent, context, follow, logical) {
            Ok(()) => true,
            Err(e) => {
                if !self.stop_if_cwd_error(&e) {
                    let msg = format!(
                        "failed to change context of {} to {}: {}",
                        self.quote(&name),
                        locale_quote_bytes(context, self.utf8),
                        io_error_message(&e)
                    );
                    self.report_error(msg);
                }
                false
            }
        }
    }

    /// 作業ディレクトリを保存・復帰できなかったエラーなら、表示して以降の処理を止める
    /// (GNU は表示して終了する。溜めた `-v` の出力は先に書き出し、終了は [`Chcon::finish`] の後)。
    fn stop_if_cwd_error(&mut self, e: &io::Error) -> bool {
        let Some(cwd) = selinux::CwdError::find(e) else {
            return false;
        };
        let msg = cwd.to_string();
        self.report_error(msg);
        self.stopped = true;
        true
    }

    /// 今のコンテキストの一部を変えたもの (GNU の `compute_context_from_mask`)。
    fn compute_context_from_mask(
        &mut self,
        current: &[u8],
        components: &Components,
    ) -> Option<Vec<u8>> {
        let mut context = match Context::new(current) {
            Ok(c) => c,
            Err(e) => {
                let msg = format!(
                    "failed to create security context: {}: {}",
                    locale_quote_bytes(current, self.utf8),
                    io_error_message(&e)
                );
                self.report_error(msg);
                return None;
            }
        };
        let mut ok = true;
        // GNU と同じ順 (user, range, role, type) に変え、失敗はすべて表示する
        let sets: [(&str, &Option<Vec<u8>>, selinux::Setter); 4] = [
            ("user", &components.user, Context::set_user),
            ("range", &components.range, Context::set_range),
            ("role", &components.role, Context::set_role),
            ("type", &components.type_, Context::set_type),
        ];
        for (comp, value, set) in sets {
            let Some(value) = value else { continue };
            if let Err(e) = set(&mut context, value) {
                let msg = format!(
                    "failed to set {comp} security context component to {}: {}",
                    locale_quote_bytes(value, self.utf8),
                    io_error_message(&e)
                );
                self.report_error(msg);
                ok = false;
            }
        }
        ok.then(|| context.to_bytes())
    }

    /// `-v` の 1 行を書く。
    fn print(&mut self, line: &[u8]) {
        let Some(out) = &mut self.out else {
            return;
        };
        // バッファが一杯になったときの書き出しの失敗も、GNU の stdio と同じく覚えておいて続ける
        if let Err(e) = out.write(line) {
            self.write_error.get_or_insert(e);
        }
    }

    /// 溜めている `-v` の出力を書き出す。書き込みに失敗していれば GNU の `close_stdout` と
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

/// 走査の起点 (`fts_cwd_fd`) からの相対名 (fts の `fts_accpath`)。
#[cfg(unix)]
fn accpath(ent: &Entry<'_>) -> Vec<u8> {
    ent.name().to_bytes().to_vec()
}

/// 走査の起点からの相対名 (Windows ではコマンドラインのファイルはその名前、木の中のファイルは
/// 名前だけ)。
#[cfg(windows)]
fn accpath(ent: &Entry<'_>) -> Vec<u8> {
    let path = ent.path();
    if ent.level() == 0 {
        return path.to_vec();
    }
    let start = path
        .iter()
        .rposition(|&b| b == b'/' || b == b'\\')
        .map_or(0, |p| p + 1);
    path[start..].to_vec()
}

/// 処理に使う名前 (記述子と、それからの相対名) で `f` を呼ぶ。
///
/// `-L` では GNU と同じく表示用の名前 (作業ディレクトリからの名前。GNU の fts は `FTS_LOGICAL`
/// では `FTS_NOCHDIR` になる) を使う (`/proc/self/fd/N/NAME` を経由しないぶん速い)。
/// `PATH_MAX` を超える名前は記述子からの相対名で処理する (GNU は `ENAMETOOLONG` で失敗する)。
#[cfg(unix)]
fn with_name<T>(
    ent: &Entry<'_>,
    logical: bool,
    f: impl FnOnce(std::os::fd::RawFd, &std::ffi::CStr) -> T,
) -> T {
    let path = ent.path();
    if logical && ent.level() > 0 && path.len() < libc::PATH_MAX as usize {
        if let Ok(path) = std::ffi::CString::new(path) {
            return f(libc::AT_FDCWD, &path);
        }
    }
    f(ent.dir_fd(), ent.name())
}

#[cfg(unix)]
fn entry_getfilecon(ent: &Entry<'_>, follow: bool, logical: bool) -> io::Result<Vec<u8>> {
    with_name(ent, logical, |fd, name| {
        selinux::getfilecon_at(fd, name, follow)
    })
}

#[cfg(unix)]
fn entry_setfilecon(
    ent: &Entry<'_>,
    context: &[u8],
    follow: bool,
    logical: bool,
) -> io::Result<()> {
    with_name(ent, logical, |fd, name| {
        selinux::setfilecon_at(fd, name, context, follow)
    })
}

/// Windows には SELinux が無い (GNU を libselinux 無しでビルドした場合と同じく `ENOTSUP`)。
#[cfg(windows)]
fn entry_getfilecon(_ent: &Entry<'_>, _follow: bool, _logical: bool) -> io::Result<Vec<u8>> {
    Err(selinux::not_supported())
}

#[cfg(windows)]
fn entry_setfilecon(
    _ent: &Entry<'_>,
    _context: &[u8],
    _follow: bool,
    _logical: bool,
) -> io::Result<()> {
    Err(selinux::not_supported())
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
