//! 通常のファイルの内容のコピー (Unix。GNU の copy.c の `sparse_copy`・`lseek_copy`・`copy_reg` の
//! 内容のコピーの部分)。
//!
//! - 穴を探さない場合は `copy_file_range` (Linux) でカーネルの中でコピーする (`--reflink=never`
//!   では使わない。暗黙にクローンされうるため)。使えなければ `read`・`write` に切り替える。
//! - 元が疎らしい (`st_blocks` が大きさより小さい) 場合は `SEEK_DATA`・`SEEK_HOLE` でデータの
//!   範囲だけをコピーし、穴は作る先でも穴にする (`--sparse=never` ならゼロを書く)。
//! - `--sparse=always` では、読んだ内容のうちブロックの大きさ分のゼロの並びを穴にする。

#![allow(
    clippy::useless_conversion,
    clippy::unnecessary_cast,
    reason = "libc の型はプラットフォームによって異なる"
)]

use std::fs::File;
use std::io::{self, Write};
use std::os::fd::AsRawFd;

use fsh_common::safeio::safe_read;

use crate::copy::{CopyDebug, DataError, DebugVal};
use crate::options::SparseType;
use crate::sys::{self, c_ftruncate, c_lseek, off_t, Stat};

/// GNU の `IO_BUFSIZE`。
const IO_BUFSIZE: usize = 128 * 1024;

/// stat-size.h の `ST_BLKSIZE`。
fn st_blksize(sb: &Stat) -> usize {
    match usize::try_from(sb.blksize) {
        Ok(b) if 0 < b && b <= usize::MAX / 8 + 1 => b,
        _ => 512,
    }
}

/// GNU の `io_blksize`。
fn io_blksize(sb: &Stat) -> usize {
    let mut blocksize = st_blksize(sb);
    blocksize += (IO_BUFSIZE - 1) - (IO_BUFSIZE - 1) % blocksize;
    if fsh_common::filemode::s_isreg(sb.mode) && !blocksize.is_power_of_two() {
        if let Some(p) = blocksize.checked_next_power_of_two() {
            if p <= isize::MAX as usize {
                blocksize = p;
            }
        }
    }
    blocksize.min(isize::MAX as usize / 2 + 1)
}

/// gnulib の `buffer_lcm`。
fn buffer_lcm(a: usize, b: usize, lcm_max: usize) -> usize {
    let size = if a == 0 {
        if b != 0 {
            b
        } else {
            8 * 1024
        }
    } else {
        if b != 0 {
            let (mut m, mut n) = (a, b);
            loop {
                let r = m % n;
                if r == 0 {
                    break;
                }
                m = n;
                n = r;
            }
            let q = a / n;
            if let Some(lcm) = q.checked_mul(b) {
                if lcm <= lcm_max {
                    return lcm;
                }
            }
        }
        a
    };
    size.min(lcm_max)
}

/// 走査の方式 (GNU の `enum scantype`)。
enum ScanType {
    Plain,
    Zero,
    /// 最初のデータの位置 (`-1` はデータが無い)。
    Lseek(i64),
}

fn lseek(f: &File, off: i64, whence: i32) -> io::Result<i64> {
    // SAFETY: f は開いた記述子。
    let r = unsafe { c_lseek(f.as_raw_fd(), off as off_t, whence) };
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r as i64)
    }
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
const SEEK_DATA_HOLE: Option<(i32, i32)> = Some((libc::SEEK_DATA, libc::SEEK_HOLE));
#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
const SEEK_DATA_HOLE: Option<(i32, i32)> = None;

/// GNU の `infer_scantype`。
fn infer_scantype(f: &File, sb: &Stat) -> io::Result<ScanType> {
    if !(fsh_common::filemode::s_isreg(sb.mode) && sb.blocks < sb.size / 512) {
        return Ok(ScanType::Plain);
    }
    if let Some((seek_data, _)) = SEEK_DATA_HOLE {
        match lseek(f, 0, seek_data) {
            Ok(off) => return Ok(ScanType::Lseek(off)),
            Err(e) if sys::errno(&e) == sys::ENXIO => return Ok(ScanType::Lseek(-1)),
            Err(e) if sys::errno(&e) != sys::EINVAL && !sys::is_enotsup(sys::errno(&e)) => {
                return Err(e)
            }
            Err(_) => {}
        }
    }
    Ok(ScanType::Zero)
}

/// GNU の `punch_hole`。対応していなければ成功とする。
fn punch_hole(f: &File, offset: i64, length: i64) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // SAFETY: f は開いた記述子。
        let r = unsafe {
            libc::fallocate64(
                f.as_raw_fd(),
                libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE,
                offset as libc::off64_t,
                length as libc::off64_t,
            )
        };
        if r < 0 {
            let e = io::Error::last_os_error();
            let code = sys::errno(&e);
            if !(sys::is_enotsup(code) || code == sys::ENOSYS) {
                return Err(e);
            }
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let _ = (f, offset, length);
        Ok(())
    }
}

