//! プロセスの環境 (`environ`) の走査と、環境を空にする処理。
//!
//! GNU の env・printenv は `environ` を直接走査し、`=` の無い要素や同じ名前の重複も
//! そのまま扱う。`std::env::vars_os` は `=` の無い要素を飛ばし、要素ごとに複製するため、
//! Unix では `environ` を直接読む。Windows では `std::env::vars_os` を使う。
//!
//! `environ` は libc の `putenv`・`setenv` などが書き換える (配列が作り直されることもある)
//! ため、ここの関数は環境を変更する処理と同時に呼ばないことを呼び出し側が約束する (`unsafe`)。

/// 環境変数 `name` の値をバイト列で返す (C の `getenv`)。未設定なら `None`。
///
/// Unix では値のバイト列をそのまま、Windows では [`osstr::to_bytes`](crate::osstr::to_bytes) の
/// 変換 (UTF-8。不正な部分は U+FFFD) で返す。
pub fn getenv(name: &str) -> Option<Vec<u8>> {
    std::env::var_os(name).map(|v| crate::osstr::to_bytes(&v).into_owned())
}

/// 環境の各要素を、`=` の無いものも含めてそのまま (複製せずに) 順に `f` に渡す
/// (GNU の `for (char **e = environ; *e; e++)`)。Windows では各変数を `NAME=VALUE` の形にして渡す。
///
/// 借用は `f` の呼び出しの間だけ有効。
///
/// # Safety
///
/// 呼び出しの間 (`f` の中を含む)、どのスレッドも環境を変更しないこと
/// (`std::env::set_var`・`remove_var`、libc の `putenv`・`setenv`・`unsetenv`、[`clear`] 等)。
pub unsafe fn for_each_entry(mut f: impl FnMut(&[u8])) {
    #[cfg(unix)]
    {
        use std::ffi::CStr;
        let mut p = current();
        if p.is_null() {
            return;
        }
        // SAFETY: `environ` は NUL 終端の文字列へのポインタの、ヌルポインタで終わる配列。
        // 呼び出し側の約束により、読む間は変更されないため有効なまま。
        unsafe {
            while !(*p).is_null() {
                f(CStr::from_ptr(*p).to_bytes());
                p = p.add(1);
            }
        }
    }
    #[cfg(not(unix))]
    for (k, v) in std::env::vars_os() {
        let mut entry = crate::osstr::to_bytes(&k).into_owned();
        entry.push(b'=');
        entry.extend_from_slice(&crate::osstr::to_bytes(&v));
        f(&entry);
    }
}

/// 名前が `name` の変数の値を、環境の順にすべて `found` に渡す (同じ名前が重複していれば
/// それぞれ渡す。GNU の printenv と同じ)。1 つでも見つかれば真。
///
/// `name` が空なら何も渡さず偽。`name` は `=` を含まないこと (含めば一致しない)。
/// Windows では名前の大文字・小文字を区別せず、1 つだけ渡す (`std::env::var_os`)。
///
/// # Safety
///
/// [`for_each_entry`] と同じ (呼び出しの間、どのスレッドも環境を変更しないこと)。
pub unsafe fn lookup(name: &[u8], mut found: impl FnMut(&[u8])) -> bool {
    if name.is_empty() {
        return false;
    }
    #[cfg(unix)]
    {
        let mut matched = false;
        // SAFETY: 呼び出し側の約束による。`found` が環境を変更しないことも同じ約束に含まれる。
        unsafe {
            for_each_entry(|entry| {
                if let Some(value) = entry
                    .strip_prefix(name)
                    .and_then(|rest| rest.strip_prefix(b"="))
                {
                    found(value);
                    matched = true;
                }
            });
        }
        matched
    }
    #[cfg(not(unix))]
    match std::env::var_os(crate::osstr::from_bytes(name)) {
        Some(value) => {
            found(&crate::osstr::to_bytes(&value));
            true
        }
        None => false,
    }
}

