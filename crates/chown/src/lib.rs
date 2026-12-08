//! `chown` / `chgrp`: ファイルの所有者・グループを変える (GNU coreutils 互換)。
//!
//! GNU と同じく 2 つのコマンドの本体を共有する (GNU の `chown-core.c` に当たる)。`chgrp` は
//! 別のクレート (`crates/chgrp`) から [`run`] を [`Mode::Chgrp`] で呼ぶ。
//!
//! 1 つのファイルの処理 ([`Chown::visit`]。GNU の `change_file_owner`) はプラットフォームに
//! 依存しない。ディレクトリの走査 (GNU の fts) は [`fsh_common::fts`] で行い、ファイルごとの
//! 所有者の変更 ([`EntryOps`]) と名前の解決は `sys` にある (Unix ではディレクトリの記述子を
//! 使った `fchownat`、Windows では失敗させる)。

mod args;
#[cfg_attr(unix, path = "sys_unix.rs")]
#[cfg_attr(windows, path = "sys_windows.rs")]
mod sys;
mod userspec;

use std::collections::BTreeMap;
use std::io;

use args::{Command, Options, ParseError, Spec, Verbosity};
use fsh_common::filemode::s_islnk;
use fsh_common::fts::{self, Action, DevIno, Entry, Follow, Info};
use fsh_common::out::Out;
use fsh_common::quote::{locale_quote_bytes, shell_quote, shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale};

/// 変えない ID (C の `(uid_t) -1`)。
pub(crate) use fsh_common::ids::NO_ID;

/// どちらのコマンドとして動くか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Chown,
    Chgrp,
}

impl Mode {
    /// エラーメッセージ・`--version` に使うプログラム名。
    fn prog(self) -> &'static str {
        match self {
            Mode::Chown => "chown",
            Mode::Chgrp => "chgrp",
        }
    }

    fn help(self) -> &'static str {
        match self {
            Mode::Chown => CHOWN_HELP,
            Mode::Chgrp => CHGRP_HELP,
        }
    }
}

const CHOWN_HELP: &str = r#"Usage: chown [OPTION]... [OWNER][:[GROUP]] FILE...
  or:  chown [OPTION]... --reference=RFILE FILE...
Change the owner and/or group of each FILE to OWNER and/or GROUP.
With --reference, change the owner and group of each FILE to those of RFILE.

  -c, --changes          like verbose but report only when a change is made
  -f, --silent, --quiet  suppress most error messages
  -v, --verbose          output a diagnostic for every file processed
      --dereference      affect the referent of each symbolic link (this is
                         the default), rather than the symbolic link itself
  -h, --no-dereference   affect symbolic links instead of any referenced file
                         (useful only on systems that can change the
                         ownership of a symlink)
      --from=CURRENT_OWNER:CURRENT_GROUP
                         change the owner and/or group of each file only if
                         its current owner and/or group match those specified
                         here.  Either may be omitted, in which case a match
                         is not required for the omitted attribute
      --no-preserve-root  do not treat '/' specially (the default)
      --preserve-root    fail to operate recursively on '/'
      --reference=RFILE  use RFILE's owner and group rather than specifying
                         OWNER:GROUP values.  RFILE is always dereferenced.
  -R, --recursive        operate on files and directories recursively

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

Owner is unchanged if missing.  Group is unchanged if missing, but changed
to login group if implied by a ':' following a symbolic OWNER.
OWNER and GROUP may be numeric as well as symbolic.

Examples:
  chown root /u        Change the owner of /u to "root".
  chown root:staff /u  Likewise, but also change its group to "staff".
  chown -hR root /u    Change the owner of /u and subfiles to "root".

fast-shell: <https://github.com/EnSharper/fast-shell>
"#;

const CHGRP_HELP: &str = r#"Usage: chgrp [OPTION]... GROUP FILE...
  or:  chgrp [OPTION]... --reference=RFILE FILE...
