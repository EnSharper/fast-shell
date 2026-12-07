//! シグナルの説明 (`strsignal`) と送信 (`kill`)。プラットフォームごとの部分。

/// `-t` の表に出すシグナルの説明 (GNU の `strsignal`)。
///
/// Unix では libc の `strsignal` を使う (`setlocale` を呼ばないので、常に C ロケールの英語)。
#[cfg(unix)]
pub fn description(signum: i32) -> Vec<u8> {
    // SAFETY: strsignal は静的な文字列か、スレッドごとの領域に作った文字列を返す。次に呼ぶまでに
    // 複製するので、内容が書き換わることは無い。
    let p = unsafe { libc::strsignal(signum) };
    if p.is_null() {
        return b"?".to_vec();
    }
    // SAFETY: NULL でなければ NUL で終わる C の文字列。
    unsafe { std::ffi::CStr::from_ptr(p) }.to_bytes().to_vec()
}

/// `-t` の表に出すシグナルの説明。MSVC には `strsignal` が無いので、gnulib の `strsignal`
/// (`siglist.h`) の英語の文面にする (表に無いものは `Unknown signal N`)。
#[cfg(windows)]
pub fn description(signum: i32) -> Vec<u8> {
    match signum {
        2 => "Interrupt".to_owned(),
        4 => "Illegal instruction".to_owned(),
        8 => "Floating point exception".to_owned(),
        11 => "Segmentation fault".to_owned(),
        15 => "Terminated".to_owned(),
        22 => "Aborted".to_owned(),
        n => format!("Unknown signal {n}"),
    }
    .into_bytes()
}

/// `pid` にシグナル `signum` を送る (`kill (pid, signum)`)。
///
/// # Errors
///
/// `kill` が失敗した場合 (`ESRCH`・`EPERM`・`EINVAL`)。
#[cfg(unix)]
pub fn send(pid: i32, signum: i32) -> std::io::Result<()> {
    // SAFETY: 引数は整数だけで、メモリを渡さない。
    if unsafe { libc::kill(pid, signum) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// `pid` にシグナル `signum` を送る代わりに、次のように近似する (Windows にはシグナルが無い)。
///
/// - 0: プロセスを開けるか (存在して、問い合わせの権限があるか) だけを確かめる。
/// - それ以外: `TerminateProcess` で終了コード 128 + `signum` (TERM なら 143) で終了させる。
/// - 0 以下の `pid` (プロセスグループ) は `ERROR_INVALID_PARAMETER` で失敗する。
///
/// # Errors
///
/// `OpenProcess`・`TerminateProcess` が失敗した場合。
#[cfg(windows)]
pub fn send(pid: i32, signum: i32) -> std::io::Result<()> {
    use std::io;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    };

    let id = match u32::try_from(pid) {
        Ok(id) if id != 0 => id,
        _ => return Err(io::Error::from_raw_os_error(ERROR_INVALID_PARAMETER as i32)),
    };
    let access = if signum == 0 {
        PROCESS_QUERY_LIMITED_INFORMATION
    } else {
        PROCESS_TERMINATE
    };
    // SAFETY: 整数の引数だけを渡す。失敗したら NULL を返す。
    let handle = unsafe { OpenProcess(access, 0, id) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let result = if signum == 0 {
        Ok(())
    } else {
        // signum は SIGNUM_BOUND (22) 以下の 0 以上の値
        let code = 128 + signum.unsigned_abs();
        // SAFETY: 開いたプロセスのハンドルを渡す。
        if unsafe { TerminateProcess(handle, code) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    };
    // SAFETY: 開いたハンドルを 1 回だけ閉じる。
    unsafe { CloseHandle(handle) };
    result
}
