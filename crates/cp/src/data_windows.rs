//! 通常のファイルの内容のコピー (Windows)。`read`・`write` でそのままコピーする (穴は作らない)。

use std::fs::File;
use std::io::Write;

use fsh_common::safeio::safe_read;

use crate::copy::{CopyDebug, DataError, DebugVal};
use crate::options::SparseType;
use crate::sys::Stat;

/// GNU の `IO_BUFSIZE`。
const IO_BUFSIZE: usize = 128 * 1024;

/// 内容のコピーの指定。
pub struct ContentsOptions {
    pub sparse_mode: SparseType,
    pub allow_reflink: bool,
}

/// 内容をコピーする (`copy_file_range`・`SEEK_HOLE` の無い環境の GNU と同じく `read`・`write`)。
pub fn copy_contents(
    mut src: &File,
    mut dst: &File,
    _src_sb: &Stat,
    _dst_sb: &Stat,
    opts: &ContentsOptions,
    buf: &mut Vec<u8>,
    debug: &mut CopyDebug,
) -> Result<(), DataError> {
    debug.sparse_detection = DebugVal::No;
    debug.offload = if opts.allow_reflink {
        DebugVal::Unsupported
    } else {
        DebugVal::Avoided
    };
    let _ = opts.sparse_mode;
    if buf.len() < IO_BUFSIZE {
        // `vec!` はゼロのページをそのまま使える確保 (calloc 相当) になり、埋め直さずに済む
        *buf = vec![0; IO_BUFSIZE];
    }
    loop {
        let n = match safe_read(&mut src, &mut buf[..]) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) => return Err(DataError::Read(e)),
        };
        dst.write_all(&buf[..n]).map_err(DataError::Write)?;
    }
}
