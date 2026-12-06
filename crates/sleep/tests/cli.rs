//! `sleep` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `sleep` に合わせている。

use std::process::{Command, Output};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_sleep");

fn run_env(args: &[&str], locale: &str) -> Output {
    Command::new(BIN)
        .args(args)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", locale)
        .output()
        .unwrap()
}

/// (標準出力, 標準エラー, 終了コード)
fn run(args: &[&str]) -> (String, String, i32) {
    let out = run_env(args, "C");
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn ok(args: &[&str]) {
    assert_eq!(run(args), (String::new(), String::new(), 0), "{args:?}");
}

fn usage_error(args: &[&str]) -> String {
    let (out, err, code) = run(args);
    assert_eq!((out.as_str(), code), ("", 1), "{args:?}");
    err
}

#[test]
fn sleeps_for_sum() {
    let start = Instant::now();
    ok(&["0.1", "0.05s", "0.001m", "0x1p-4"]);
    // 0.1 + 0.05 + 0.06 + 0.0625
    assert!(start.elapsed() >= Duration::from_millis(272));
}

#[test]
fn zero_and_empty() {
    ok(&["0"]);
    ok(&[
        "0", "0s", "0m", "0h", "0d", "0e5", " 0", "1e-9999", "--", "-0",
    ]);
    // 引数が `--` だけなら 0 秒
    ok(&["--"]);
}

#[test]
fn invalid_intervals() {
    assert_eq!(
        usage_error(&[]),
        "sleep: missing operand\nTry 'sleep --help' for more information.\n"
    );
    assert_eq!(
        usage_error(&["x", "1", "1ss", "--", "-1", "nan", "1 ", ""]),
        "sleep: invalid time interval 'x'\n\
         sleep: invalid time interval '1ss'\n\
         sleep: invalid time interval '-1'\n\
         sleep: invalid time interval 'nan'\n\
         sleep: invalid time interval '1 '\n\
         sleep: invalid time interval ''\n\
         Try 'sleep --help' for more information.\n"
    );
    assert_eq!(
        usage_error(&["-1"]),
        "sleep: invalid option -- '1'\nTry 'sleep --help' for more information.\n"
    );
    let out = run_env(&["a"], "C.UTF-8");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "sleep: invalid time interval \u{2018}a\u{2019}\nTry 'sleep --help' for more information.\n"
    );
}

#[test]
fn help_and_version() {
    let (out, err, code) = run(&["x", "--he"]);
    assert!(out.starts_with("Usage: sleep NUMBER[SUFFIX]...\n"));
    assert_eq!((err.as_str(), code), ("", 0));
    assert_eq!(
        run(&["--v"]).0,
        format!("sleep (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[cfg(unix)]
#[test]
fn infinite_sleep_until_killed() {
    for arg in ["inf", "1e999", "9223372036854775808", "1d"] {
        let mut child = Command::new(BIN).arg(arg).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(child.try_wait().unwrap().is_none(), "{arg}");
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

/// 待っている間は SIGPIPE を無視しない (GNU と同じく、受けたら既定の動作で終了する)。
#[cfg(unix)]
#[test]
fn sigpipe_while_sleeping_terminates() {
    use std::os::unix::process::ExitStatusExt;
    let mut child = Command::new(BIN).arg("10").spawn().unwrap();
    let start = Instant::now();
    // 起動直後 (main の前) ではなく、待っている間に送る
    std::thread::sleep(Duration::from_millis(200));
    let pid = child.id().to_string();
    let status = Command::new("kill")
        .args(["-s", "PIPE", &pid])
        .status()
        .unwrap();
    assert!(status.success());
    let status = child.wait().unwrap();
    assert_eq!(status.signal(), Some(13));
    assert!(start.elapsed() < Duration::from_secs(5));
}
