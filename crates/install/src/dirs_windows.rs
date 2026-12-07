//! `-d`・`-D` のディレクトリの作成 (Windows)。gnulib の `mkancesdirs`・`make_dir_parents`・
//! `dirchownmod` を、先頭からの名前で近似する (記述子からの相対名の操作が無いため)。
//! 所有者は扱わず (何もしない)、モードは読み取り専用の属性だけを扱う。

use cp::sys::{Dir, ENOENT, ENOTDIR};

use crate::{ancestor_components, dir_chmod_mode, need_chown, AncestorError};

/// 親ディレクトリ (Windows では名前で扱うので何も持たない)。
#[derive(Debug)]
pub struct Parent;

fn errno(e: &std::io::Error) -> i32 {
    cp::sys::errno(e)
}

/// `dir` に入れるか確かめる (`chdir` の代わり)。
fn enter(dir: &[u8]) -> Result<(), i32> {
    let st = cp::sys::stat(dir, true).map_err(|e| errno(&e))?;
    if fsh_common::filemode::s_isdir(st.mode) {
        Ok(())
    } else {
        Err(ENOTDIR)
    }
}

/// gnulib の `mkancesdirs`。
pub fn mkancesdirs(
    file: &[u8],
    mode: u32,
    announce: &mut dyn FnMut(&[u8]),
) -> Result<(Parent, usize), AncestorError> {
    let (components, last) = ancestor_components(file);
    if let Some(&(_, last_sep)) = components.last() {
        if enter(&file[..last_sep]).is_ok() {
            return Ok((Parent, last));
        }
    }
    for (start, sep) in components {
        let name = &file[start..sep];
        if name == b"." {
            continue;
        }
        let prefix = &file[..sep];
        let mut make_dir_errno = 0;
        if name != b".." {
            match cp::sys::mkdirat(&Dir::cwd(), prefix, mode) {
                Ok(()) => announce(prefix),
                Err(e) => make_dir_errno = errno(&e),
            }
        }
        if let Err(e) = enter(prefix) {
            let errno = if make_dir_errno != 0 && e == ENOENT {
                make_dir_errno
            } else {
                e
            };
            return Err(AncestorError { errno, len: sep });
        }
    }
    Ok((Parent, last))
}

/// `full` (先頭からの名前) を作る。
pub fn mkdir(_parent: &Parent, full: &[u8], _name: &[u8], mode: u32) -> Result<(), i32> {
    cp::sys::mkdirat(&Dir::cwd(), full, mode).map_err(|e| errno(&e))
}

/// gnulib の `dirchownmod` (名前で行う)。
#[expect(
    clippy::too_many_arguments,
    reason = "gnulib の dirchownmod と同じ引数"
)]
pub fn dirchownmod(
    _parent: &Parent,
    full: &[u8],
    _name: &[u8],
    _made: bool,
    owner: u32,
    group: u32,
    mode: u32,
    mode_bits: u32,
) -> Result<(), i32> {
    let st = cp::sys::stat(full, true).map_err(|e| errno(&e))?;
    if !fsh_common::filemode::s_isdir(st.mode) {
        return Err(ENOTDIR);
    }
    // 所有者は扱わない (変えたものとして判定だけ合わせる)
    let chowned = need_chown(st.uid, st.gid, owner, group);
    if let Some(m) = dir_chmod_mode(st.mode, chowned, mode, mode_bits) {
        let p = std::path::PathBuf::from(fsh_common::osstr::from_bytes(full));
        let mut perm = std::fs::metadata(&p).map_err(|e| errno(&e))?.permissions();
        perm.set_readonly(m & 0o222 == 0);
        std::fs::set_permissions(&p, perm).map_err(|e| errno(&e))?;
    }
    Ok(())
}