/// GNU の `create_hole`。
fn create_hole(f: &File, punch_holes: bool, size: i64) -> Result<(), DataError> {
    let file_end = lseek(f, size, libc::SEEK_CUR).map_err(DataError::LseekDst)?;
    if punch_holes {
        punch_hole(f, file_end - size, size).map_err(DataError::Dealloc)?;
    }
    Ok(())
}

/// gnulib の `full_write` (書けなかったら `ENOSPC`)。
fn full_write(mut f: &File, buf: &[u8]) -> io::Result<()> {
    f.write_all(buf).map_err(|e| {
        if e.kind() == io::ErrorKind::WriteZero {
            sys::from_errno(sys::ENOSPC)
        } else {
            e
        }
    })
}

/// GNU の `write_zeros`。
fn write_zeros(f: &File, mut n: i64) -> io::Result<()> {
    let zeros = vec![0u8; IO_BUFSIZE];
    while n > 0 {
        let k = usize::try_from(n).map_or(IO_BUFSIZE, |n| n.min(IO_BUFSIZE));
        full_write(f, &zeros[..k])?;
        n -= k as i64;
    }
    Ok(())
}

/// gnulib の `is_nul`。
fn is_nul(buf: &[u8]) -> bool {
    // SAFETY: u8 の並びを u64 の並びとして読むだけ (どのビット列も有効な u64)。
    let (head, mid, tail) = unsafe { buf.align_to::<u64>() };
    head.iter().all(|&b| b == 0) && mid.iter().all(|&w| w == 0) && tail.iter().all(|&b| b == 0)
}

/// `copy_file_range` (Linux)。対応していなければ `ENOSYS`。
fn copy_file_range(src: &File, dst: &File, len: usize) -> io::Result<usize> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // SAFETY: どちらも開いた記述子。オフセットは記述子の位置を使う (null)。
        let r = unsafe {
            libc::copy_file_range(
                src.as_raw_fd(),
                std::ptr::null_mut(),
                dst.as_raw_fd(),
                std::ptr::null_mut(),
                len,
                0,
            )
        };
        if r < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(r as usize)
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let _ = (src, dst, len);
        Err(sys::from_errno(sys::ENOSYS))
    }
}

/// GNU の `is_CLONENOTSUP`。
pub fn is_clonenotsup(err: i32) -> bool {
    err == sys::ENOSYS
        || err == sys::ENOTTY
        || sys::is_enotsup(err)
        || err == sys::EINVAL
        || err == sys::EBADF
        || err == sys::EXDEV
        || err == sys::ETXTBSY
        || err == sys::EPERM
        || err == sys::EACCES
}

struct Sparse<'a> {
    src: &'a File,
    dst: &'a File,
    buf: &'a mut Vec<u8>,
    buf_size: usize,
    debug: &'a mut CopyDebug,
}

