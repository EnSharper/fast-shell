//! ページ境界に揃えた入出力のバッファ (GNU の `alignalloc`)。
//!
//! `iflag=direct` / `oflag=direct` では、読み書きするメモリがページ境界に揃っている必要がある。
//! 大きなバッファ (`bs=1G` 等) でも実際に読み書きした分しかメモリを使わないよう、`calloc` 相当の
//! [`std::alloc::alloc_zeroed`] (大きな領域は 0 のページを遅延して割り当てる) で確保する。

use std::alloc::{self, Layout};
use std::ptr::NonNull;

/// ページ境界に揃えたバイト列。
pub struct AlignedBuf {
    base: NonNull<u8>,
    layout: Layout,
    /// 使う領域の先頭 (`base` からの位置)。
    offset: usize,
    len: usize,
}

impl AlignedBuf {
    /// `len` バイトの 0 で埋めた領域を `align` (2 の累乗) の境界に揃えて確保する。
    /// 確保できなければ `None`。
    pub fn new(len: usize, align: usize) -> Option<AlignedBuf> {
        let align = align.max(1);
        debug_assert!(align.is_power_of_two());
        // 先頭を揃えるための余り (align - 1) を加えて、8 バイト境界で確保する。
        // 境界の大きい Layout で確保すると、std は calloc を使わずに確保した領域を
        // 0 で埋める (ページを実際に割り当ててしまう) ため。
        let size = len.checked_add(align - 1)?.max(1);
        let layout = Layout::from_size_align(size, 8).ok()?;
        // SAFETY: layout の大きさは 1 以上。
        let base = NonNull::new(unsafe { alloc::alloc_zeroed(layout) })?;
        let offset = base.as_ptr().align_offset(align);
        if offset > align - 1 {
            // SAFETY: 直前に同じ layout で確保した領域を解放する。
            unsafe { alloc::dealloc(base.as_ptr(), layout) };
            return None;
        }
        Some(AlignedBuf {
            base,
            layout,
            offset,
            len,
        })
    }

    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: base + offset から len バイトは確保済みで 0 に初期化されており、
        // self が生きている間は有効。
        unsafe { std::slice::from_raw_parts(self.base.as_ptr().add(self.offset), self.len) }
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: as_slice と同じ。&mut self により排他的に借用している。
        unsafe { std::slice::from_raw_parts_mut(self.base.as_ptr().add(self.offset), self.len) }
    }
}

impl Drop for AlignedBuf {
    fn drop(&mut self) {
        // SAFETY: new で同じ layout で確保した領域を 1 度だけ解放する。
        unsafe { alloc::dealloc(self.base.as_ptr(), self.layout) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligned() {
        let mut b = AlignedBuf::new(10000, 4096).unwrap();
        assert_eq!(b.as_slice().as_ptr() as usize % 4096, 0);
        assert_eq!(b.as_slice().len(), 10000);
        assert!(b.as_slice().iter().all(|&c| c == 0));
        b.as_mut_slice()[9999] = 1;
        assert_eq!(b.as_slice()[9999], 1);
        assert!(AlignedBuf::new(usize::MAX - 10, 4096).is_none());
    }
}
