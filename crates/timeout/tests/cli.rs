//! `timeout` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `timeout` の出力に合わせている。時間切れを確かめるテストは
//! 0.2 秒程度の短い時間と、十分に長いコマンド (数秒) を組み合わせる。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_timeout");

fn run_with(args: &[&str], locale: &str) -> Output {
    Command::new(BIN)
        .args(args)
        .env("LC_ALL", locale)
        .output()
        .unwrap()
}

/// (標準出力, 標準エラー, 終了コード)
fn result_with(args: &[&str], locale: &str) -> (String, String, i32) {
    let out = run_with(args, locale);
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap_or(-1),
    )
}

fn result(args: &[&str]) -> (String, String, i32) {
    result_with(args, "C")
}

const TRY: &str = "Try 'timeout --help' for more information.\n";

fn usage(msg: &str) -> (String, String, i32) {
    (String::new(), format!("{msg}{TRY}"), 125)
}

#[test]
fn missing_operands() {
    // GNU はメッセージを出さずに Try ... だけを表示する
    assert_eq!(result(&[]), usage(""));
    assert_eq!(result(&["1"]), usage(""));
    assert_eq!(result(&["-v", "--", "1"]), usage(""));
}

#[test]
fn invalid_arguments() {
    assert_eq!(
        result(&["x", "true"]),
        usage("timeout: invalid time interval 'x'\n")
    );
    assert_eq!(
        result(&["1ss", "true"]),
        usage("timeout: invalid time interval '1ss'\n")
    );
    assert_eq!(
        result(&["--", "-1", "true"]),
        usage("timeout: invalid time interval '-1'\n")
    );
    assert_eq!(
        result(&["-k", "x", "--help"]),
        usage("timeout: invalid time interval 'x'\n")
    );
    assert_eq!(
        result(&["-s", "FOO", "1", "true"]),
        usage("timeout: 'FOO': invalid signal\n")
    );
    assert_eq!(result(&["-x"]), usage("timeout: invalid option -- 'x'\n"));
    assert_eq!(
        result(&["--foo"]),
        usage("timeout: unrecognized option '--foo'\n")
    );
    assert_eq!(
        result_with(&["x", "true"], "C.UTF-8"),
        usage("timeout: invalid time interval ‘x’\n")
    );
}

#[test]
fn help() {
    let (out, err, code) = result(&["--help"]);
    assert!(out.starts_with("Usage: timeout [OPTION] DURATION COMMAND [ARG]...\n"));
    assert_eq!((err.as_str(), code), ("", 0));
    // DURATION の後ろの --help はコマンドの引数
    #[cfg(unix)]
    assert_eq!(
        result(&["1", "echo", "x", "--help"]),
        ("x --help\n".into(), String::new(), 0)
    );
}

#[cfg(unix)]
mod unix {
    use super::*;

    fn sh(args: &[&str], script: &str) -> (String, String, i32) {
        let mut v: Vec<&str> = args.to_vec();
        v.extend(["sh", "-c", script]);
        result(&v)
    }

    #[test]
    fn exit_status_of_command() {
        for code in [0, 1, 124, 125, 126, 127, 255] {
            let (_, _, got) = sh(&["5"], &format!("exit {code}"));
            assert_eq!(got, code);
        }
        let (out, _, code) = result(&["5", "echo", "a", "b"]);
        assert_eq!((out.as_str(), code), ("a b\n", 0));
    }

    #[test]
    fn command_not_run() {
        assert_eq!(
            result(&["1", "/nonexistent-fsh-dir/x"]),
            (
                String::new(),
                "timeout: failed to run command '/nonexistent-fsh-dir/x': No such file or directory\n"
                    .into(),
                127
            )
        );
        assert_eq!(
            result(&["1", "/"]),
            (
                String::new(),
                "timeout: failed to run command '/': Permission denied\n".into(),
                126
            )
        );
    }

