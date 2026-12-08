//! Windows での作成処理 (近似)。
//!
//! Windows にはモードのビットも umask も無いため、`-m` は解釈するだけで無視する。作業ディレクトリは
//! 変えず、`-p` の途中のディレクトリは先頭からの名前 (`a`、`a/b`、…) で `std::fs::create_dir`
//! (`CreateDirectoryW`) する。区切りは `/` と `\` の両方。

use std::ffi::{OsStr, OsString};

use fsh_common::filename::{is_slash, windows_root_prefix_len};
use fsh_common::osstr;

use crate::{Report, Settings};

fn is_dir(name: &OsStr) -> bool {
    std::fs::metadata(name).is_ok_and(|m| m.is_dir())
}

/// 複数のオペランドを順に処理する。終了コードを返す。
pub fn process_files(dirs: &[OsString], settings: &Settings, report: &mut Report) -> i32 {
    let mut status = 0;
    for dir in dirs {
        if !make_dir(dir, settings, report) {
            status = 1;
        }
    }
    status
}

fn make_dir(dir: &OsStr, s: &Settings, report: &mut Report) -> bool {
    let bytes = osstr::to_bytes(dir);
    if s.parents && !make_ancestors(&bytes, report) {
        return false;
    }
    match std::fs::create_dir(dir) {
        Ok(()) => {
            report.announce(&bytes);
            true
        }
        Err(_) if s.parents && is_dir(dir) => true,
        Err(e) => {
            report.error("cannot create directory", &bytes, &e);
            false
        }
    }
}

/// 途中のディレクトリを先頭から順に作る (gnulib の `mkancesdirs` と同じ区切り方。
/// `.`・`..` の要素は作らない)。
fn make_ancestors(file: &[u8], report: &mut Report) -> bool {
    // ドライブ名 (gnulib の `FILE_SYSTEM_PREFIX_LEN`) と、UNC の共有名・デバイスパスは作らない
    let start = windows_root_prefix_len(file);
    let mut sep: Option<usize> = None;
    let mut component = start;
    for i in start..file.len() {
        let c = file[i];
        let p = i + 1;
        let next = file.get(p).copied();
        if next.is_some_and(is_slash) {
            if !is_slash(c) {
                sep = Some(p);
            }
        } else if let (true, Some(_), Some(sep)) = (is_slash(c), next, sep) {
            let name = &file[component..sep];
            if name != b"." && name != b".." {
                let prefix = &file[..sep];
                let prefix_os = osstr::from_bytes(prefix);
                match std::fs::create_dir(&prefix_os) {
                    Ok(()) => report.announce(prefix),
                    Err(_) if is_dir(&prefix_os) => {}
                    Err(e) => {
                        report.error("cannot create directory", prefix, &e);
                        return false;
                    }
                }
            }
            component = p;
        }
    }
    true
}
