//! Windows のホスト名の取得 (hostname・uname の `-n`・hostid が使う)。

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;

use windows_sys::Win32::Foundation::{GetLastError, ERROR_MORE_DATA};
use windows_sys::Win32::System::SystemInformation::{ComputerNameDnsHostname, GetComputerNameExW};

/// 最初に試すバッファの大きさ (UTF-16 の要素数。DNS の名前の最大 255 文字と終端の NUL)。
const INITIAL_LEN: usize = 256;

/// DNS のホスト名 (`GetComputerNameExW` の `ComputerNameDnsHostname`。ドメインを含まない)。
///
/// バッファが足りなければ (`ERROR_MORE_DATA`)、必要な大きさで取り直す。
///
/// # Errors
///
/// `GetComputerNameExW` が失敗した場合 (`GetLastError` の値)。
pub fn dns_hostname() -> io::Result<OsString> {
    let mut buf = vec![0u16; INITIAL_LEN];
    loop {
        let mut len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        // SAFETY: buf は len 要素の書き込み可能な領域 (len は buf.len() 以下)。len は
        // 書き込み可能な u32 で、呼び出しの間だけ使われる。
        if unsafe { GetComputerNameExW(ComputerNameDnsHostname, buf.as_mut_ptr(), &raw mut len) }
            != 0
        {
            // 成功時の len は終端の NUL を含まない
            buf.truncate((len as usize).min(buf.len()));
            return Ok(OsString::from_wide(&buf));
        }
        // SAFETY: 引数を取らない。
        let code = unsafe { GetLastError() };
        // 失敗時の len は終端の NUL を含む必要な大きさ
        if code != ERROR_MORE_DATA || len as usize <= buf.len() {
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        buf.resize(len as usize, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dns_hostname_is_a_name() {
        let name = dns_hostname().unwrap();
        let name = name.to_string_lossy();
        assert!(!name.is_empty());
        assert!(!name.contains('\0'), "{name:?}");
        // ドメインを含まない
        assert!(!name.contains('.'), "{name:?}");
    }
}