/// 環境を空にする (GNU の env `-i` と同じく、`environ` を空の配列に向ける)。
///
/// 元の配列は解放しない (libc が管理する)。
///
/// # Safety
///
/// どのスレッドも環境を読み書きしていないこと (単一スレッドのプロセスで、環境を走査している
/// 途中でないこと)。`std::env` の関数も含む。
#[cfg(unix)]
pub unsafe fn clear() {
    use std::ffi::c_char;
    let empty: &'static mut [*mut c_char; 1] = Box::leak(Box::new([std::ptr::null_mut()]));
    // SAFETY: 指す配列はヌルポインタで終わり、解放されない (leak)。他のスレッドが環境を
    // 使っていないことは呼び出し側の約束による。
    unsafe { set(empty.as_mut_ptr()) };
}

// libc の `environ`。`putenv` などが書き換えるため `static mut` として宣言し、
// 参照を作らずに生ポインタ経由で読み書きする
#[cfg(all(unix, not(target_vendor = "apple")))]
extern "C" {
    static mut environ: *mut *mut std::ffi::c_char;
}

/// 現在の `environ` の値。
#[cfg(all(unix, not(target_vendor = "apple")))]
pub(crate) fn current() -> *const *const std::ffi::c_char {
    // SAFETY: libc が定義する `environ` の値を (参照を作らずに) 読むだけ。
    unsafe { (&raw const environ).read() }.cast_const().cast()
}

/// # Safety
///
/// `env` はヌルポインタで終わる配列で、解放されないこと。他のスレッドが環境を使っていないこと。
#[cfg(all(unix, not(target_vendor = "apple")))]
unsafe fn set(env: *mut *mut std::ffi::c_char) {
    // SAFETY: 呼び出し側の約束による。参照を作らずに書き込む。
    unsafe { (&raw mut environ).write(env) };
}

/// 現在の `environ` の値 (Apple は共有ライブラリから `environ` を直接参照できない)。
#[cfg(target_vendor = "apple")]
pub(crate) fn current() -> *const *const std::ffi::c_char {
    // SAFETY: `_NSGetEnviron` は `environ` へのポインタを返す (ヌルにならない)。
    unsafe { (*libc::_NSGetEnviron()).cast_const().cast() }
}

/// # Safety
///
/// `env` はヌルポインタで終わる配列で、解放されないこと。他のスレッドが環境を使っていないこと。
#[cfg(target_vendor = "apple")]
unsafe fn set(env: *mut *mut std::ffi::c_char) {
    // SAFETY: `_NSGetEnviron` は `environ` へのポインタを返す。書き込みの条件は呼び出し側の約束による。
    unsafe { *libc::_NSGetEnviron() = env };
}

#[cfg(test)]
mod tests {
    use super::*;

    // テストは並行して走るため、環境を変更するテストは置かない (`clear` は env のテストで確かめる)

    #[test]
    fn entries_match_std() {
        let mut entries = Vec::new();
        // SAFETY: fsh-common のテストは環境を変更しない。
        unsafe { for_each_entry(|e| entries.push(e.to_vec())) };
        // `=` を含む要素は std の vars_os と同じ内容・順序
        let ours: Vec<Vec<u8>> = entries
            .into_iter()
            .filter(|e| e.iter().skip(1).any(|&b| b == b'='))
            .collect();
        let std: Vec<Vec<u8>> = std::env::vars_os()
            .map(|(k, v)| {
                let mut e = crate::osstr::to_bytes(&k).into_owned();
                e.push(b'=');
                e.extend_from_slice(&crate::osstr::to_bytes(&v));
                e
            })
            .collect();
        assert_eq!(ours, std);
    }

    #[test]
    fn lookup_requires_exact_name() {
        // テストの実行環境には PATH がある前提
        let mut values = Vec::new();
        // SAFETY: fsh-common のテストは環境を変更しない。
        unsafe {
            assert!(lookup(b"PATH", |v| values.push(v.to_vec())));
            assert!(!lookup(b"", |_| {}));
            assert!(!lookup(b"PAT", |_| {}));
            assert!(!lookup(b"PATH=", |_| {}));
            assert!(!lookup(b"FSH_COMMON_SURELY_UNSET_VARIABLE", |_| {}));
        }
        let path = std::env::var_os("PATH").unwrap();
        assert_eq!(
            values.first().map(Vec::as_slice),
            Some(crate::osstr::to_bytes(&path).as_ref())
        );
    }
}
