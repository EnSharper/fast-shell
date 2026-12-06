//! プラットフォーム依存の処理 (シグナル・パイプの判定・poll・close)。

use std::fs::File;
use std::io;

/// [`wait_input_or_broken_output`] の結果 (GNU の `iopoll` の戻り値)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollEvent {
    /// 入力がブロックせずに読める (データがあるか、終わりに達した)。
    InputReady,
    /// 出力先のパイプの読み手が終了した。
    #[cfg_attr(not(unix), expect(dead_code, reason = "Unix 以外では poll を使わない"))]
    BrokenOutput,
}

/// SIGINT を無視する (`-i`)。Windows では Ctrl+C を無視する。
pub fn ignore_interrupts() {
    #[cfg(unix)]
    // SAFETY: シグナルの処理方法を SIG_IGN にするだけで、ハンドラは登録しない。
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
    }
    #[cfg(windows)]
    // SAFETY: ハンドラに NULL を渡すと、呼び出したプロセスが Ctrl+C を無視するようになる。
    unsafe {
        windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 1);
    }
}

/// 入力が poll で待つ意味のあるもの (通常ファイル・ブロックデバイス以外) か
/// (GNU の `iopoll_input_ok`)。Unix 以外では poll を使わないので常に偽。
pub fn input_pollable(input: &File) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        !input
            .metadata()
            .is_ok_and(|m| m.file_type().is_file() || m.file_type().is_block_device())
    }
    #[cfg(not(unix))]
    {
        let _ = input;
        false
    }
}

/// 出力先がパイプ (FIFO) か (GNU の `iopoll_output_ok` / `isapipe`)。
pub fn is_pipe(output: &File) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        output.metadata().is_ok_and(|m| m.file_type().is_fifo())
    }
    #[cfg(not(unix))]
    {
        let _ = output;
        false
    }
}

/// 入力が読めるようになるか、出力先のパイプが壊れるまで待つ (GNU の `iopoll`)。
#[cfg(unix)]
pub fn wait_input_or_broken_output(input: &File, output: &File) -> io::Result<PollEvent> {
    use std::os::fd::AsRawFd;
    let mut pfds = [
        libc::pollfd {
            fd: input.as_raw_fd(),
            // POLLRDBAND は illumos・macOS 向け (GNU と同じ)
            events: libc::POLLIN | libc::POLLRDBAND,
            revents: 0,
        },
        libc::pollfd {
            fd: output.as_raw_fd(),
            events: libc::POLLRDBAND,
            revents: 0,
        },
    ];
    loop {
        // SAFETY: `pfds` は有効な 2 要素の配列で、呼び出し中は借用している。
        let r = unsafe { libc::poll(pfds.as_mut_ptr(), 2, -1) };
        if r < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if pfds[0].revents != 0 {
            return Ok(PollEvent::InputReady);
        }
        if pfds[1].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Ok(PollEvent::BrokenOutput);
        }
    }
}

/// Unix 以外では poll を使わない ([`input_pollable`] が常に偽なので呼ばれない)。
#[cfg(not(unix))]
pub fn wait_input_or_broken_output(_input: &File, _output: &File) -> io::Result<PollEvent> {
    Ok(PollEvent::InputReady)
}

/// 非ブロッキングの出力先が書き込めるようになるまで待つ。
/// 待てなかったら偽 (GNU の `fwait_for_nonblocking_write`)。
#[cfg(unix)]
pub fn wait_writable(output: &File) -> bool {
    use std::os::fd::AsRawFd;
    let mut pfd = libc::pollfd {
        fd: output.as_raw_fd(),
        events: libc::POLLOUT,
        revents: 0,
    };
    loop {
        // SAFETY: `pfd` は有効な pollfd で、呼び出し中は借用している。
        let r = unsafe { libc::poll(&mut pfd, 1, -1) };
        if r < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return false;
        }
        // POLLERR 等でも書き込みを再試行してエラーを得る
        if pfd.revents != 0 {
            return true;
        }
    }
}

#[cfg(not(unix))]
pub fn wait_writable(_output: &File) -> bool {
    false
}

/// ファイルを閉じ、エラーを返す (`File` の drop は close のエラーを無視するため)。
#[cfg(unix)]
pub fn close(file: File) -> io::Result<()> {
    use std::os::fd::IntoRawFd;
    let fd = file.into_raw_fd();
    // SAFETY: `fd` は `file` から所有権ごと取り出したもので、ここで一度だけ閉じる。
    if unsafe { libc::close(fd) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
pub fn close(file: File) -> io::Result<()> {
    drop(file);
    Ok(())
}

/// 標準入力を `File` として取得する。
///
/// Unix では GNU と同じく記述子 0 をそのまま使う (複製しないので、記述子が尽きていても
/// 失敗しない)。返した `File` を閉じると記述子 0 も閉じる (GNU も終了前に閉じる)。
///
/// # Safety
///
/// プロセスで 1 回だけ呼ぶこと (2 回目は同じ記述子を二重に所有し、二重に閉じることになる)。
/// また、返した `File` が生きている間は `std::io::stdin` を使わないこと。
pub unsafe fn stdin_file() -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::fd::FromRawFd;
        // SAFETY: 記述子 0〜2 は起動時から開いている (閉じていれば fsh_common::stdfds が
        // 起動時に逆向きの /dev/null で埋める。開けなければ std が abort する)。呼び出し側が 1 回だけ呼ぶことを保証するので、
        // 記述子 0 の所有者はこの `File` だけになる。
        Ok(unsafe { File::from_raw_fd(0) })
    }
    #[cfg(not(unix))]
    {
        fsh_common::stdin_file()
    }
}

/// 標準出力を `File` として取得する。
///
/// Unix では GNU と同じく記述子 1 をそのまま使う ([`stdin_file`] と同じ理由)。
///
/// # Safety
///
/// プロセスで 1 回だけ呼ぶこと (2 回目は同じ記述子を二重に所有し、二重に閉じることになる)。
/// また、返した `File` が生きている間は `std::io::stdout` を使わないこと。
pub unsafe fn stdout_file() -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::fd::FromRawFd;
        // SAFETY: 記述子 1 は起動時から開いている (閉じていれば fsh_common::stdfds が起動時に
        // 逆向きの /dev/null で埋める。開けなければ std が abort する)。呼び出し側が
        // 1 回だけ呼ぶことを保証するので、記述子 1 の所有者はこの `File` だけになる。
        Ok(unsafe { File::from_raw_fd(1) })
    }
    #[cfg(not(unix))]
    {
        fsh_common::stdout_file()
    }
}
