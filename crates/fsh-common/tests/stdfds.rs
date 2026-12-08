//! 標準入出力を閉じて起動したときの扱い (`fsh_common::stdfds`) の結合テスト。
//!
//! このテストの実行ファイル自身を、fd 0〜2 の一部を閉じて起動し直し、子プロセスの中で
//! 起動時の初期化関数 (ELF の `.init_array`・Apple の `__mod_init_func`) が閉じていた fd を
//! 記録し、逆向きの `/dev/null` で埋めたことを確かめる。macOS の CI でも走らせ、初期化関数が
//! std の初期化より前に呼ばれることを確認する。

#![cfg(unix)]

use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

/// 子プロセスとして起動されたことと、閉じた fd の一覧 (`"1"`・`"02"` など) を伝える環境変数。
const CHILD_ENV: &str = "FSH_STDFDS_TEST_CHILD";

/// 子プロセスの中で検査する。親から起動されたとき以外は何もしない。
///
/// 結果は終了コードで返す (標準エラー出力を閉じた場合はメッセージが失われるため)。
#[test]
#[expect(
    clippy::disallowed_macros,
    reason = "テストの子プロセスの結果を表示する"
)]
#[expect(
    clippy::disallowed_methods,
    reason = "テストの子プロセスの結果を終了コードで返す"
)]
fn child_probe() {
    let Some(closed) = std::env::var_os(CHILD_ENV) else {
        return;
    };
    let closed = closed.into_string().unwrap();
    let mut failures = Vec::new();
    for fd in 0..=2 {
        let expect_closed = closed.contains(char::from(b'0' + fd as u8));
        if fsh_common::stdfds::was_closed(fd) != expect_closed {
            failures.push(format!("was_closed({fd}) != {expect_closed}"));
        }
        if fsh_common::stdfds::closed_error(fd).is_some() != expect_closed {
            failures.push(format!("closed_error({fd})"));
        }
        // 閉じていた fd も埋められて開いている (std が O_RDWR で開き直していない)
        // SAFETY: F_GETFL は fd の状態を読むだけ。
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags == -1 {
            failures.push(format!("fd {fd} is not open"));
            continue;
        }
        let mode = flags & libc::O_ACCMODE;
        if expect_closed {
            let want = if fd == 0 {
                libc::O_WRONLY
            } else {
                libc::O_RDONLY
            };
            if mode != want {
                failures.push(format!("fd {fd}: access mode {mode:#o}, want {want:#o}"));
            }
        }
    }
    if closed.contains('1') {
        // 標準出力への書き込みは GNU と同じく EBADF になる
        match fsh_common::write_stdout(b"x") {
            Err(e) if e.raw_os_error() == Some(libc::EBADF) => {}
            r => failures.push(format!("write_stdout: {r:?}")),
        }
    }
    if closed.contains('1') {
        // close_in_child を使うと子には閉じた fd 1 が渡り、使わなければ埋めた /dev/null が渡る
        // (`: 3>&1` は fd 1 が閉じていればリダイレクトの失敗で 0 以外の終了コードになる)
        for (close, want_ok) in [(true, false), (false, true)] {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", ": 3>&1"])
                .stdin(Stdio::null())
                .stderr(Stdio::null());
            if close {
                fsh_common::stdfds::close_in_child(&mut cmd, &[1]);
            }
            match cmd.status() {
                Ok(st) if st.success() == want_ok => {}
                r => failures.push(format!("child (close_in_child: {close}): {r:?}")),
            }
        }
    }
    if closed.contains('0') {
        let mut buf = [0u8; 1];
        match fsh_common::stdin_file().and_then(|mut f| f.read(&mut buf)) {
            Err(e) if e.raw_os_error() == Some(libc::EBADF) => {}
            r => failures.push(format!("read stdin: {r:?}")),
        }
    }
    if !failures.is_empty() {
        eprintln!("{}", failures.join("\n"));
        std::process::exit(1);
    }
    std::process::exit(0);
}

/// `fds` を閉じてこのテストの実行ファイルを起動し直し、[`child_probe`] の結果を確かめる。
fn check(fds: &'static [i32]) {
    let closed: String = fds.iter().map(|fd| fd.to_string()).collect();
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", "child_probe", "--test-threads=1", "--nocapture"])
        .env(CHILD_ENV, &closed)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    // SAFETY: fork 後の子では close (async-signal-safe) だけを呼び、メモリを確保しない。
    unsafe {
        cmd.pre_exec(move || {
            for &fd in fds {
                if libc::close(fd) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "closed {closed}: {:?}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn closed_stdout() {
    check(&[1]);
}

#[test]
fn closed_stdin() {
    check(&[0]);
}

#[test]
fn closed_stdin_and_stderr() {
    check(&[0, 2]);
}

#[test]
fn all_closed() {
    check(&[0, 1, 2]);
}

#[test]
fn none_closed() {
    check(&[]);
}