impl Sparse<'_> {
    /// GNU の `sparse_copy`。読んだバイト数と、最後の操作が穴を作ったかを返す。
    fn sparse_copy(
        &mut self,
        hole_size: usize,
        punch_holes: bool,
        allow_reflink: bool,
        mut max_n_read: u64,
    ) -> Result<(i64, bool), DataError> {
        let mut total_n_read: i64 = 0;
        let mut last_write_made_hole = false;
        if self.debug.sparse_detection == DebugVal::Unknown {
            self.debug.sparse_detection = if hole_size != 0 {
                DebugVal::Yes
            } else {
                DebugVal::No
            };
        } else if hole_size != 0 && self.debug.sparse_detection == DebugVal::External {
            self.debug.sparse_detection = DebugVal::ExternalInternal;
        }
        if hole_size == 0 && allow_reflink {
            while max_n_read != 0 {
                const COPY_MAX: u64 = (isize::MAX as u64) >> 30 << 30;
                let want = max_n_read.min(COPY_MAX) as usize;
                let n_copied = match copy_file_range(self.src, self.dst, want) {
                    Ok(0) => {
                        // /proc のファイルで 0 を返すカーネルがある。何も読んでいなければ read で読む
                        if total_n_read == 0 {
                            break;
                        }
                        self.debug.offload = DebugVal::Yes;
                        return Ok((total_n_read, last_write_made_hole));
                    }
                    Ok(n) => n,
                    Err(e) => {
                        self.debug.offload = DebugVal::Unsupported;
                        let code = sys::errno(&e);
                        if total_n_read == 0 && (is_clonenotsup(code) || code == sys::ENOENT) {
                            break;
                        }
                        if code == sys::EINTR {
                            0
                        } else {
                            return Err(DataError::Copy(e));
                        }
                    }
                };
                self.debug.offload = DebugVal::Yes;
                max_n_read -= n_copied as u64;
                total_n_read += n_copied as i64;
            }
        } else {
            self.debug.offload = DebugVal::Avoided;
        }

        let mut make_hole = false;
        let mut psize: i64 = 0;
        while max_n_read != 0 {
            // GNU と同じく、読み書きでコピーするときだけ確保する (copy_file_range で
            // 済んだファイルでは確保しない)。バッファはファイル・extent をまたいで使い回し、
            // まだ確保していないか、より大きい `buf_size` が要るときだけ作り直す。ループの先頭では
            // 未読・未書き込みのデータが無いので作り直してよい。`vec!` は calloc で確保するため、
            // mmap で得たゼロのページを memset で埋め直さずに済む
            if self.buf.len() < self.buf_size {
                *self.buf = vec![0; self.buf_size];
            }
            let want = usize::try_from(max_n_read).map_or(self.buf_size, |m| m.min(self.buf_size));
            let mut n_read = match safe_read(&mut &*self.src, &mut self.buf[..want]) {
                Ok(n) => n,
                Err(e) => return Err(DataError::Read(e)),
            };
            if n_read == 0 {
                break;
            }
            max_n_read -= n_read as u64;
            total_n_read += n_read as i64;
            let mut csize = if hole_size != 0 {
                hole_size
            } else {
                self.buf_size
            };
            let mut cbuf = 0usize;
            let mut pbuf = 0usize;
            while n_read != 0 {
                let prev_hole = make_hole;
                csize = csize.min(n_read);
                if hole_size != 0 && csize != 0 {
                    make_hole = is_nul(&self.buf[cbuf..cbuf + csize]);
                }
                let transition = make_hole != prev_hole && psize != 0;
                let last_chunk = (n_read == csize && !make_hole) || csize == 0;
                if transition || last_chunk {
                    if !transition {
                        psize += csize as i64;
                    }
                    if !prev_hole {
                        let end = pbuf + psize as usize;
                        full_write(self.dst, &self.buf[pbuf..end]).map_err(DataError::Write)?;
                    } else {
                        create_hole(self.dst, punch_holes, psize)?;
                    }
                    pbuf = cbuf;
                    psize = csize as i64;
                    if last_chunk {
                        if csize == 0 {
                            n_read = 0;
                        }
                        if transition {
                            csize = 0;
                        } else {
                            psize = 0;
                        }
                    }
                } else {
                    psize = psize.checked_add(csize as i64).ok_or(DataError::Overflow)?;
                }
                n_read -= csize;
                cbuf += csize;
            }
            last_write_made_hole = make_hole;
        }
        if make_hole {
            create_hole(self.dst, punch_holes, psize)?;
        }
        Ok((total_n_read, last_write_made_hole))
    }

    /// GNU の `lseek_copy`。
    #[allow(clippy::too_many_arguments, reason = "GNU の関数と同じ引数")]
    fn lseek_copy(
        &mut self,
        hole_size: usize,
        mut ext_start: i64,
        mut src_total_size: i64,
        sparse_mode: SparseType,
        allow_reflink: bool,
    ) -> Result<(), DataError> {
        let (seek_data, seek_hole) = SEEK_DATA_HOLE.expect("SEEK_DATA が使える場合だけ呼ぶ");
        let mut last_ext_start: i64 = 0;
        let mut last_ext_len: i64 = 0;
        let mut dest_pos: i64 = 0;
        let mut wrote_hole_at_eof = true;
        self.debug.sparse_detection = DebugVal::External;
        while 0 <= ext_start {
            let ext_end = match lseek(self.src, ext_start, seek_hole) {
                Ok(e) => e,
                Err(e) if sys::errno(&e) != sys::ENXIO => return Err(DataError::LseekSrc(e)),
                Err(_) => {
                    let mut ext_end = src_total_size;
                    if ext_end <= ext_start {
                        src_total_size =
                            lseek(self.src, 0, libc::SEEK_END).map_err(DataError::LseekSrc)?;
                        if src_total_size <= ext_start {
                            break;
                        }
                        ext_end = src_total_size;
                    }
                    ext_end
                }
            };
            if src_total_size < ext_end {
                src_total_size = ext_end;
            }
            lseek(self.src, ext_start, libc::SEEK_SET).map_err(DataError::LseekSrc)?;
            wrote_hole_at_eof = false;
            let ext_hole_size = ext_start - last_ext_start - last_ext_len;
            if ext_hole_size != 0 {
                if sparse_mode != SparseType::Never {
                    create_hole(self.dst, sparse_mode == SparseType::Always, ext_hole_size)?;
                    wrote_hole_at_eof = true;
                } else {
                    write_zeros(self.dst, ext_hole_size).map_err(DataError::WriteFailed)?;
                }
            }
            let ext_len = ext_end - ext_start;
            last_ext_start = ext_start;
            last_ext_len = ext_len;
            let (n_read, read_hole) = self.sparse_copy(
                if sparse_mode != SparseType::Always {
                    0
                } else {
                    hole_size
                },
                true,
                allow_reflink,
                ext_len as u64,
            )?;
            dest_pos = ext_start + n_read;
            if n_read != 0 {
                wrote_hole_at_eof = read_hole;
            }
            if n_read < ext_len {
                src_total_size = dest_pos;
                break;
            }
            ext_start = match lseek(self.src, dest_pos, seek_data) {
                Ok(s) => s,
                Err(e) if sys::errno(&e) != sys::ENXIO => return Err(DataError::LseekSrc(e)),
                Err(_) => -1,
            };
        }
        if dest_pos < src_total_size || wrote_hole_at_eof {
            let r = if sparse_mode == SparseType::Never {
                write_zeros(self.dst, src_total_size - dest_pos)
            } else {
                ftruncate(self.dst, src_total_size)
            };
            r.map_err(DataError::Extend)?;
        }
        if sparse_mode == SparseType::Always && dest_pos < src_total_size {
            punch_hole(self.dst, dest_pos, src_total_size - dest_pos)
                .map_err(DataError::Dealloc)?;
        }
        Ok(())
    }
}

