//! `install`: ファイルをコピーして属性を設定する (GNU coreutils 互換)。
//!
//! GNU の install.c の移植。コピーの本体は cp のライブラリ ([`cp::copy::Copier`]) を
//! `install_mode`・`set_mode` で使い、所有者・モードの設定 (`change_attributes`)、
//! `-C` の比較 (`need_copy`)、`-s` の strip、`-d`・`-D` のディレクトリの作成
//! (gnulib の `make_dir_parents`・`mkancesdirs`) をこのクレートで行う。

mod args;
#[cfg_attr(unix, path = "dirs_unix.rs")]
#[cfg_attr(windows, path = "dirs_windows.rs")]
mod dirs;
#[cfg_attr(unix, path = "sys_unix.rs")]
#[cfg_attr(windows, path = "sys_windows.rs")]
mod sys;

use std::ffi::OsString;
use std::io::{self, Read};

use args::{Command, ParseError};
use cp::copy::{Copier, DstState, Reporter};
use cp::options::{CpOptions, Dereference, Interactive, ReflinkType, SparseType};
use cp::sys::{Dir, Stat, NO_ID};
use fsh_common::backup::{self, BackupType};
use fsh_common::filemode::{s_isreg, S_ISGID, S_ISUID, S_ISVTX};
use fsh_common::filename::{file_name_concat_into, last_component};
use fsh_common::getopt::{report_usage_error, UsageError};
use fsh_common::modechange::{ModeChange, CHMOD_MODE_BITS};
use fsh_common::xstrtol::{xstrtoumax_base, Status};
use fsh_common::{io_error_message, locale, osstr};

const PROG: &str = "install";

const HELP: &str = include_str!("help.txt");

/// 既定のモード (`rwxr-xr-x`。GNU の `DEFAULT_MODE`)。
const DEFAULT_MODE: u32 = 0o755;

/// ファイルの種類のビット (`S_IFMT`)。
const S_IFMT: u32 = 0o170_000;
/// すべての権限のビット (`S_IRWXUGO`)。
const S_IRWXUGO: u32 = 0o777;
/// グループ・その他の権限のビット (`S_IRWXG | S_IRWXO`)。
const S_IRWXGO: u32 = 0o077;
/// グループ・その他の書き込みのビット (`S_IWGRP | S_IWOTH`)。
const S_IWGO: u32 = 0o022;
/// 実行のビット (`S_IXUGO`)。
const S_IXUGO: u32 = 0o111;
/// `ENOEXEC` (シバンの無い実行ファイル)。
#[cfg(unix)]
const ENOEXEC: i32 = libc::ENOEXEC;
/// Windows では使わない (`/bin/sh` で実行し直さない)。
#[cfg(windows)]
const ENOEXEC: i32 = -1;

fn into_bytes(s: OsString) -> Vec<u8> {
    #[cfg(unix)]
    {
        std::os::unix::ffi::OsStringExt::into_vec(s)
    }
    #[cfg(not(unix))]
    {
        osstr::to_bytes(&s).into_owned()
    }
}

fn bytes(s: &std::ffi::OsStr) -> Vec<u8> {
    osstr::to_bytes(s).into_owned()
}