Change the group of each FILE to GROUP.
With --reference, change the group of each FILE to that of RFILE.

  -c, --changes          like verbose but report only when a change is made
  -f, --silent, --quiet  suppress most error messages
  -v, --verbose          output a diagnostic for every file processed
      --dereference      affect the referent of each symbolic link (this is
                         the default), rather than the symbolic link itself
  -h, --no-dereference   affect symbolic links instead of any referenced file
                         (useful only on systems that can change the
                         ownership of a symlink)
      --no-preserve-root  do not treat '/' specially (the default)
      --preserve-root    fail to operate recursively on '/'
      --reference=RFILE  use RFILE's group rather than specifying a GROUP.
                         RFILE is always dereferenced if a symbolic link.
  -R, --recursive        operate on files and directories recursively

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

Examples:
  chgrp staff /u      Change the group of /u to "staff".
  chgrp -hR staff /u  Change the group of /u and subfiles to "staff".

fast-shell: <https://github.com/EnSharper/fast-shell>
"#;

/// コマンド本体。終了コードを返す。
pub fn run(mode: Mode) -> i32 {
    // 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに続ける
    fsh_common::signal::ignore_sigpipe();
    let prog = mode.prog();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let parsed = args::parse(
        mode,
        std::env::args_os().skip(1),
        posixly_correct,
        utf8,
        |value| parse_user_spec_or_warn(prog, value, utf8).map(|spec| (spec.uid, spec.gid)),
    );
    let opts = match parsed {
        Ok(Command::Run(opts)) => opts,
        Ok(Command::Help) => return write_stdout(prog, mode.help().as_bytes()),
        Ok(Command::Version) => {
            return write_stdout(
                prog,
                format!("{prog} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes(),
            )
        }
        Err(ParseError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(prog, &e);
            return 1;
        }
        Err(ParseError::Fatal(msg)) => {
            fsh_common::report_error(prog, msg);
            return 1;
        }
    };
    let Some(mut chown) = Chown::new(mode, &opts, utf8) else {
        return 1;
    };
    let ok = chown.process_files(&opts);
    let written = chown.finish();
    if ok && written {
        0
    } else {
        1
    }
}

/// `[USER][:GROUP]` を解釈する。`.` を区切りとして解釈した場合は警告を表示して続ける。
/// 解釈できなければ、表示するエラーの文面 (`invalid user: 'X'` 等) を返す。
fn parse_user_spec_or_warn(
    prog: &str,
    value: &[u8],
    utf8: bool,
) -> Result<userspec::UserSpec, String> {
    match userspec::parse_user_spec(value) {
        userspec::Parsed::Ok { spec, warn } => {
            if warn {
                fsh_common::report_error(
                    prog,
                    format!(
                        "warning: '.' should be ':': {}",
                        locale_quote_bytes(value, utf8)
                    ),
                );
            }
            Ok(spec)
        }
        userspec::Parsed::Err(e) => Err(format!("{e}: {}", locale_quote_bytes(value, utf8))),
    }
}

/// 変更の前後の比較と表示に使う `stat` の値 (`struct stat` の一部)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileStat {
    pub mode: u32,
    pub dev: u64,
    pub ino: u64,
    pub uid: u32,
    pub gid: u32,
}

/// GNU の `restricted_chown` の結果 (`enum RCH_status`)。
#[derive(Debug)]
#[cfg_attr(
    windows,
    expect(
        dead_code,
        reason = "Windows では restricted_chown を行わず、常に DoOrdinaryChown を返す"
    )
)]
pub(crate) enum Rch {
    /// `fchown` と `close` が成功した (`RC_ok`)。
    Ok,
    /// 開いたファイルが `stat` したものと違った (`RC_inode_changed`)。
    InodeChanged,
    /// 開けない・開くべきでないので、通常の `chown` に任せる (`RC_do_ordinary_chown`)。
    DoOrdinaryChown,
    /// `open`・`fstat`・`fchown`・`close` が失敗した (`RC_error`)。
    Error(io::Error),
}