fn ftruncate(f: &File, len: i64) -> io::Result<()> {
    // SAFETY: f は開いた記述子。
    if unsafe { c_ftruncate(f.as_raw_fd(), len as off_t) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// 内容のコピーの指定。
pub struct ContentsOptions {
    pub sparse_mode: SparseType,
    /// `--reflink=never` でない (`copy_file_range` を使ってよい)。
    pub allow_reflink: bool,
}

/// GNU の `copy_reg` の `if (data_copy_required)` の部分。`src_sb` は開いたコピー元の `fstat`、
/// `dst_sb` は作る先の `fstat`。
pub fn copy_contents(
    src: &File,
    dst: &File,
    src_sb: &Stat,
    dst_sb: &Stat,
    opts: &ContentsOptions,
    buf: &mut Vec<u8>,
    debug: &mut CopyDebug,
) -> Result<(), DataError> {
    let mut buf_size = io_blksize(dst_sb);
    let hole_size = st_blksize(dst_sb);
    let scantype = infer_scantype(src, src_sb).map_err(DataError::LseekSrc)?;
    let make_holes = fsh_common::filemode::s_isreg(dst_sb.mode)
        && (opts.sparse_mode == SparseType::Always
            || (opts.sparse_mode == SparseType::Auto && !matches!(scantype, ScanType::Plain)));
    // 先読みの助言は小さなファイルでは効かないので省く (GNU は常に呼ぶ。結果は変わらない)
    if !(fsh_common::filemode::s_isreg(src_sb.mode) && src_sb.size < IO_BUFSIZE as i64) {
        sys::fadvise_sequential(src);
    }
    if !make_holes {
        let blcm_max = isize::MAX as usize;
        let blcm = buffer_lcm(io_blksize(src_sb), buf_size, blcm_max);
        if fsh_common::filemode::s_isreg(src_sb.mode) {
            if let Ok(size) = usize::try_from(src_sb.size) {
                if size < buf_size {
                    buf_size = size + 1;
                }
            }
        }
        buf_size += blcm - 1;
        buf_size -= buf_size % blcm;
        if buf_size == 0 || blcm_max < buf_size {
            buf_size = blcm;
        }
    }
    let mut sp = Sparse {
        src,
        dst,
        buf,
        buf_size,
        debug,
    };
    match scantype {
        ScanType::Lseek(ext_start) => sp.lseek_copy(
            hole_size,
            ext_start,
            src_sb.size,
            if make_holes {
                opts.sparse_mode
            } else {
                SparseType::Never
            },
            opts.allow_reflink,
        ),
        _ => {
            let (n_read, wrote_hole_at_eof) = sp.sparse_copy(
                if make_holes { hole_size } else { 0 },
                opts.sparse_mode == SparseType::Always,
                opts.allow_reflink,
                u64::MAX,
            )?;
            if wrote_hole_at_eof {
                ftruncate(dst, n_read).map_err(DataError::Extend)?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lcm() {
        assert_eq!(buffer_lcm(4096, 131072, usize::MAX), 131072);
        assert_eq!(buffer_lcm(0, 0, 100), 100);
        assert_eq!(buffer_lcm(6, 4, 100), 12);
        assert_eq!(buffer_lcm(6, 4, 10), 6);
    }

    #[test]
    fn nul() {
        assert!(is_nul(&[0; 100]));
        let mut v = vec![0u8; 100];
        v[99] = 1;
        assert!(!is_nul(&v));
        assert!(is_nul(&[]));
    }
}