fn write_stdout(data: &[u8]) -> i32 {
    match fsh_common::write_stdout(data) {
        Ok(()) => 0,
        Err(e) if fsh_common::is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

fn usage_error(msg: String) -> i32 {
    report_usage_error(PROG, &UsageError(msg));
    1
}

fn fatal(msg: impl std::fmt::Display) -> i32 {
    fsh_common::report_error(PROG, msg);
    1
}

fn is_slash(b: u8) -> bool {
    b == b'/' || (cfg!(windows) && b == b'\\')
}

/// モードに権限以外のビット (set-user-ID 等) があるか (GNU の `extra_mode`)。
fn extra_mode(mode: u32) -> bool {
    mode & !(S_IRWXUGO | S_IFMT) != 0
}

/// GNU の install.c の `cp_option_init`。
fn cp_option_init(privileged: bool) -> CpOptions {
    CpOptions {
        copy_as_regular: true,
        reflink_mode: ReflinkType::Auto,
        dereference: Dereference::Always,
        unlink_dest_before_opening: true,
        unlink_dest_after_failed_open: false,
        hard_link: false,
        interactive: Interactive::Unspecified,
        move_mode: false,
        install_mode: true,
        data_copy_required: true,
        sparse_mode: SparseType::Auto,
        backup_type: BackupType::None,
        // strip できるよう、作る先は最初は書き込みできるモードで作る
        set_mode: true,
        mode: 0o600,
        stdin_tty: false,
        open_dangling_dest_symlink: false,
        update: false,
        ..CpOptions::default_for(privileged)
    }
}

/// 処理をすぐに終える (GNU の `error (EXIT_FAILURE, ...)`)。メッセージは表示済み。
struct Exit;

/// install の実行の状態 (GNU の install.c の静的変数と `struct cp_options`)。
struct Install {
    cp: Copier,
    /// ファイルのモード (`mode`)。
    mode: u32,
    /// ディレクトリのモード (`dir_mode`)。
    dir_mode: u32,
    /// ディレクトリで指定されたビット (`dir_mode_bits`)。
    dir_mode_bits: u32,
    /// `-C` (`copy_only_if_needed`)。
    compare: bool,
    /// `-s` (`strip_files`)。
    strip: bool,
    /// strip のプログラム (`strip_program`)。
    strip_program: OsString,
    owner_id: u32,
    group_id: u32,
}

/// install のコマンド本体 (GNU の install.c の `main`)。終了コードを返す。
pub fn run() -> i32 {
    fsh_common::signal::ignore_sigpipe();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let warn = |msg: &str| fsh_common::report_error(PROG, msg);
    let mut o = match args::parse(std::env::args_os().skip(1), posixly_correct, warn) {
        Ok(Command::Run(o)) => *o,
        Ok(Command::Help) => return write_stdout(HELP.as_bytes()),
        Ok(Command::Version) => {
            return write_stdout(
                format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes(),
            )
        }
        Err(ParseError::Usage(e)) => {
            report_usage_error(PROG, &e);
            return 1;
        }
        Err(ParseError::Fatal(msg)) => return fatal(msg),
    };
    // GNU は引数の解析の前に umask (0) する (作るディレクトリ・ファイルのモードを指定どおりにする)
    fsh_common::perm::set_umask(0);

    if o.strip {
        sys::reset_sigchld();
    }
    if o.dir_arg && o.strip {
        return fatal("the strip option may not be used when installing a directory");
    }
    if o.dir_arg && o.target_directory.is_some() {
        return fatal("target directory not allowed when installing a directory");
    }
    let mut x = cp_option_init(cp::sys::privileged());
    x.verbose = o.verbose;
    x.debug = o.debug;
    x.preserve_timestamps = o.preserve_timestamps;
    x.backup_type = if o.make_backups {
        let version = o.version_control.as_deref().map(bytes);
        let env = std::env::var_os("VERSION_CONTROL").map(|v| bytes(&v));
        match backup::xget_version("backup type", version.as_deref(), env.as_deref(), utf8) {
            Ok(t) => t,
            Err(e) => {
                report_usage_error(PROG, &e);
                return 1;
            }
        }
    } else {
        BackupType::None
    };
    let suffix = o.backup_suffix.as_deref().map(bytes);
    let env = std::env::var_os("SIMPLE_BACKUP_SUFFIX").map(|v| bytes(&v));
    x.backup_suffix = backup::simple_backup_suffix(suffix.as_deref(), env.as_deref());

    let rep = Reporter::new(PROG, utf8, x.verbose);
    let mut files: Vec<Vec<u8>> = std::mem::take(&mut o.files)
        .into_iter()
        .map(into_bytes)
        .collect();
    let mut target_directory = o.target_directory.as_deref().map(bytes);
    let n_files = files.len();
    if n_files <= usize::from(!(o.dir_arg || target_directory.is_some())) {
        let msg = if n_files == 0 {
            "missing file operand".to_owned()
        } else {
            format!(
                "missing destination file operand after {}",
                rep.q(&files[0])
            )
        };
        return usage_error(msg);
    }

    // `None` は作る先のディレクトリを開けなかった (`-D` で後から作る)
    let mut target_dir = Some(Dir::cwd());
    if o.no_target_directory {
        if target_directory.is_some() {
            return fatal("cannot combine --target-directory (-t) and --no-target-directory (-T)");
        }
        if 2 < n_files {
            return usage_error(format!("extra operand {}", rep.q(&files[2])));
        }
    } else if let Some(t) = &target_directory {
        match Dir::target_directory_operand(t) {
            Ok(d) => target_dir = Some(d),
            Err(e) if o.mkdir_and_install && cp::sys::errno(&e) == cp::sys::ENOENT => {
                target_dir = None;
            }
            Err(e) => {
                return fatal(format!(
                    "failed to access {}: {}",
                    rep.q(t),
                    io_error_message(&e)
                ))
            }
        }
    } else if !o.dir_arg {
        let lastfile = &files[n_files - 1];
        match Dir::target_directory_operand(lastfile) {
            Ok(d) => {
                target_dir = Some(d);
                target_directory = files.pop();
            }
            Err(e) => {
                if 2 < n_files {
                    return fatal(format!(
                        "target {}: {}",
                        rep.q(lastfile),
                        io_error_message(&e)
                    ));
                }
            }
        }
    }

    let mut mode = DEFAULT_MODE;
    let mut dir_mode = DEFAULT_MODE;
    let mut dir_mode_bits = CHMOD_MODE_BITS;
    if let Some(m) = &o.mode {
        let m = bytes(m);
        let Some(change) = ModeChange::compile(&m) else {
            return fatal(format!("invalid mode {}", rep.ql(&m)));
        };
        mode = change.adjust(0, false, 0);
        (dir_mode, dir_mode_bits) = change.adjust_with_bits(0, true, 0);
    }

    if o.strip_program.is_some() && !o.strip {
        fsh_common::report_error(
            PROG,
            "WARNING: ignoring --strip-program option as -s option was not specified",
        );
    }
    if o.compare && o.preserve_timestamps {
        return usage_error(
            "options --compare (-C) and --preserve-timestamps are mutually exclusive".to_owned(),
        );
    }
    if o.compare && o.strip {
        return usage_error("options --compare (-C) and --strip are mutually exclusive".to_owned());
    }
    if o.compare && extra_mode(mode) {
        fsh_common::report_error(
            PROG,
            "the --compare (-C) option is ignored when you specify a mode with non-permission bits",
        );
    }

    let owner_id = match &o.owner {
        None => NO_ID,
        Some(name) => match get_id(&bytes(name), |n| {
            fsh_common::ids::getpwnam(n).map(|pw| pw.uid)
        }) {
            Some(id) => id,
            None => return fatal(format!("invalid user {}", rep.q(&bytes(name)))),
        },
    };
    let group_id = match &o.group {
        None => NO_ID,
        Some(name) => match get_id(&bytes(name), fsh_common::ids::getgrnam) {
            Some(id) => id,
            None => return fatal(format!("invalid group {}", rep.q(&bytes(name)))),
        },
    };

    let mut inst = Install {
        cp: Copier::new(x, rep),
        mode,
        dir_mode,
        dir_mode_bits,
        compare: o.compare,
        strip: o.strip,
        strip_program: o.strip_program.take().unwrap_or_else(|| "strip".into()),
        owner_id,
        group_id,
    };
    let result = if o.dir_arg {
        let mut ok = true;
        for dir in &files {
            ok &= inst.make_dir_parents(dir);
        }
        Ok(ok)
    } else if let Some(target_directory) = target_directory {
        inst.cp.dest_info_init();
        let mut ok = true;
        let mut r = Ok(true);
        for (i, file) in files.iter().enumerate() {
            let mkdir = i == 0 && o.mkdir_and_install;
            match inst.install_file_in_dir(file, &target_directory, mkdir, &mut target_dir) {
                Ok(b) => ok &= b,
                Err(e) => {
                    r = Err(e);
                    break;
                }
            }
        }
        r.map(|b| b && ok)
    } else {
        let mut it = files.into_iter();
        let from = it.next().expect("2 個");
        let to = it.next().expect("2 個");
        if o.mkdir_and_install && !inst.mkancesdirs_report(&to) {
            Ok(false)
        } else {
            inst.install_file_in_file(&from, &to, &Dir::cwd(), 0)
        }
    };
    let written = inst.cp.rep.finish();
    match result {
        Ok(true) if written => 0,
        _ => 1,
    }
}

/// ユーザー名・グループ名を ID にする (GNU の `get_ids`)。名前で引けなければ数値として読む
/// (`xstrtoumax` の基数 0。`0x`・先頭の `0` の 8 進数も受け付ける)。
fn get_id(name: &[u8], lookup: fn(&[u8]) -> Option<u32>) -> Option<u32> {
    if let Some(id) = lookup(name) {
        return Some(id);
    }
    let r = xstrtoumax_base(name, 0, Some(""));
    if r.status != Status::Ok {
        return None;
    }
    u32::try_from(r.value).ok()
}

/// `mkancesdirs` の失敗 (`errno` と、エラーメッセージに出す名前の長さ)。
pub(crate) struct AncestorError {
    pub(crate) errno: i32,
    pub(crate) len: usize,
}

/// 名前の先頭のファイルシステムの接頭辞の長さ (gnulib の `FILE_SYSTEM_PREFIX_LEN`)。Unix では 0。
/// Windows では [`windows_prefix_len`]。
fn file_system_prefix_len(file: &[u8]) -> usize {
    if cfg!(windows) {
        windows_prefix_len(file)
    } else {
        0
    }
}

/// Windows の名前の、途中のディレクトリとして作らない接頭辞の長さ。
///
/// gnulib の `FILE_SYSTEM_PREFIX_LEN` はドライブ名 (`C:`) だけを飛ばすが、ここでは UNC の
/// `\\server\share` と、デバイスパスの `\\?\C:`・`\\.\C:`・`\\?\UNC\server\share` (共有名・
/// ドライブ名まで) も飛ばす (これらを `mkdir` しても必ず失敗するため)。区切りが重ならない通常の形では
/// mkdir の `prefix_len` と同じ結果になる。区切りが重なる形 (`\\srv\\share`) では要素の間の区切りを
/// まとめて飛ばし、3 つ目も区切りの形 (`\\\s`) は UNC とみなさない (どちらも mkdir とは違う)。
/// 区切りは `/` と `\` の両方 (gnulib の Windows の `ISSLASH`)。どのプラットフォームでも
/// Windows の規則で計算する (単体テストのため)。
fn windows_prefix_len(file: &[u8]) -> usize {
    let slash = |b: u8| b == b'/' || b == b'\\';
    if file.len() >= 2 && file[0].is_ascii_alphabetic() && file[1] == b':' {
        return 2;
    }
    if !(file.len() > 2 && slash(file[0]) && slash(file[1]) && !slash(file[2])) {
        return 0;
    }
    let mut i = 2;
    let skip_component = |i: &mut usize| {
        while *i < file.len() && !slash(file[*i]) {
            *i += 1;
        }
    };
    let skip_slashes = |i: &mut usize| {
        while *i < file.len() && slash(file[*i]) {
            *i += 1;
        }
    };
    skip_component(&mut i);
    // 先頭の要素の後ろに飛ばす要素の数
    let rest = if matches!(&file[2..i], b"?" | b".") {
        // デバイスパス: `\\?\UNC\server\share` なら UNC の後ろの 2 つ、それ以外 (`\\?\C:`) は
        // 次の要素 (ドライブ名・デバイス名) だけ
        skip_slashes(&mut i);
        let start = i;
        skip_component(&mut i);
        if file[start..i].eq_ignore_ascii_case(b"UNC") {
            2
        } else {
            0
        }
    } else {
        // `\\server\share`: server の後ろの share
        1
    };
    for _ in 0..rest {
        skip_slashes(&mut i);
        skip_component(&mut i);
    }
    i
}

/// gnulib の `mkancesdirs` の走査: 途中の要素の (先頭, 直後の区切りの位置) と、最後の要素
/// (まだ処理していない部分) の先頭の位置を返す。
pub(crate) fn ancestor_components(file: &[u8]) -> (Vec<(usize, usize)>, usize) {
    scan_components(file, file_system_prefix_len(file), is_slash)
}

/// [`ancestor_components`] の本体。`prefix` から走査し、`slash` を区切りとする。
fn scan_components(
    file: &[u8],
    prefix: usize,
    slash: impl Fn(u8) -> bool,
) -> (Vec<(usize, usize)>, usize) {
    let mut components = Vec::new();
    // 普通のバイトに続く直前の区切りの位置 (gnulib の `sep`)
    let mut sep: Option<usize> = None;
    // まだ処理していない最初の要素の先頭
    let mut component = 0;
    for i in prefix..file.len() {
        let c = file[i];
        let p = i + 1;
        let next = file.get(p).copied();
        if next.is_some_and(&slash) {
            if !slash(c) {
                sep = Some(p);
            }
        } else if let (true, Some(_), Some(sep)) = (slash(c), next, sep) {
            components.push((component, sep));
            component = p;
        }
    }
    (components, component)
}

/// gnulib の `dirchownmod` の判定: 所有者を変える必要があるか。
pub(crate) fn need_chown(st_uid: u32, st_gid: u32, owner: u32, group: u32) -> bool {
    (owner != NO_ID && owner != st_uid) || (group != NO_ID && group != st_gid)
}

/// gnulib の `dirchownmod` の判定: 設定するモード (変えなくてよければ `None`)。`chowned` は
/// 所有者を変えたか (実行のビットがあれば set-user-ID・set-group-ID が消えたかもしれない)。
pub(crate) fn dir_chmod_mode(
    st_mode: u32,
    chowned: bool,
    mode: u32,
    mode_bits: u32,
) -> Option<u32> {
    let indeterminate = if chowned && st_mode & S_IXUGO != 0 {
        st_mode & (S_ISUID | S_ISGID)
    } else {
        0
    };
    (((st_mode ^ mode) | indeterminate) & mode_bits != 0)
        .then_some(mode | (st_mode & CHMOD_MODE_BITS & !mode_bits))
}

impl Install {
    fn x(&self) -> &CpOptions {
        &self.cp.x
    }

    /// 作ったディレクトリを表示する (GNU の `announce_mkdir`)。
    fn announce_mkdir(&mut self, dir: &[u8]) {
        if self.x().verbose {
            let line = format!("{PROG}: creating directory {}\n", self.cp.rep.q(dir));
            self.cp.rep.print(line.as_bytes());
        }
    }

    /// gnulib の `mkancesdirs` (途中のディレクトリは GNU の `make_ancestor` で `rwxr-xr-x` に作る)。
    /// 成功なら最後の要素の親ディレクトリと、最後の要素の先頭の位置を返す。
    fn mkancesdirs(&mut self, file: &[u8]) -> Result<(dirs::Parent, usize), AncestorError> {
        let mut announce = |dir: &[u8]| self.announce_mkdir(dir);
        dirs::mkancesdirs(file, DEFAULT_MODE, &mut announce)
    }

    /// `to` の親ディレクトリを作る (GNU の `mkancesdirs_safe_wd`)。成功なら真。
    fn mkancesdirs_report(&mut self, to: &[u8]) -> bool {
        match self.mkancesdirs(to) {
            Ok(_) => true,
            Err(e) => {
                // GNU は失敗した要素の後ろで名前を切ったまま表示する
                let msg = format!("cannot create directory {}", self.cp.rep.q(&to[..e.len]));
                self.cp.rep.error_io(msg, &cp::sys::from_errno(e.errno));
                false
            }
        }
    }

    /// `-d` の 1 個のオペランド (GNU の `process_dir` と gnulib の `make_dir_parents`)。
    fn make_dir_parents(&mut self, dir: &[u8]) -> bool {
        let mkdir_errno;
        let mut shown = dir;
        match self.mkancesdirs(dir) {
            Err(e) => {
                mkdir_errno = e.errno;
                shown = &dir[..e.len];
            }
            Ok((parent, prefix_len)) => {
                let name = &dir[prefix_len..];
                let (mode, mode_bits) = (self.dir_mode, self.dir_mode_bits);
                let (owner, group) = (self.owner_id, self.group_id);
                let keep_owner = owner == NO_ID && group == NO_ID;
                let keep_special_mode_bits =
                    ((mode_bits & (S_ISUID | S_ISGID)) | (mode & S_ISVTX)) == 0;
                let mut mkdir_mode = mode;
                if !keep_owner {
                    mkdir_mode &= !S_IRWXGO;
                } else if !keep_special_mode_bits {
                    mkdir_mode &= !S_IWGO;
                }
                let made = match dirs::mkdir(&parent, dir, name, mkdir_mode) {
                    Ok(()) => {
                        mkdir_errno = 0;
                        self.announce_mkdir(dir);
                        true
                    }
                    Err(e) => {
                        mkdir_errno = e;
                        false
                    }
                };
                let umask_must_be_ok = (mode & mode_bits & S_IRWXUGO) == 0;
                let preserve_existing =
                    made && keep_owner && keep_special_mode_bits && umask_must_be_ok;
                if preserve_existing {
                    return true;
                }
                let r = dirs::dirchownmod(&parent, dir, name, made, owner, group, mode, mode_bits);
                match r {
                    Ok(()) => return true,
                    Err(errno) => {
                        if mkdir_errno == 0
                            || (mkdir_errno != cp::sys::ENOENT && errno != cp::sys::ENOTDIR)
                        {
                            let what = if keep_owner {
                                "cannot change permissions of"
                            } else {
                                "cannot change owner and permissions of"
                            };
                            let msg = format!("{what} {}", self.cp.rep.ql(dir));
                            self.cp.rep.error_io(msg, &cp::sys::from_errno(errno));
                            return false;
                        }
                    }
                }
            }
        }
        let msg = format!("cannot create directory {}", self.cp.rep.ql(shown));
        self.cp.rep.error_io(msg, &cp::sys::from_errno(mkdir_errno));
        false
    }

    /// `from` を `to_dir` の中に同じ名前でインストールする (GNU の `install_file_in_dir`)。
    /// `target_dir` が `None` なら (`-t` のディレクトリが無く) `mkdir_and_install` のときだけ作る。
    fn install_file_in_dir(
        &mut self,
        from: &[u8],
        to_dir: &[u8],
        mkdir_and_install: bool,
        target_dir: &mut Option<Dir>,
    ) -> Result<bool, Exit> {
        let from_base = last_component(from);
        let mut to = Vec::new();
        let base_off = file_name_concat_into(to_dir, from_base, &mut to);
        if target_dir.is_none() {
            if !mkdir_and_install || !self.mkancesdirs_report(&to) {
                return Ok(false);
            }
            match Dir::target_directory_operand(to_dir) {
                Ok(d) => *target_dir = Some(d),
                Err(e) => {
                    let msg = format!("cannot open {}", self.cp.rep.q(&to));
                    self.cp.rep.error_io(msg, &e);
                    return Ok(false);
                }
            }
        }
        let dir = target_dir.as_ref().expect("開いた");
        let mut rel = base_off;
        while to.get(rel).copied().is_some_and(is_slash) {
            rel += 1;
        }
        self.install_file_in_file(from, &to, dir, rel)
    }

    /// `from` を `to` (`dir` からの相対名は `to[rel..]`) にコピーして属性を設定する
    /// (GNU の `install_file_in_file`)。
    fn install_file_in_file(
        &mut self,
        from: &[u8],
        to: &[u8],
        dir: &Dir,
        rel: usize,
    ) -> Result<bool, Exit> {
        let relname = &to[rel..];
        let mut from_sb = None;
        if self.x().preserve_timestamps {
            match cp::sys::stat(from, true) {
                Ok(st) => from_sb = Some(st),
                Err(e) => {
                    let msg = format!("cannot stat {}", self.cp.rep.q(from));
                    self.cp.rep.error_io(msg, &e);
                    return Ok(false);
                }
            }
        }
        if !self.copy_file(from, to, dir, rel) {
            return Ok(false);
        }
        if self.strip && !self.run_strip(to) {
            if let Err(e) = cp::sys::unlinkat(dir, relname, false) {
                let msg = format!("cannot unlink {}", self.cp.rep.q(to));
                self.cp.rep.error_io(msg, &e);
                return Err(Exit);
            }
            return Ok(false);
        }
        if let Some(st) = from_sb {
            if (self.strip || !s_isreg(st.mode)) && !self.change_timestamps(&st, to, dir, relname) {
                return Ok(false);
            }
        }
        Ok(self.change_attributes(to, dir, relname))
    }

    /// GNU の `copy_file`。
    fn copy_file(&mut self, from: &[u8], to: &[u8], dir: &Dir, rel: usize) -> bool {
        if self.compare && !self.need_copy(from, to, dir, &to[rel..]) {
            return true;
        }
        self.cp.copy(from, to, dir, rel, DstState::Unknown).ok
    }

    /// `-C` でコピーが要るか (GNU の `need_copy`)。
    fn need_copy(&self, from: &[u8], to: &[u8], dir: &Dir, relname: &[u8]) -> bool {
        if extra_mode(self.mode) {
            return true;
        }
        let Ok(src) = cp::sys::stat(from, false) else {
            return true;
        };
        let Ok(dst) = cp::sys::fstatat(dir, relname, false) else {
            return true;
        };
        if !s_isreg(src.mode) || !s_isreg(dst.mode) || extra_mode(src.mode) || extra_mode(dst.mode)
        {
            return true;
        }
        if src.size != dst.size || (dst.mode & CHMOD_MODE_BITS) != self.mode {
            return true;
        }
        let uid = if self.owner_id == NO_ID {
            sys::getuid()
        } else {
            self.owner_id
        };
        if dst.uid != uid {
            return true;
        }
        let gid = if self.group_id == NO_ID {
            sys::getgid()
        } else {
            self.group_id
        };
        if dst.gid != gid {
            return true;
        }
        let Ok(a) = std::fs::File::open(osstr::from_bytes(from)) else {
            return true;
        };
        let Ok(b) = std::fs::File::open(osstr::from_bytes(to)) else {
            return true;
        };
        !have_same_content(a, b)
    }

    /// strip のプログラムを実行する (GNU の `strip`)。成功なら真。
    fn run_strip(&mut self, name: &[u8]) -> bool {
        // `-` で始まる名前はオプションと取られないよう `./` を付ける
        let safe_name = if name.first() == Some(&b'-') {
            fsh_common::filename::file_name_concat(b".", name)
        } else {
            name.to_vec()
        };
        let run = |prog: &std::ffi::OsStr, script: Option<&std::path::Path>| {
            let mut cmd = std::process::Command::new(prog);
            if let Some(script) = script {
                cmd.arg(script);
            }
            cmd.arg(osstr::from_bytes(&safe_name)).status()
        };
        let mut status = run(&self.strip_program, None);
        // シバンの無い実行ファイル: glibc の execvp と同じく /bin/sh で実行し直す
        // (Command は posix_spawnp を使うことがあり、その場合は ENOEXEC で失敗する)
        if cfg!(unix)
            && status
                .as_ref()
                .is_err_and(|e| e.raw_os_error() == Some(ENOEXEC))
        {
            if let Some(path) = sys::find_program(&self.strip_program) {
                status = run("/bin/sh".as_ref(), Some(&path));
            }
        }
        match status {
            Ok(s) if s.success() => return true,
            Ok(_) => {}
            Err(e) => {
                // GNU は子プロセスの中で exec に失敗して、このメッセージを表示して 1 で終わる
                let msg = format!("cannot run {}", self.cp.rep.q(&bytes(&self.strip_program)));
                self.cp.rep.error_io(msg, &e);
            }
        }
        self.cp.rep.error("strip process terminated abnormally");
        false
    }

    /// 時刻をコピー元に合わせる (GNU の `change_timestamps`)。
    fn change_timestamps(&mut self, src: &Stat, dest: &[u8], dir: &Dir, relname: &[u8]) -> bool {
        match cp::sys::utimensat(dir, relname, Some([src.atime, src.mtime]), false) {
            Ok(()) => true,
            Err(e) => {
                let msg = format!("cannot set timestamps for {}", self.cp.rep.q(dest));
                self.cp.rep.error_io(msg, &e);
                false
            }
        }
    }

    /// 所有者とモードを設定する (GNU の `change_attributes`)。
    fn change_attributes(&mut self, name: &[u8], dir: &Dir, relname: &[u8]) -> bool {
        if !(self.owner_id == NO_ID && self.group_id == NO_ID) {
            if let Err(e) = cp::sys::lchownat(dir, relname, self.owner_id, self.group_id) {
                let msg = format!("cannot change ownership of {}", self.cp.rep.q(name));
                self.cp.rep.error_io(msg, &e);
                return false;
            }
        }
        // GNU は chmodat (シンボリックリンクを辿る) だが、作る先はここでは常に通常のファイル
        if let Err(e) = cp::sys::lchmodat(dir, relname, self.mode) {
            let msg = format!("cannot change permissions of {}", self.cp.rep.q(name));
            self.cp.rep.error_io(msg, &e);
            return false;
        }
        true
    }
}

/// 2 つのファイルの内容が同じか (GNU の `have_same_content`)。読めなければ偽。
fn have_same_content(mut a: std::fs::File, mut b: std::fs::File) -> bool {
    const BLOCK: usize = 64 * 1024;
    let mut abuf = vec![0u8; BLOCK];
    let mut bbuf = vec![0u8; BLOCK];
    loop {
        let Ok(n) = full_read(&mut a, &mut abuf) else {
            return false;
        };
        if n == 0 {
            return true;
        }
        match full_read(&mut b, &mut bbuf) {
            Ok(m) if m == n => {}
            _ => return false,
        }
        if abuf[..n] != bbuf[..n] {
            return false;
        }
    }
}

/// gnulib の `full_read`: 終わりかエラーまで読む。
fn full_read(f: &mut std::fs::File, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if n == 0 => return Err(e),
            Err(_) => break,
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_mode_bits() {
        assert!(!extra_mode(0o100_755));
        assert!(extra_mode(0o4755));
        assert!(extra_mode(0o1777));
    }

    #[test]
    fn components() {
        assert_eq!(ancestor_components(b"a/b/c"), (vec![(0, 1), (2, 3)], 4));
        assert_eq!(ancestor_components(b"/a//b/"), (vec![(0, 2)], 4));
        assert_eq!(
            ancestor_components(b"./x/../y"),
            (vec![(0, 1), (2, 3), (4, 6)], 7)
        );
        assert_eq!(ancestor_components(b"a"), (vec![], 0));
    }

    /// Windows の規則での走査 (どのプラットフォームでも試す)。
    fn windows_components(file: &[u8]) -> (Vec<(usize, usize)>, usize) {
        scan_components(file, windows_prefix_len(file), |b| b == b'/' || b == b'\\')
    }

    #[test]
    fn windows_prefixes() {
        assert_eq!(windows_prefix_len(b"C:\\a\\b"), 2);
        assert_eq!(windows_prefix_len(b"c:a"), 2);
        assert_eq!(windows_prefix_len(b"a\\b"), 0);
        assert_eq!(windows_prefix_len(b"\\a\\b"), 0);
        assert_eq!(windows_prefix_len(b"\\\\srv\\share\\x"), 11);
        assert_eq!(windows_prefix_len(b"//srv/share/x"), 11);
        assert_eq!(windows_prefix_len(b"\\\\srv\\\\share\\x"), 12);
        // デバイスパス (mkdir の prefix_len と同じ)
        assert_eq!(windows_prefix_len(b"\\\\?\\C:\\a"), 6);
        assert_eq!(windows_prefix_len(b"\\\\.\\C:\\a"), 6);
        assert_eq!(windows_prefix_len(b"\\\\?\\UNC\\srv\\sh\\a"), 14);
        assert_eq!(windows_prefix_len(b"\\\\?\\unc\\srv\\sh"), 14);
        assert_eq!(windows_prefix_len(b"//?/UNC/srv/sh/a/b"), 14);
        // UNC で始まる別の名前は共有名を飛ばさない
        assert_eq!(windows_prefix_len(b"\\\\?\\UNCX\\a\\b"), 8);
        assert_eq!(windows_prefix_len(b"\\\\?"), 3);
        // 途中で切れた形
        assert_eq!(windows_prefix_len(b"\\\\?\\"), 4);
        assert_eq!(windows_prefix_len(b"\\\\?\\UNC"), 7);
        assert_eq!(windows_prefix_len(b"\\\\?\\UNC\\srv"), 11);
        assert_eq!(windows_prefix_len(b"\\\\.\\UNC\\s\\sh\\x"), 12);

        assert_eq!(
            windows_components(b"\\\\srv\\share\\x\\y"),
            (vec![(0, 13)], 14)
        );
        assert_eq!(windows_components(b"C:\\a\\b"), (vec![(0, 4)], 5));
        // `-D`・`-d` で `\\?\UNC\srv` や `\\?\UNC\srv\sh` を作ろうとせず、最初に作るのは
        // 共有の中の `x`
        assert_eq!(
            windows_components(b"\\\\?\\UNC\\srv\\sh\\x\\y"),
            (vec![(0, 16)], 17)
        );
        assert_eq!(windows_components(b"\\\\?\\C:\\x\\y"), (vec![(0, 8)], 9));
        #[cfg(windows)]
        assert_eq!(
            ancestor_components(b"\\\\?\\UNC\\srv\\sh\\x\\y"),
            (vec![(0, 16)], 17)
        );
    }

    #[test]
    fn numeric_ids() {
        let none = |_: &[u8]| None;
        assert_eq!(get_id(b"0x10", none), Some(16));
        assert_eq!(get_id(b"010", none), Some(8));
        assert_eq!(get_id(b"4294967295", none), Some(u32::MAX));
        assert_eq!(get_id(b"4294967296", none), None);
        assert_eq!(get_id(b"-1", none), None);
        assert_eq!(get_id(b"12k", none), None);
        assert_eq!(get_id(b"", none), None);
    }
}
