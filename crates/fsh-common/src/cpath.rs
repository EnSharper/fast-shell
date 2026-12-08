//! ファイル名を C の文字列 (NUL で終わる) にする処理。
//!
//! Unix の名前はバイト列なので、システムコールに渡すには末尾に NUL を付ける必要がある。
//! 名前の途中に NUL があると C では途中で切れた名前になるため、変換せずに `nul_errno`
//! (各コマンドの従来の値。`EINVAL` か `ENOENT`) の誤りにする。コマンドの引数・環境変数・
//! `readdir` の名前には NUL が入らないので、この誤りは実際には起こらない。

use std::ffi::{CStr, CString};
use std::io;

/// `name` を NUL で終わる文字列にする。
///
/// # Errors
///
/// `name` の途中に NUL があれば `nul_errno` の OS エラーを返す。
pub fn c_path(name: &[u8], nul_errno: i32) -> io::Result<CString> {
    CString::new(name).map_err(|_| io::Error::from_raw_os_error(nul_errno))
}

/// スタックの領域で変換する名前の長さの上限 (NUL を除いてこれ未満)。
const SMALL: usize = 256;

/// `name` を NUL で終わる文字列にして `f` を呼ぶ。途中に NUL があれば `f` を呼ばずに
/// `nul_errno` の誤り。
///
/// 短い名前はスタックの領域に写し、ファイルごとのメモリの確保を避ける (多数のファイルを扱う
/// 場合の速さのため)。再帰する処理の各段のスタックにバッファが積まれないよう、インライン展開
/// しない。
///
/// # Errors
///
/// `name` の途中に NUL があれば、`f` を呼ばずに `nul_errno` の OS エラーを返す。
#[inline(never)]
pub fn with_c_path<R>(name: &[u8], nul_errno: i32, f: impl FnOnce(&CStr) -> R) -> io::Result<R> {
    if name.len() < SMALL {
        let mut buf = [0u8; SMALL];
        buf[..name.len()].copy_from_slice(name);
        match CStr::from_bytes_until_nul(&buf) {
            Ok(c) if c.to_bytes().len() == name.len() => Ok(f(c)),
            _ => Err(io::Error::from_raw_os_error(nul_errno)),
        }
    } else {
        Ok(f(&c_path(name, nul_errno)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convert() {
        assert_eq!(c_path(b"a/b", 22).unwrap().as_bytes(), b"a/b");
        assert_eq!(c_path(b"a\0b", 22).unwrap_err().raw_os_error(), Some(22));
        assert_eq!(c_path(b"", 2).unwrap().as_bytes(), b"");
    }

    #[test]
    fn with_c() {
        for len in [0, 1, SMALL - 1, SMALL, SMALL + 1, 4096] {
            let name = vec![b'x'; len];
            let n = with_c_path(&name, 22, |c| c.to_bytes().len()).unwrap();
            assert_eq!(n, len);
            for pos in [0, len / 2, len.saturating_sub(1)] {
                if len == 0 {
                    continue;
                }
                let mut bad = name.clone();
                bad[pos] = 0;
                let e = with_c_path(&bad, 2, |_| ()).unwrap_err();
                assert_eq!(e.raw_os_error(), Some(2));
            }
        }
    }
}
