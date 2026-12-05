//! `OsStr` とバイト列の相互変換。
//!
//! Unix ではファイル名は任意のバイト列なのでそのまま扱う。
//! それ以外 (Windows) では UTF-8 に変換する (不正な部分は U+FFFD に置き換わる)。

use std::borrow::Cow;
use std::ffi::{OsStr, OsString};

/// `OsStr` をバイト列として取り出す。
pub fn to_bytes(s: &OsStr) -> Cow<'_, [u8]> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Cow::Borrowed(s.as_bytes())
    }
    #[cfg(not(unix))]
    {
        match s.to_string_lossy() {
            Cow::Borrowed(s) => Cow::Borrowed(s.as_bytes()),
            Cow::Owned(s) => Cow::Owned(s.into_bytes()),
        }
    }
}

/// バイト列から `OsString` を作る。
pub fn from_bytes(bytes: &[u8]) -> OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        OsStr::from_bytes(bytes).to_owned()
    }
    #[cfg(not(unix))]
    {
        OsString::from(String::from_utf8_lossy(bytes).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let s = OsStr::new("dir/ファイル.txt");
        assert_eq!(to_bytes(s).as_ref(), "dir/ファイル.txt".as_bytes());
        assert_eq!(from_bytes(&to_bytes(s)), s);
    }
}