/// 1 つのファイルへの操作 (プラットフォームごとの実装。`sys` で [`Entry`] に実装する)。
pub(crate) trait EntryOps {
    /// 所有者とグループを変える (`follow` なら GNU の `chownat`、偽なら `lchownat`)。
    fn chown(&mut self, uid: u32, gid: u32, follow: bool) -> io::Result<()>;
    /// シンボリックリンクを辿って `stat` する。
    fn stat_follow(&mut self) -> io::Result<FileStat>;
    /// `--from` で、`stat` の後のすり替えを避けて変える (GNU の `restricted_chown`)。
    fn restricted_chown(
        &mut self,
        orig: &FileStat,
        uid: u32,
        gid: u32,
        required_uid: u32,
        required_gid: u32,
    ) -> Rch;
}

/// GNU の `enum Change_status`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChangeStatus {
    NotApplied,
    Succeeded,
    Failed,
    NoChangeRequested,
}

/// 処理全体の状態 (GNU の `struct Chown_option` と、変更する ID)。
pub(crate) struct Chown {
    mode: Mode,
    uid: u32,
    gid: u32,
    required_uid: u32,
    required_gid: u32,
    /// 表示用の新しい所有者・グループの名前。
    user_name: Option<Vec<u8>>,
    group_name: Option<Vec<u8>>,
    recurse: bool,
    silent: bool,
    verbosity: Verbosity,
    follow: Follow,
    affect_symlink_referent: bool,
    /// `-R --preserve-root` のときの `/` のデバイスと i-node 番号。
    root_dev_ino: Option<DevIno>,
    /// `-c`・`-v` のときの標準出力。
    out: Option<Out>,
    /// 終了時の書き出しより前に起きた最初の書き込みエラー (GNU の `ferror (stdout)` に当たる)。
    write_error: Option<io::Error>,
    /// 表示の引用で UTF-8 の文字をそのまま出すか。
    utf8: bool,
    /// `-v` の表示で引いた名前 (ファイルごとに `getpwuid`・`getgrgid` しないよう覚えておく。
    /// `HashMap` は起動時に乱数の種を取るので使わない)。
    user_names: BTreeMap<u32, Vec<u8>>,
    group_names: BTreeMap<u32, Vec<u8>>,
}

/// [`Chown::visit`] の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Visit {
    /// 成功したか (GNU の `change_file_owner` の戻り値)。
    pub ok: bool,
    pub action: Action,
}

