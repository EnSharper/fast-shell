//! BSD・System V の 16 ビットチェックサム (GNU 9.4 の `sum.c`)。
//!
//! sum と cksum (`-a bsd` / `-a sysv`) が使う。

use crate::bytes::prefetch_ahead;

/// BSD のチェックサムを更新する (1 バイトごとに右に 1 ビット回転して加える)。
#[inline]
pub fn bsd_update(mut c: u16, data: &[u8]) -> u16 {
    for &b in data {
        c = c.rotate_right(1).wrapping_add(u16::from(b));
    }
    c
}

/// System V のチェックサムの途中の値 (全バイトの和、2^32 で折り返す) を更新する。
#[inline]
pub fn sysv_update(s: u32, data: &[u8]) -> u32 {
    // 32 個の 16 ビットのレーンに 32 バイトずつ加える (ベクトル化される)。各レーンは 1 回で
    // 最大 255 増えるので、256 回 (8 KiB) ごとにレーンを足し合わせればあふれない
    let mut s = s;
    let mut blocks = data.chunks_exact(8192);
    for block in &mut blocks {
        let mut lanes = [0u16; 32];
        for line in block.chunks_exact(64) {
            prefetch_ahead(line);
            for w in line.chunks_exact(32) {
                for (l, &b) in lanes.iter_mut().zip(w) {
                    *l += u16::from(b);
                }
            }
        }
        let total: u32 = lanes.iter().map(|&l| u32::from(l)).sum();
        s = s.wrapping_add(total);
    }
    blocks
        .remainder()
        .iter()
        .fold(s, |s, &b| s.wrapping_add(u32::from(b)))
}

/// System V のチェックサムを仕上げる。
#[inline]
pub fn sysv_finish(s: u32) -> u16 {
    let r = (s & 0xffff) + (s >> 16);
    ((r & 0xffff) + (r >> 16)) as u16
}

/// `length` バイトを `block` バイト単位に切り上げたブロック数 (GNU の `human_ceiling`)。
///
/// # Panics
///
/// `block` が 0 の場合。
#[inline]
pub fn blocks(length: u64, block: u64) -> u64 {
    length / block + u64::from(length % block != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values() {
        // GNU: printf abc | sum → 16556, printf abc | sum -s → 294
        assert_eq!(bsd_update(0, b"abc"), 16556);
        assert_eq!(sysv_finish(sysv_update(0, b"abc")), 294);
        assert_eq!(bsd_update(0, b""), 0);
        assert_eq!(sysv_finish(sysv_update(0, b"")), 0);
    }

    #[test]
    fn sysv_wraps() {
        let s = sysv_update(u32::MAX - 1, b"\x03");
        assert_eq!(s, 1);
        assert_eq!(sysv_finish(0x0001_ffff), 1);
    }

    #[test]
    fn block_counts() {
        assert_eq!(blocks(0, 1024), 0);
        assert_eq!(blocks(1, 1024), 1);
        assert_eq!(blocks(1024, 1024), 1);
        assert_eq!(blocks(1025, 512), 3);
    }
}
