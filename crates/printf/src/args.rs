//! コマンドライン引数の参照。
//!
//! 大量の引数 (`printf '%s\n' $(seq 100000)` 等) で引数を `OsString` に複製する時間と
//! メモリを省くため、Unix では C の `main` が受け取った `argv` を複製せずに参照する
//! (GNU と同じ)。Windows では `args_os` を UTF-8 のバイト列にしたものを参照する。

use std::ffi::{c_char, CStr};

/// C の `argv` の要素 (NUL 終端の文字列へのポインタ) の列。
///
/// 各要素が有効な文字列を指すことは [`RawArgs::new`] の呼び出し側が保証する。
#[derive(Clone, Copy)]
pub struct RawArgs<'a>(&'a [*const c_char]);

impl<'a> RawArgs<'a> {
    /// # Safety
    ///
    /// `v` の各要素は、`'a` の間有効で変更されない NUL 終端の文字列を指すこと。
    #[cfg_attr(
        all(windows, not(test)),
        expect(dead_code, reason = "Windows では argv を使わない")
    )]
    pub unsafe fn new(v: &'a [*const c_char]) -> Self {
        RawArgs(v)
    }
}

/// 引数の列 (の一部)。
#[derive(Clone, Copy)]
pub enum Args<'a> {
    /// C の `argv` の要素 (NUL 終端の文字列へのポインタ)。
    #[cfg_attr(
        all(windows, not(test)),
        expect(dead_code, reason = "Windows では argv を使わない")
    )]
    Raw(RawArgs<'a>),
    /// バイト列にした引数。
    #[cfg_attr(
        all(unix, not(test)),
        expect(dead_code, reason = "Unix では argv を直接参照する")
    )]
    Owned(&'a [Vec<u8>]),
}

impl<'a> Args<'a> {
    /// 引数の数。
    pub fn len(&self) -> usize {
        match self {
            Args::Raw(v) => v.0.len(),
            Args::Owned(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// `i` 番目の引数。
    pub fn get(&self, i: usize) -> Option<&'a [u8]> {
        match *self {
            Args::Raw(v) => v.0.get(i).map(|&p| {
                // SAFETY: `RawArgs::new` の約束により、各要素は `'a` の間有効な NUL 終端の
                // 文字列を指す。
                unsafe { CStr::from_ptr(p) }.to_bytes()
            }),
            Args::Owned(v) => v.get(i).map(Vec::as_slice),
        }
    }

    /// 先頭の `n` 個を除いた残り。
    pub fn skip(&self, n: usize) -> Args<'a> {
        match *self {
            Args::Raw(v) => Args::Raw(RawArgs(v.0.get(n..).unwrap_or(&[]))),
            Args::Owned(v) => Args::Owned(v.get(n..).unwrap_or(&[])),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_and_owned() {
        let a = c"abc";
        let b = c"";
        let raw = [a.as_ptr(), b.as_ptr()];
        // SAFETY: 要素は 'static な C 文字列を指す。
        let args = Args::Raw(unsafe { RawArgs::new(&raw) });
        assert_eq!(args.len(), 2);
        assert_eq!(args.get(0), Some(&b"abc"[..]));
        assert_eq!(args.skip(1).get(0), Some(&b""[..]));
        assert_eq!(args.skip(3).len(), 0);
        let owned = vec![b"x".to_vec()];
        let args = Args::Owned(&owned);
        assert_eq!(args.get(0), Some(&b"x"[..]));
        assert_eq!(args.get(1), None);
        assert!(args.skip(1).is_empty());
    }
}
