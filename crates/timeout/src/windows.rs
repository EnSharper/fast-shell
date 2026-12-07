//! Windows: シグナルもプロセスグループも無いので、次のように近似する。
//!
//! - コマンドは子プロセスとして起動し、`--foreground` でなければ Job Object に入れる
//!   (コマンドが後で起動するプロセスも同じ Job に入る)。
//! - 時間切れになったら、Job (`--foreground` ならコマンドだけ) を `TerminateJobObject`・
//!   `TerminateProcess` で終了させる。コマンドの終了コードは Unix でシグナルで終わったときのシェルの値
//!   (128 + シグナル番号。TERM なら 143) にする。シグナル 0 (`-s 0`) では何もしない。
//! - `-k` は、最初の終了で止まらなかった場合 (`-s 0`) に、その秒数の後でもう一度
//!   (SIGKILL の 9 で) 終了させる。
//! - timeout 自身の終了コードは、時間切れなら 124 (`--preserve-status` ならコマンドの値)。
//!   SIGKILL で強制終了してコマンドが 137 で終わった場合は、Unix と同じく 137。
//! - Ctrl+C はコマンドにも届くので、timeout 自身は無視してコマンドの終了を待つ。

use std::os::windows::io::AsRawHandle;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{TerminateProcess, WaitForSingleObject, INFINITE};

use crate::args::Options;
use crate::{EXIT_TIMEDOUT, PROG};

/// SIGKILL の番号 (`-k` の 2 回目の終了で使う。Windows のシグナルの表には無い)。
const SIGKILL: i32 = 9;

/// コマンドを起動し、終了を待って終了コードを返す。
pub fn run(opts: &Options, utf8: bool) -> i32 {
    let job = if opts.foreground {
        std::ptr::null_mut()
    } else {
        // SAFETY: 名前の無い Job Object を既定のセキュリティ属性で作るだけ。失敗したら NULL。
        unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) }
    };
    let mut child = match std::process::Command::new(&opts.command[0])
        .args(&opts.command[1..])
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            let (msg, status) = crate::exec_failure(&opts.command[0], &e, utf8);
            fsh_common::report_error_bytes(PROG, &msg);
            return status;
        }
    };
    let process = child.as_raw_handle() as HANDLE;
    let mut job = job;
    // SAFETY: 作った Job と、生きている子プロセスのハンドルを渡す。
    if !job.is_null() && unsafe { AssignProcessToJobObject(job, process) } == 0 {
        // Job に入れられなければ (Job を許さない別の Job の中など)、コマンドだけを終了させる
        // SAFETY: 作った Job のハンドルを閉じるだけ。
        unsafe { CloseHandle(job) };
        job = std::ptr::null_mut();
    }
    // Ctrl+C はコマンドに任せる (この設定は起動済みの子には影響しない)
    fsh_common::signal::ignore_interrupts();

    let mut timed_out = false;
    let mut killed = false;
    if !wait_for(process, opts.duration) {
        timed_out = true;
        terminate(opts, job, process, opts.signal, utf8);
        // SIGKILL で終わったら --preserve-status が無くても 137 (Unix と同じ)
        killed = opts.signal == SIGKILL;
        if !killed && opts.kill_after != 0.0 && !wait_for(process, opts.kill_after) {
            terminate(opts, job, process, SIGKILL, utf8);
            killed = true;
        }
    }
    let status = match child.wait() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            fsh_common::report_error(
                PROG,
                format!(
                    "error waiting for command: {}",
                    fsh_common::io_error_message(&e)
                ),
            );
            crate::EXIT_CANCELED
        }
    };
    // 終了させる前にコマンドが自分で終わっていれば、強制終了の扱いにしない
    let killed = killed && status == 128 + SIGKILL;
    if timed_out && !opts.preserve_status && !killed {
        EXIT_TIMEDOUT
    } else {
        status
    }
}

/// `process` の終了を最大 `seconds` 秒 (0 なら無制限) 待つ。終了したら真。
fn wait_for(process: HANDLE, seconds: f64) -> bool {
    let deadline = if seconds == 0.0 {
        None
    } else {
        Duration::try_from_secs_f64(seconds)
            .ok()
            .and_then(|d| Instant::now().checked_add(d))
    };
    loop {
        let ms = match deadline {
            // 0 と、範囲を超える長さは無制限に待つ
            None => INFINITE,
            Some(deadline) => {
                let left = deadline.saturating_duration_since(Instant::now());
                // ミリ秒に切り上げる (INFINITE と同じ値にはしない)
                let ms = left.as_nanos().div_ceil(1_000_000);
                u32::try_from(ms).unwrap_or(INFINITE - 1).min(INFINITE - 1)
            }
        };
        // SAFETY: 生きている子プロセスのハンドルを待つだけ。
        let r = unsafe { WaitForSingleObject(process, ms) };
        if r != WAIT_TIMEOUT {
            return true;
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return false;
        }
    }
}

/// シグナル `sig` の代わりに、Job (無ければコマンド) を終了コード 128 + `sig` で終了させる。
fn terminate(opts: &Options, job: HANDLE, process: HANDLE, sig: i32, utf8: bool) {
    if opts.verbose {
        let name = fsh_common::signal::sig2str_or_number(sig);
        let msg = crate::verbose_message(&name, &opts.command[0], utf8);
        let _ = std::io::Write::write_all(&mut std::io::stderr().lock(), &msg);
    }
    if sig == 0 {
        return;
    }
    let code = 128 + sig as u32;
    // SAFETY: 作った Job か、生きている子プロセスのハンドルを渡す。失敗は無視する。
    unsafe {
        if job.is_null() {
            TerminateProcess(process, code);
        } else {
            TerminateJobObject(job, code);
        }
    }
}
