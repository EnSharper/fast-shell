//! `cp`: ファイルとディレクトリをコピーする (GNU coreutils 互換)。
//!
//! コピーの本体 ([`copy`]。GNU の copy.c・cp-hash.c・force-link.c に当たる) はライブラリとして
//! 公開し、mv (別のファイルシステムへの移動) と install から使えるようにする。cp のコマンドの
//! 部分 (GNU の cp.c) は [`run`]。
//!
//! - [`options::CpOptions`]: GNU の `struct cp_options`。
//! - [`copy::Copier`]: コピーの状態 (ハードリンクの表 `src_to_dest`、`dest_info`・`src_info`、
//!   表示) と、GNU の `copy` に当たる [`copy::Copier::copy`]。
//! - `sys`: ファイルシステムの操作 (Unix は記述子からの相対名の `*at` のシステムコール、
//!   Windows は名前と `std::fs`)。

mod args;
pub mod copy;
#[cfg_attr(unix, path = "data_unix.rs")]
#[cfg_attr(windows, path = "data_windows.rs")]
mod data;
pub mod options;
#[cfg_attr(unix, path = "sys_unix.rs")]
#[cfg_attr(windows, path = "sys_windows.rs")]
pub mod sys;
#[cfg(target_os = "linux")]
mod xattr_linux;

use std::ffi::OsString;

use args::{Command, ParseError};
use copy::{Copier, Reporter};
use fsh_common::backup::{self, BackupType};
use fsh_common::filemode::{
    s_isdir, s_isreg, S_IRWXG, S_IRWXO, S_IRWXU, S_IRWXUGO, S_IWGRP, S_IWOTH,
};
use fsh_common::filename::{
    dir_len, file_name_concat_into, last_component, strip_trailing_slashes_len,
};
use fsh_common::getopt::{report_usage_error, UsageError};
use fsh_common::{io_error_message, locale, osstr};
use options::{CpOptions, Dereference, Interactive, ReflinkType, SparseType};
use sys::{Dir, Stat};

const PROG: &str = "cp";

const HELP: &str = include_str!("help.txt");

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