    #[test]
    fn timed_out() {
        assert_eq!(
            result(&["0.2", "sleep", "5"]),
            (String::new(), String::new(), 124)
        );
        assert_eq!(
            result(&["-v", "0.2", "sleep", "5"]),
            (
                String::new(),
                "timeout: sending signal TERM to command 'sleep'\n".into(),
                124
            )
        );
        // --preserve-status ではコマンドの終了コード (シェルと同じく 128 + シグナル番号)
        assert_eq!(
            result(&["--preserve-status", "-s", "HUP", "0.2", "sleep", "5"]).2,
            129
        );
        // SIGKILL はプロセスグループの timeout 自身にも届く (シェルでは 137)
        use std::os::unix::process::ExitStatusExt;
        let out = run_with(&["-s", "KILL", "0.2", "sleep", "5"], "C");
        assert_eq!(out.status.signal(), Some(9));
        assert_eq!(result(&["--foreground", "0.2", "sleep", "5"]).2, 124);
        // 0 は時間切れにしない
        assert_eq!(result(&["0", "true"]).2, 0);
    }

    #[test]
    fn kill_after() {
        // TERM を無視するコマンドには -k の後で KILL を送り、timeout 自身もそれで終わる
        let out = run_with(
            &[
                "-v",
                "-k",
                "0.2",
                "0.2",
                "sh",
                "-c",
                "trap '' TERM; sleep 5",
            ],
            "C",
        );
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(out.status.signal(), Some(9));
        assert_eq!(
            String::from_utf8(out.stderr).unwrap(),
            "timeout: sending signal TERM to command 'sh'\n\
             timeout: sending signal KILL to command 'sh'\n"
        );
        // --foreground では timeout 自身には送らず、137 で終わる
        assert_eq!(
            sh(
                &["--foreground", "-k", "0.2", "0.2"],
                "trap '' TERM; sleep 5"
            )
            .2,
            137
        );
        // 時間内に終われば時間切れの扱い (124)
        assert_eq!(sh(&["0.2"], "trap '' TERM; sleep 0.6; exit 5").2, 124);
        assert_eq!(
            sh(
                &["--preserve-status", "0.2"],
                "trap '' TERM; sleep 0.6; exit 5"
            )
            .2,
            5
        );
    }

    #[test]
    fn command_killed_by_signal() {
        use std::os::unix::process::ExitStatusExt;
        // 時間切れでなければ、同じシグナルで timeout 自身も終わる
        let out = run_with(&["5", "sh", "-c", "kill -USR1 $$"], "C");
        assert_eq!(out.status.signal(), Some(libc_sigusr1()));
        let out = run_with(&["5", "sh", "-c", "kill -INT $$"], "C");
        assert_eq!(out.status.signal(), Some(2));
    }

    fn libc_sigusr1() -> i32 {
        if cfg!(target_vendor = "apple") {
            30
        } else {
            10
        }
    }

    #[test]
    fn stderr_write_error() {
        // GNU は終了時に標準エラーの書き込みエラーを見つけると 125 で終わる
        let script = format!("'{BIN}' -v 0.2 sleep 5 2>&-");
        let out = Command::new("sh").args(["-c", &script]).output().unwrap();
        assert_eq!(out.status.code(), Some(125));
        // コマンドを起動できなかった子の表示の失敗も同じ (/dev/full は Linux にしか無い)
        if cfg!(target_os = "linux") {
            let script = format!("'{BIN}' 1 /nonexistent-fsh-dir/x 2>/dev/full");
            let out = Command::new("sh").args(["-c", &script]).output().unwrap();
            assert_eq!(out.status.code(), Some(125));
        }
        let script = format!("'{BIN}' 1 /nonexistent-fsh-dir/x 2>&-");
        let out = Command::new("sh").args(["-c", &script]).output().unwrap();
        assert_eq!(out.status.code(), Some(125));
        // 何も書かなければ影響しない
        let script = format!("'{BIN}' -v 1 true 2>&-");
        let out = Command::new("sh").args(["-c", &script]).output().unwrap();
        assert_eq!(out.status.code(), Some(0));
    }

    #[test]
    fn group_is_killed() {
        // 孫プロセスもプロセスグループごと止まる (sleep が残っていれば echo まで待つ)
        let start = std::time::Instant::now();
        let out = Command::new(BIN)
            .args(["0.3", "sh", "-c", "sleep 5 & sleep 5; wait"])
            .stdout(std::process::Stdio::piped())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(124));
        // パイプの書き込み側を持つ孫 (sleep) が残っていれば output() は 5 秒待つ
        assert!(start.elapsed() < std::time::Duration::from_secs(4));
    }
}
