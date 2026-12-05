//! コマンドライン引数の参照。
//!
//! 大量の引数 (`printf '%s\n' $(seq 100000)` 等) で引数を `OsString` に複製する時間と
//! メモリを省くため、Unix では C の `main` が受け取った `argv` を複製せずに参照する
//! (GNU と同じ)。Windows では `args_os` を UTF-8 のバイト列にしたものを参照する。

use std::ffi::{c_char, CStr};

/// 引数の列 (の一部)。
#[derive(Clone, Copy)]
pub enum Args<'a> {
    /// C の `argv` の要素 (NUL 終端の文字列へのポインタ)。
    #[cfg_attr(
        all(windows, not(test)),
        expect(dead_code, reason = "Windows では argv を使わない")
    )]
    Raw(&'a [*const c_char]),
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
            Args::Raw(v) => v.len(),
            Args::Owned(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// `i` 番目の引数。
    pub fn get(&self, i: usize) -> Option<&'a [u8]> {
        match *self {
            Args::Raw(v) => v.get(i).map(|&p| {
                // SAFETY: `Args::Raw` は C の `main` の `argv` から作り、各要素はプロセスの終了まで
                // 有効な NUL 終端の文字列を指す (`argv[argc]` の NULL は含めていない)。
                unsafe { CStr::from_ptr(p) }.to_bytes()
            }),
            Args::Owned(v) => v.get(i).map(Vec::as_slice),
        }
    }

    /// 先頭の `n` 個を除いた残り。
    pub fn skip(&self, n: usize) -> Args<'a> {
        match *self {
            Args::Raw(v) => Args::Raw(v.get(n..).unwrap_or(&[])),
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
        let args = Args::Raw(&raw);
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