/// cp のコマンド本体 (GNU の cp.c の `main`)。終了コードを返す。
pub fn run() -> i32 {
    fsh_common::signal::ignore_sigpipe();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let base = CpOptions::cp_default(posixly_correct);
    let mut o = match args::parse(std::env::args_os().skip(1), posixly_correct, base, utf8) {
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
    let x = &mut o.x;
    if x.reflink_mode == ReflinkType::Auto && x.sparse_mode == SparseType::Never {
        x.reflink_mode = ReflinkType::Never;
    }
    if x.hard_link && x.symbolic_link {
        return usage_error("cannot make both hard and symbolic links".to_owned());
    }
    if x.interactive == Interactive::AlwaysNo {
        x.update = false;
    }
    if o.make_backups && x.interactive == Interactive::AlwaysNo {
        return usage_error("options --backup and --no-clobber are mutually exclusive".to_owned());
    }
    if x.reflink_mode == ReflinkType::Always && x.sparse_mode != SparseType::Auto {
        return usage_error("--reflink can be used only with --sparse=auto".to_owned());
    }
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
    if x.dereference == Dereference::Undefined {
        x.dereference = if x.recursive && !x.hard_link {
            Dereference::Never
        } else {
            Dereference::Always
        };
    }
    if x.recursive {
        x.copy_as_regular = o.copy_contents;
    }
    if x.require_preserve_context {
        return fatal("cannot preserve security context without an SELinux-enabled kernel");
    }
    if !sys::HAVE_XATTR && x.require_preserve_xattr {
        return fatal("cannot preserve extended attributes, cp is built without xattr support");
    }

    let files: Vec<Vec<u8>> = std::mem::take(&mut o.files)
        .into_iter()
        .map(into_bytes)
        .collect();
    let rep = Reporter::new(PROG, utf8, o.x.verbose);
    let mut cp = Copier::new(o.x.clone(), rep);
    let ok = match do_copy(&mut cp, files, &o) {
        Ok(ok) => ok,
        Err(code) => return code,
    };
    let stdin_error = cp.input.close();
    if let Some(msg) = &stdin_error {
        cp.rep.error(msg);
    }
    let written = cp.rep.finish();
    if ok && written && stdin_error.is_none() {
        0
    } else {
        1
    }
}

/// `--parents` で作った途中のディレクトリの属性 (GNU の `struct dir_attr`)。
struct DirAttr {
    st: Stat,
    restore_mode: bool,
    slash_offset: usize,
}

/// GNU の `do_copy`。使い方の誤りなど、処理を始める前に終わる場合は終了コードを返す。
fn do_copy(cp: &mut Copier, mut files: Vec<Vec<u8>>, o: &args::Options) -> Result<bool, i32> {
    let n_files = files.len();
    let mut target_directory = o.target_directory.as_deref().map(bytes);
    if n_files <= usize::from(target_directory.is_none()) {
        let msg = if n_files == 0 {
            "missing file operand".to_owned()
        } else {
            format!(
                "missing destination file operand after {}",
                cp.rep.q(&files[0])
            )
        };
        return Err(usage_error(msg));
    }
    let mut new_dst = false;
    let mut target_dir = Dir::cwd();
    let mut n = n_files;
    if o.no_target_directory {
        if target_directory.is_some() {
            return Err(fatal(
                "cannot combine --target-directory (-t) and --no-target-directory (-T)",
            ));
        }
        if 2 < n_files {
            return Err(usage_error(format!(
                "extra operand {}",
                cp.rep.q(&files[2])
            )));
        }
    } else if let Some(t) = &target_directory {
        match Dir::target_directory_operand(t) {
            Ok(d) => target_dir = d,
            Err(e) => {
                return Err(fatal(format!(
                    "target directory {}: {}",
                    cp.rep.q(t),
                    io_error_message(&e)
                )))
            }
        }
    } else {
        let lastfile = &files[n_files - 1];
        match Dir::target_directory_operand(lastfile) {
            Ok(d) => {
                target_dir = d;
                target_directory = Some(lastfile.clone());
                n -= 1;
            }
            Err(e) => {
                let err = sys::errno(&e);
                if err == sys::ENOENT {
                    new_dst = true;
                }
                if 2 < n_files
                    || (sys::OPEN_DIR_MAY_EACCES
                        && err == sys::EACCES
                        && sys::stat(lastfile, true).is_ok_and(|s| s_isdir(s.mode)))
                {
                    return Err(fatal(format!(
                        "target {}: {}",
                        cp.rep.q(lastfile),
                        io_error_message(&e)
                    )));
                }
            }
        }
    }

    let mut ok = true;
    if let Some(target_directory) = target_directory {
        if 2 <= n {
            cp.dest_info_init();
            cp.src_info_init();
        }
        files.truncate(n);
        let mut dst_name = Vec::new();
        for mut arg in files {
            if o.remove_trailing_slashes {
                arg.truncate(strip_trailing_slashes_len(&arg));
            }
            let mut attr_list = Vec::new();
            let parent_exists;
            let arg_in_concat;
            if o.parents {
                let stripped = &arg[..strip_trailing_slashes_len(&arg)];
                arg_in_concat = file_name_concat_into(&target_directory, stripped, &mut dst_name);
                parent_exists = make_dir_parents_private(
                    cp,
                    &dst_name,
                    arg_in_concat,
                    &target_dir,
                    &mut attr_list,
                    &mut new_dst,
                );
            } else {
                let mut arg_base = last_component(&arg);
                arg_base = &arg_base[..strip_trailing_slashes_len(arg_base)];
                // `cp -R source/.. dest` で `dest/..` にコピーしない
                if arg_base == b".." {
                    arg_base = b".";
                }
                arg_in_concat = file_name_concat_into(&target_directory, arg_base, &mut dst_name);
                parent_exists = true;
            }
            if !parent_exists {
                ok = false;
            } else {
                let mut rel = arg_in_concat;
                while dst_name.get(rel) == Some(&b'/') {
                    rel += 1;
                }
                let mut copy_into_self = false;
                let mut unused = false;
                ok &= cp.copy(
                    &arg,
                    &dst_name,
                    &target_dir,
                    rel,
                    i32::from(new_dst),
                    &mut copy_into_self,
                    &mut unused,
                );
                if o.parents {
                    ok &= re_protect(cp, &dst_name, arg_in_concat, &target_dir, rel, &attr_list);
                }
            }
        }
    } else {
        let mut files = files.into_iter();
        let source = files.next().expect("2 個");
        let mut dest = files.next().expect("2 個");
        if o.parents {
            return Err(usage_error(
                "with --parents, the destination must be a directory".to_owned(),
            ));
        }
        if cp.x.unlink_dest_after_failed_open
            && cp.x.backup_type != BackupType::None
            && source == dest
            && !new_dst
            && sys::stat(&dest, true).is_ok_and(|s| s_isreg(s.mode))
        {
            let cwd = Dir::cwd();
            let mut fs = cwd.backup_fs();
            dest = backup::find_backup_file_name(
                &mut fs,
                &dest,
                cp.x.backup_type,
                &cp.x.backup_suffix,
            );
            cp.x.backup_type = BackupType::None;
        }
        let mut unused = false;
        let mut copy_into_self = false;
        ok = cp.copy(
            &source,
            &dest,
            &Dir::cwd(),
            0,
            -i32::from(new_dst),
            &mut copy_into_self,
            &mut unused,
        );
    }
    Ok(ok)
}

/// GNU の `make_dir_parents_private`: `--parents` で `dir` の親ディレクトリを作る。
/// `src_offset` は `dir` の中のコピー元の名前の始まり。
fn make_dir_parents_private(
    cp: &mut Copier,
    dir: &[u8],
    src_offset: usize,
    dst_dir: &Dir,
    attr_list: &mut Vec<DirAttr>,
    new_dst: &mut bool,
) -> bool {
    let dirlen = dir_len(dir);
    if dirlen <= src_offset {
        return true;
    }
    let x = cp.x.clone();
    let mut reldir_start = src_offset;
    while dir.get(reldir_start) == Some(&b'/') {
        reldir_start += 1;
    }
    let dst_reldir = &dir[reldir_start.min(dirlen)..dirlen];
    if let Ok(st) = sys::fstatat(dst_dir, dst_reldir, true) {
        if !s_isdir(st.mode) {
            let msg = format!("{} exists but is not a directory", cp.rep.q(&dir[..dirlen]));
            cp.rep.error(msg);
            return false;
        }
        *new_dst = false;
        return true;
    }
    let mut slash = src_offset;
    while dir.get(slash) == Some(&b'/') {
        slash += 1;
    }
    let rel_start = slash;
    while let Some(p) = dir[slash..].iter().position(|&b| b == b'/') {
        slash += p;
        let prefix = &dir[..slash];
        let src = &dir[src_offset..slash];
        let reldir = &dir[rel_start..slash];
        let stats = sys::fstatat(dst_dir, reldir, true);
        let missing_dir = stats.is_err();
        let mut new_idx = None;
        if missing_dir || x.preserve_ownership || x.preserve_mode || x.preserve_timestamps {
            let src_st = match sys::stat(src, true) {
                Ok(s) if s_isdir(s.mode) => s,
                Ok(_) => {
                    let msg = format!(
                        "failed to get attributes of {}: {}",
                        cp.rep.q(src),
                        io_error_message(&sys::from_errno(sys::ENOTDIR))
                    );
                    cp.rep.error(msg);
                    return false;
                }
                Err(e) => {
                    let msg = format!("failed to get attributes of {}", cp.rep.q(src));
                    cp.rep.error_io(msg, &e);
                    return false;
                }
            };
            // GNU は先頭に加える (後で深い方から直す)
            attr_list.insert(
                0,
                DirAttr {
                    st: src_st,
                    restore_mode: false,
                    slash_offset: slash,
                },
            );
            new_idx = Some(0);
        }
        if missing_dir {
            *new_dst = true;
            let new = &mut attr_list[new_idx.expect("missing_dir なら加えた")];
            let src_mode = new.st.mode;
            let mut omitted_permissions = src_mode
                & if x.preserve_ownership {
                    S_IRWXG | S_IRWXO
                } else if x.preserve_mode {
                    S_IWGRP | S_IWOTH
                } else {
                    0
                };
            let mut mkdir_mode = if x.explicit_no_preserve_mode {
                S_IRWXUGO
            } else {
                src_mode
            };
            mkdir_mode &= 0o7777 & !omitted_permissions;
            if let Err(e) = sys::mkdirat(dst_dir, reldir, mkdir_mode) {
                let msg = format!("cannot make directory {}", cp.rep.q(prefix));
                cp.rep.error_io(msg, &e);
                return false;
            }
            if x.verbose {
                let mut line = src.to_vec();
                line.extend_from_slice(b" -> ");
                line.extend_from_slice(prefix);
                line.push(b'\n');
                cp.rep.print(&line);
            }
            let st = match sys::fstatat(dst_dir, reldir, false) {
                Ok(s) => s,
                Err(e) => {
                    let msg = format!("failed to get attributes of {}", cp.rep.q(prefix));
                    cp.rep.error_io(msg, &e);
                    return false;
                }
            };
            if !x.preserve_mode {
                if omitted_permissions & !st.mode != 0 {
                    omitted_permissions &= !cp.cached_umask();
                }
                let new = &mut attr_list[0];
                if omitted_permissions & !st.mode != 0 || st.mode & S_IRWXU != S_IRWXU {
                    new.st.mode = st.mode | omitted_permissions;
                    new.restore_mode = true;
                }
            }
            let accessible = st.mode | S_IRWXU;
            if st.mode != accessible {
                if let Err(e) = sys::lchmodat(dst_dir, reldir, accessible) {
                    let msg = format!("setting permissions for {}", cp.rep.q(prefix));
                    cp.rep.error_io(msg, &e);
                    return false;
                }
            }
        } else if let Ok(st) = stats {
            if !s_isdir(st.mode) {
                let msg = format!("{} exists but is not a directory", cp.rep.q(prefix));
                cp.rep.error(msg);
                return false;
            }
            *new_dst = false;
        }
        slash += 1;
        while dir.get(slash) == Some(&b'/') {
            slash += 1;
        }
    }
    true
}

/// GNU の `re_protect`: `--parents` で作った途中のディレクトリの属性を直す。
fn re_protect(
    cp: &mut Copier,
    dst_name: &[u8],
    dst_src_off: usize,
    dst_dir: &Dir,
    rel_off: usize,
    attr_list: &[DirAttr],
) -> bool {
    let x = cp.x.clone();
    for p in attr_list {
        let full = &dst_name[..p.slash_offset];
        let src_name = &dst_name[dst_src_off..p.slash_offset];
        let relname = &dst_name[rel_off.min(p.slash_offset)..p.slash_offset];
        if x.preserve_timestamps {
            if let Err(e) = sys::utimensat(dst_dir, relname, Some([p.st.atime, p.st.mtime]), false)
            {
                let msg = format!("failed to preserve times for {}", cp.rep.q(full));
                cp.rep.error_io(msg, &e);
                return false;
            }
        }
        if x.preserve_ownership {
            if let Err(e) = sys::lchownat(dst_dir, relname, p.st.uid, p.st.gid) {
                let code = sys::errno(&e);
                if !((code == sys::EPERM || code == sys::EINVAL) && !x.chown_privileges) {
                    let msg = format!("failed to preserve ownership for {}", cp.rep.q(full));
                    cp.rep.error_io(msg, &e);
                    return false;
                }
                let _ = sys::lchownat(dst_dir, relname, sys::NO_ID, p.st.gid);
            }
        }
        if x.preserve_mode {
            if let Err(e) = sys::qcopy_acl(src_name, None, full, None, p.st.mode) {
                let msg = format!("preserving permissions for {}", cp.rep.ql(full));
                cp.rep.error_io(msg, &e);
                return false;
            }
        } else if p.restore_mode {
            if let Err(e) = sys::lchmodat(dst_dir, relname, p.st.mode) {
                let msg = format!("failed to preserve permissions for {}", cp.rep.q(full));
                cp.rep.error_io(msg, &e);
                return false;
            }
        }
    }
    true
}