impl Chown {
    /// 所有者の指定を解釈して準備する。エラーを表示したら `None` (終了コード 1)。
    fn new(mode: Mode, opts: &Options, utf8: bool) -> Option<Chown> {
        let prog = mode.prog();
        let mut uid = NO_ID;
        let gid;
        let mut user_name = None;
        let mut group_name = None;
        match &opts.spec {
            Spec::Reference(rfile) => match sys::reference_ids(rfile) {
                Ok((u, g)) => {
                    if mode == Mode::Chown {
                        uid = u;
                        user_name = Some(userspec::uid_to_name(u));
                    }
                    gid = g;
                    group_name = Some(userspec::gid_to_name(g));
                }
                Err(e) => {
                    fsh_common::report_error(
                        prog,
                        format!(
                            "failed to get attributes of {}: {}",
                            shell_quote_os(rfile, Style::Always, utf8),
                            io_error_message(&e)
                        ),
                    );
                    return None;
                }
            },
            Spec::Operand(text) if mode == Mode::Chown => {
                match parse_user_spec_or_warn(prog, text, utf8) {
                    Ok(spec) => {
                        uid = spec.uid;
                        gid = spec.gid;
                        user_name = spec.user_name;
                        group_name = spec.group_name;
                    }
                    Err(msg) => {
                        fsh_common::report_error(prog, msg);
                        return None;
                    }
                }
                // グループだけを指定したときも `ownership of ... :GROUP` の形で表示する
                // (GNU と同じく、数字の所有者と名前のグループを指定した場合も)
                if user_name.is_none() && group_name.is_some() {
                    user_name = Some(Vec::new());
                }
            }
            Spec::Operand(text) => {
                if !text.is_empty() {
                    group_name = Some(text.clone());
                }
                match userspec::parse_group(text) {
                    Some(g) => gid = g,
                    None => {
                        fsh_common::report_error(
                            prog,
                            format!("invalid group: {}", locale_quote_bytes(text, utf8)),
                        );
                        return None;
                    }
                }
            }
        }
        let root_dev_ino = if opts.recurse && opts.preserve_root {
            match fts::root_dev_ino() {
                Ok(dev_ino) => dev_ino,
                Err(e) => {
                    fsh_common::report_error(
                        prog,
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
                Some(Ok(file)) => (Some(Out::new(prog, file)), None),
                Some(Err(e)) => (None, Some(e)),
            };
        Some(Chown {
            mode,
            uid,
            gid,
            required_uid: opts.required_uid,
            required_gid: opts.required_gid,
            user_name,
            group_name,
            recurse: opts.recurse,
            silent: opts.silent,
            verbosity: opts.verbosity,
            follow: opts.follow,
            affect_symlink_referent: opts.affect_symlink_referent,
            root_dev_ino,
            out,
            write_error,
            utf8,
            user_names: BTreeMap::new(),
            group_names: BTreeMap::new(),
        })
    }

    /// コマンドラインの各ファイルを処理する (GNU の `chown_files`)。すべて成功したら真。
    fn process_files(&mut self, opts: &Options) -> bool {
        // `stat` は必要なときだけ行う (GNU の `FTS_NOSTAT`)
        let need_stat = self.required_uid != NO_ID
            || self.required_gid != NO_ID
            || self.affect_symlink_referent
            || self.verbosity != Verbosity::Off;
        let fts_opts = fts::Options {
            follow: self.follow,
            // -R ではディレクトリの所有者を中を処理した後に変える (GNU は `FTS_DP` で変える)
            postorder: self.recurse,
            nostat: !need_stat,
            ..fts::Options::default()
        };
        let mut ok = true;
        let result = fts::walk(&opts.files, &fts_opts, |ent| {
            let visit = self.visit(ent);
            ok &= visit.ok;
            visit.action
        });
        if let Err(e) = result {
            self.report_unless_silent(format!("fts_read failed: {}", io_error_message(&e.error)));
            ok = false;
        }
        ok
    }

    fn prog(&self) -> &'static str {
        self.mode.prog()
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
    fn report_error(&mut self, msg: impl std::fmt::Display) {
        if let Some(out) = &mut self.out {
            if let Err(e) = out.flush() {
                self.write_error.get_or_insert(e);
            }
        }
        fsh_common::report_error(self.prog(), msg);
    }

    /// `-f` でなければエラーメッセージを表示する。
    fn report_unless_silent(&mut self, msg: impl std::fmt::Display) {
        if !self.silent {
            self.report_error(msg);
        }
    }

    /// `--preserve-root` で `/` を処理しようとしたときの警告 (GNU の `ROOT_DEV_INO_WARN`)。
    fn warn_root(&mut self, path: &[u8]) {
        for msg in fts::root_dev_ino_warning(path, self.utf8) {
            self.report_error(msg);
        }
    }

    /// `/` と同じディレクトリか (GNU の `ROOT_DEV_INO_CHECK`)。
    fn is_root(&self, st: Option<&FileStat>) -> bool {
        match (self.root_dev_ino, st) {
            (Some(root), Some(st)) => root.dev == st.dev && root.ino == st.ino,
            _ => false,
        }
    }

    /// GNU の `cycle_warning_required`: シンボリックリンクを辿らない走査 (`-P`、`-H` の
    /// コマンドラインのファイル以外) で輪が見つかれば、ファイルシステムが壊れている。
    fn cycle_warning_required(&self, level: usize) -> bool {
        match self.follow {
            Follow::Physical => true,
            Follow::CommandLine => level != 0,
            Follow::Logical => false,
        }
    }

    /// 1 つのファイルを処理する (GNU の `change_file_owner`)。
    pub(crate) fn visit(&mut self, ent: &mut Entry<'_>) -> Visit {
        const STOP: Visit = Visit {
            ok: false,
            action: Action::Skip,
        };
        let path = ent.path();
        // コマンドラインのファイルの `stat` の失敗は 1 度だけ `stat` し直す (GNU の `FTS_AGAIN`。
        // 同じ実行の中で先に処理したファイルの所有者の変更で、辿れるようになることがある)
        if matches!(ent.info(), Info::NoStat(_)) && ent.level() == 0 {
            ent.restat();
        }
        let mut ok = true;
        let mut is_directory = false;
        match ent.info() {
            Info::Dir => {
                if self.recurse {
                    let st = ent.stat().map(FileStat::from);
                    if self.is_root(st.as_ref()) {
                        // `chown -R --preserve-root 0 /` や `chown -RH --preserve-root 0 link-to-root`
                        self.warn_root(path);
                        return STOP;
                    }
                    return Visit {
                        ok: true,
                        action: Action::Continue,
                    };
                }
                is_directory = true;
            }
            Info::DirPost => {
                if !self.recurse {
                    return Visit {
                        ok: true,
                        action: Action::Skip,
                    };
                }
                is_directory = true;
            }
            Info::NoStat(e) => {
                let msg = format!(
                    "cannot access {}: {}",
                    self.quote(path),
                    io_error_message(e)
                );
                self.report_unless_silent(msg);
                ok = false;
            }
            Info::Error(e) => {
                let msg = format!("{}: {}", self.quote_if_needed(path), io_error_message(e));
                self.report_unless_silent(msg);
                ok = false;
            }
            Info::DirNotRead(e) => {
                let msg = format!(
                    "cannot read directory {}: {}",
                    self.quote(path),
                    io_error_message(e)
                );
                self.report_unless_silent(msg);
                ok = false;
            }
            Info::Cycle => {
                if self.cycle_warning_required(ent.level()) {
                    // GNU の emit_cycle_warning (-f でも表示する)
                    let msg = format!(
                        "WARNING: Circular directory structure.\n\
                         This almost certainly means that you have a corrupted file system.\n\
                         NOTIFY YOUR SYSTEM MANAGER.\n\
                         The following directory is part of the cycle:\n  {}\n",
                        self.quote_if_needed(path)
                    );
                    self.report_error(msg);
                    return STOP;
                }
                is_directory = true;
            }
            Info::File | Info::NoStatNeeded | Info::DanglingSymlink => {}
        }

        let uid = self.uid;
        let gid = self.gid;
        let required_uid = self.required_uid;
        let required_gid = self.required_gid;
        let mut file_stats = None;
        let do_chown;
        if !ok {
            do_chown = false;
        } else if required_uid == NO_ID
            && required_gid == NO_ID
            && self.verbosity == Verbosity::Off
            && self.root_dev_ino.is_none()
            && !self.affect_symlink_referent
        {
            do_chown = true;
            file_stats = ent.stat().map(FileStat::from);
        } else {
            file_stats = ent.stat().map(FileStat::from);
            // シンボリックリンクの参照先を変えるなら、参照先を `stat` する
            if self.affect_symlink_referent && file_stats.is_some_and(|st| s_islnk(st.mode)) {
                match ent.stat_follow() {
                    Ok(st) => file_stats = Some(st),
                    Err(e) => {
                        let msg = format!(
                            "cannot dereference {}: {}",
                            self.quote(path),
                            io_error_message(&e)
                        );
                        self.report_unless_silent(msg);
                        ok = false;
                        // GNU 9.4 は初期化していない stat を表示に使う。ここでは元の所有者が
                        // 不明なときの形 (`failed to change ownership of 'L' to NEW`) にする
                        file_stats = None;
                    }
                }
            }
            do_chown = ok
                && (required_uid == NO_ID || file_stats.is_some_and(|st| st.uid == required_uid))
                && (required_gid == NO_ID || file_stats.is_some_and(|st| st.gid == required_gid));
        }

        // `chown -LR --preserve-root` で `/` へのシンボリックリンクを見つけた場合
        if ok && is_directory && self.is_root(file_stats.as_ref()) {
            self.warn_root(path);
            return STOP;
        }

        let mut do_chown = do_chown;
        let mut symlink_changed = true;
        if do_chown {
            let mut error = None;
            if !self.affect_symlink_referent {
                if let Err(e) = ent.chown(uid, gid, false) {
                    // シンボリックリンクの所有者を変えられないシステムでは無視する (POSIX の -h)
                    if is_eopnotsupp(&e) {
                        symlink_changed = false;
                    } else {
                        error = Some(e);
                    }
                }
            } else {
                // 参照先を変える場合は常に stat している (`FTS_NOSTAT` にしない)
                let rch = match &file_stats {
                    Some(orig) => ent.restricted_chown(orig, uid, gid, required_uid, required_gid),
                    None => Rch::DoOrdinaryChown,
                };
                match rch {
                    Rch::Ok => {}
                    Rch::DoOrdinaryChown => {
                        if let Err(e) = ent.chown(uid, gid, true) {
                            error = Some(e);
                        }
                    }
                    Rch::Error(e) => error = Some(e),
                    Rch::InodeChanged => {
                        do_chown = false;
                        ok = false;
                    }
                }
            }
            if let Some(e) = error {
                ok = false;
                if !self.silent {
                    let what = if uid != NO_ID {
                        "changing ownership of"
                    } else {
                        "changing group of"
                    };
                    let msg = format!("{what} {}: {}", self.quote(path), io_error_message(&e));
                    self.report_error(msg);
                }
            }
        }

        if self.verbosity != Verbosity::Off {
            let changed = do_chown
                && ok
                && symlink_changed
                && file_stats.is_some_and(|st| {
                    !((uid == NO_ID || uid == st.uid) && (gid == NO_ID || gid == st.gid))
                });
            if changed || self.verbosity == Verbosity::High {
                let status = if !ok {
                    ChangeStatus::Failed
                } else if !symlink_changed {
                    ChangeStatus::NotApplied
                } else if !changed {
                    ChangeStatus::NoChangeRequested
                } else {
                    ChangeStatus::Succeeded
                };
                self.describe_change(path, status, file_stats.as_ref());
            }
        }

        // -R のディレクトリは上で中へ進めているので、ここに来るのは中へ進まないものだけ
        Visit {
            ok,
            action: Action::Skip,
        }
    }

    fn user_name_of(&mut self, uid: u32) -> Vec<u8> {
        self.user_names
            .entry(uid)
            .or_insert_with(|| userspec::uid_to_name(uid))
            .clone()
    }

    fn group_name_of(&mut self, gid: u32) -> Vec<u8> {
        self.group_names
            .entry(gid)
            .or_insert_with(|| userspec::gid_to_name(gid))
            .clone()
    }

    /// `-c`・`-v` の表示 (GNU の `describe_change`)。
    fn describe_change(&mut self, path: &[u8], status: ChangeStatus, old: Option<&FileStat>) {
        let quoted = self.quote(path);
        let mut line = Vec::new();
        if status == ChangeStatus::NotApplied {
            line.extend_from_slice(
                format!("neither symbolic link {quoted} nor referent has been changed\n")
                    .as_bytes(),
            );
            self.print(&line);
            return;
        }
        let old_user = old.map(|st| self.user_name_of(st.uid));
        let old_group = old.map(|st| self.group_name_of(st.gid));
        let new_user = self
            .user_name
            .clone()
            .or_else(|| (self.uid != NO_ID).then(|| self.uid.to_string().into_bytes()));
        let new_group = self
            .group_name
            .clone()
            .or_else(|| (self.gid != NO_ID).then(|| self.gid.to_string().into_bytes()));
        let user = new_user.as_deref();
        let group = new_group.as_deref();
        let spec = user_group_str(user, group);
        let old_spec = user_group_str(
            user.and(old_user.as_deref()),
            group.and(old_group.as_deref()),
        );
        // (書式の前半, 1 つ目の値, 書式の中間, 2 つ目の値)
        let (head, first, mid, second): (&str, Option<Vec<u8>>, &str, Option<Vec<u8>>) =
            match status {
                ChangeStatus::Succeeded => match (user, group) {
                    (Some(_), _) => ("changed ownership of", old_spec, " to ", spec),
                    (None, Some(_)) => ("changed group of", old_spec, " to ", spec),
                    (None, None) => ("no change to ownership of", None, "", None),
                },
                ChangeStatus::Failed if old_spec.is_some() => match (user, group) {
                    (Some(_), _) => ("failed to change ownership of", old_spec, " to ", spec),
                    (None, Some(_)) => ("failed to change group of", old_spec, " to ", spec),
                    (None, None) => ("failed to change ownership of", None, "", None),
                },
                ChangeStatus::Failed => match (user, group) {
                    (Some(_), _) => ("failed to change ownership of", None, " to ", spec),
                    (None, Some(_)) => ("failed to change group of", None, " to ", spec),
                    (None, None) => ("failed to change ownership of", None, "", None),
                },
                ChangeStatus::NoChangeRequested => match (user, group) {
                    (Some(_), _) => ("ownership of", None, " retained as ", old_spec),
                    (None, Some(_)) => ("group of", None, " retained as ", old_spec),
                    (None, None) => ("ownership of", None, " retained", None),
                },
                ChangeStatus::NotApplied => unreachable!("先に表示した"),
            };
        line.extend_from_slice(head.as_bytes());
        line.push(b' ');
        line.extend_from_slice(quoted.as_bytes());
        if let Some(first) = first {
            line.extend_from_slice(b" from ");
            line.extend_from_slice(&first);
        }
        line.extend_from_slice(mid.as_bytes());
        if let Some(second) = second {
            line.extend_from_slice(&second);
        }
        line.push(b'\n');
        self.print(&line);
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

    /// 溜めている `-c`・`-v` の出力を書き出す。書き込みに失敗していれば GNU の `close_stdout` と
    /// 同じく `write error` を表示して偽を返す (EPIPE なら静かに真を返す)。
    fn finish(&mut self) -> bool {
        let prog = self.prog();
        let last = match &mut self.out {
            Some(out) => out.flush(),
            None => Ok(()),
        };
        match (last, self.write_error.take()) {
            (Ok(()), None) => true,
            (Err(e), _) => write_failure(prog, &e) == 0,
            (Ok(()), Some(e)) if is_broken_pipe(&e) => true,
            // 標準出力を複製できなかった (fast-shell だけで起きる。原因を付ける)
            (Ok(()), Some(e)) if self.out.is_none() => write_failure(prog, &e) == 0,
            (Ok(()), Some(_)) => {
                fsh_common::report_close_stdout_write_error(prog);
                false
            }
        }
    }
}

/// `USER:GROUP`・`USER`・`GROUP` (GNU の `user_group_str`)。
fn user_group_str(user: Option<&[u8]>, group: Option<&[u8]>) -> Option<Vec<u8>> {
    match (user, group) {
        (Some(u), Some(g)) => {
            let mut s = u.to_vec();
            s.push(b':');
            s.extend_from_slice(g);
            Some(s)
        }
        (Some(u), None) => Some(u.to_vec()),
        (None, Some(g)) => Some(g.to_vec()),
        (None, None) => None,
    }
}

/// `EOPNOTSUPP` か (シンボリックリンクの所有者を変えられない)。
fn is_eopnotsupp(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        e.raw_os_error() == Some(libc::EOPNOTSUPP)
    }
    #[cfg(not(unix))]
    {
        let _ = e;
        false
    }
}

fn write_stdout(prog: &str, data: &[u8]) -> i32 {
    match fsh_common::write_stdout(data) {
        Ok(()) => 0,
        Err(e) => write_failure(prog, &e),
    }
}

/// 書き込みエラーの終了処理 (GNU の `close_stdout`)。終了コードを返す。
fn write_failure(prog: &str, e: &io::Error) -> i32 {
    // 読み手が先に終了した場合は静かに終了する (SIGPIPE が無視されている場合だけ起きる)
    if is_broken_pipe(e) {
        return 0;
    }
    fsh_common::report_error(prog, format!("write error: {}", io_error_message(e)));
    1
}
