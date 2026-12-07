//! `nice` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `nice` の出力に合わせている。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_nice");

fn run_env(args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT");
    // PATH に読めないディレクトリ (root 以外で実行したときの /root/... 等) があると、見つからない
    // コマンドが EACCES (126) になるため、標準的なディレクトリだけにする
    #[cfg(unix)]
    cmd.env("PATH", "/usr/bin:/bin");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

/// (標準出力, 標準エラー, 終了コード)
fn result_env(args: &[&str], envs: &[(&str, &str)]) -> (String, String, i32) {
    let out = run_env(args, envs);
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn result(args: &[&str]) -> (String, String, i32) {
    result_env(args, &[])
}

/// nice 値の上限。macOS の `setpriority` はカーネルの `PRIO_MAX` (20) に丸める (GNU も同じ経路)。
const MAX_NICENESS: i32 = if cfg!(target_vendor = "apple") {
    20
} else {
    19
};

const TRY: &str = "Try 'nice --help' for more information.\n";

fn usage(msg: &str) -> (String, String, i32) {
    (String::new(), format!("nice: {msg}\n{TRY}"), 125)
}

fn fatal(msg: &str) -> (String, String, i32) {
    (String::new(), format!("nice: {msg}\n"), 125)
}

/// 引数なしで出力される現在の nice 値。
fn current_niceness() -> i32 {
    let (out, err, code) = result(&[]);
    assert_eq!((err.as_str(), code), ("", 0));
    out.trim_end().parse().unwrap()
}

#[test]
fn print_niceness() {
    assert!((-20..=MAX_NICENESS).contains(&current_niceness()));
}

#[test]
fn help_and_version() {
    let (out, err, code) = result(&["--help"]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.starts_with(
        "Usage: nice [OPTION] [COMMAND [ARG]...]\n\
         Run COMMAND with an adjusted niceness, which affects process scheduling.\n\
         With no COMMAND, print the current niceness.  Niceness values range from\n\
         -20 (most favorable to the process) to 19 (least favorable to the process).\n"
    ));
    assert!(out.contains("  -n, --adjustment=N   add integer N to the niceness (default 10)\n"));
    assert!(out.contains("  125  if the nice command itself fails\n"));
    // 調整値の検査より前にヘルプを表示する
    assert_eq!(result(&["-n", "x", "--he"]), (out, String::new(), 0));
    let (out, err, code) = result(&["--vers", "ls"]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.starts_with("nice (fast-shell) "), "{out}");
}

#[test]
fn usage_errors() {
    assert_eq!(result(&["-n"]), usage("option requires an argument -- 'n'"));
    assert_eq!(
        result(&["--adj"]),
        usage("option '--adjustment' requires an argument")
    );
    assert_eq!(result(&["-x"]), usage("invalid option -- 'x'"));
    assert_eq!(result(&["--foo"]), usage("unrecognized option '--foo'"));
    assert_eq!(
        result(&["--hel=3"]),
        usage("option '--help' doesn't allow an argument")
    );
    assert_eq!(
        result(&["--=5"]),
        usage("option '--=5' is ambiguous; possibilities: '--adjustment' '--help' '--version'")
    );
    for args in [
        &["-n", "5"][..],
        &["-5"],
        &["--5"],
        &["-+5"],
        &["--adjustment=1"],
    ] {
        assert_eq!(
            result(args),
            usage("a command must be given with an adjustment")
        );
    }
}

#[test]
fn invalid_adjustment() {
    assert_eq!(result(&["-n", "x", "ls"]), fatal("invalid adjustment 'x'"));
    assert_eq!(result(&["--adjustment="]), fatal("invalid adjustment ''"));
    assert_eq!(result(&["-n5x"]), fatal("invalid adjustment '5x'"));
    assert_eq!(result(&["-1x", "ls"]), fatal("invalid adjustment '1x'"));
    assert_eq!(
        result(&["-n", "3 ", "ls"]),
        fatal("invalid adjustment '3 '")
    );
    assert_eq!(
        result(&["-n", "1k", "ls"]),
        fatal("invalid adjustment '1k'")
    );
    assert_eq!(
        result_env(&["-n", "x", "ls"], &[("LC_ALL", "C.UTF-8")]),
        fatal("invalid adjustment \u{2018}x\u{2019}")
    );
}

#[cfg(unix)]
#[test]
fn adjust_niceness() {
    let base = current_niceness();
    let expect = |adj: i32| format!("{}\n", (base + adj).clamp(-20, MAX_NICENESS));
    // 権限が無くて下げられない場合は警告だけで続ける
    let lower_ok = |(out, err, code): (String, String, i32), adj: i32| {
        assert_eq!(code, 0, "{err}");
        if err.is_empty() {
            assert_eq!(out, expect(adj));
        } else {
            assert_eq!(err, "nice: cannot set niceness: Permission denied\n");
            assert_eq!(out, expect(0));
        }
    };
    assert_eq!(result(&[BIN]), (expect(10), String::new(), 0));
    assert_eq!(result(&["-n", "3", BIN]), (expect(3), String::new(), 0));
    assert_eq!(result(&["-3", BIN]), (expect(3), String::new(), 0));
    assert_eq!(result(&["-+3", BIN]), (expect(3), String::new(), 0));
    assert_eq!(result(&["-n", " +2", BIN]), (expect(2), String::new(), 0));
    assert_eq!(
        result(&["-7", "-n", "1", BIN]),
        (expect(1), String::new(), 0)
    );
    assert_eq!(
        result(&["-n", "99999999999999999999", BIN]),
        (expect(39), String::new(), 0)
    );
    assert_eq!(result(&["-n", "0", BIN]), (expect(0), String::new(), 0));
    lower_ok(result(&["--5", BIN]), -5);
    lower_ok(result(&["-n", "-99999999999999999999", BIN]), -39);
    // コマンドの後ろはコマンドの引数
    assert_eq!(
        result(&["--", BIN, "-n", "2", BIN]),
        (expect(12), String::new(), 0)
    );
}

#[cfg(unix)]
#[test]
fn command_failures() {
    assert_eq!(
        result(&["nosuch-command-fsh"]),
        (
            String::new(),
            "nice: 'nosuch-command-fsh': No such file or directory\n".into(),
            127
        )
    );
    assert_eq!(
        result(&["-", "5"]),
        (
            String::new(),
            "nice: '-': No such file or directory\n".into(),
            127
        )
    );
    assert_eq!(
        result(&["-n", "1", "/"]),
        (String::new(), "nice: '/': Permission denied\n".into(), 126)
    );
    assert_eq!(result(&["sh", "-c", "exit 3"]).2, 3);
    assert_eq!(
        result(&["sh", "-c", "echo $0 $1", "a", "-n"]),
        ("a -n\n".into(), String::new(), 0)
    );
}

#[cfg(target_os = "linux")]
#[test]
fn write_errors() {
    use std::fs::File;
    use std::process::Stdio;
    let out = Command::new(BIN)
        .env("LC_ALL", "C")
        .stdout(File::create("/dev/full").unwrap())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "nice: write error: No space left on device\n"
    );
    assert_eq!(out.status.code(), Some(125));
    // 標準エラーに書けなければ、exec の失敗の終了コードではなく 125
    let status = Command::new(BIN)
        .args(["nosuch-command-fsh"])
        .stderr(File::create("/dev/full").unwrap())
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(125));
}

#[cfg(windows)]
#[test]
fn windows_commands() {
    assert_eq!(result(&["cmd", "/c", "exit 3"]).2, 3);
    assert_eq!(result(&["-n", "5", "cmd", "/c", "exit 4"]).2, 4);
    assert_eq!(result(&["nosuch-command-fsh"]).2, 127);
    // 通常の優先度クラス (0) から 10 を加えると BELOW_NORMAL (10) で起動する
    if current_niceness() == 0 {
        assert_eq!(result(&[BIN]), ("10\n".into(), String::new(), 0));
        assert_eq!(
            result(&["-n", "19", BIN]),
            ("19\n".into(), String::new(), 0)
        );
        assert_eq!(result(&["-n", "0", BIN]), ("0\n".into(), String::new(), 0));
    }
}
