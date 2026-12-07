//! `pinky` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `pinky` の出力に合わせている。pinky は既定の utmp だけを読み、
//! その中身は環境によって違うため、見出しと長い形式 (utmp を読まない) を確かめる。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_pinky");

const TRY_HELP: &str = "Try 'pinky --help' for more information.\n";

fn run_env(args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .env_remove("LANG")
        .env_remove("LC_TIME")
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

fn run(args: &[&str]) -> Output {
    run_env(args, &[])
}

/// (標準出力, 標準エラー, 終了コード)
fn result(out: Output) -> (String, String, i32) {
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn fail(msg: &str) -> (String, String, i32) {
    (String::new(), format!("pinky: {msg}\n{TRY_HELP}"), 1)
}

#[test]
fn usage_errors() {
    assert_eq!(result(run(&["-x"])), fail("invalid option -- 'x'"));
    assert_eq!(result(run(&["--foo"])), fail("unrecognized option '--foo'"));
    assert_eq!(
        result(run(&["-l"])),
        fail("no username specified; at least one must be specified when using -l")
    );
    assert_eq!(
        result(run(&["-s", "-l", "-b"])),
        fail("no username specified; at least one must be specified when using -l")
    );
}

#[test]
fn help_and_version() {
    let (out, err, code) = result(run(&["--help", "-x"]));
    assert!(out.starts_with("Usage: pinky [OPTION]... [USER]...\n"));
    assert_eq!((err.as_str(), code), ("", 0));
    let (out, _, code) = result(run(&["--version"]));
    assert!(out.starts_with("pinky (fast-shell) "));
    assert_eq!(code, 0);
}

/// 見出しの行 (1 行目)。
fn heading(args: &[&str], envs: &[(&str, &str)]) -> String {
    let (out, _, code) = result(run_env(args, envs));
    assert_eq!(code, 0);
    out.lines().next().unwrap_or("").to_owned()
}

#[test]
fn headings() {
    assert_eq!(
        heading(&[], &[]),
        "Login    Name                 TTY      Idle   When         Where"
    );
    assert_eq!(
        heading(&["-w"], &[]),
        "Login     TTY      Idle   When         Where"
    );
    assert_eq!(
        heading(&["-i"], &[]),
        "Login     TTY      Idle   When        "
    );
    assert_eq!(heading(&["-q"], &[]), "Login     TTY      When        ");
    // C・POSIX 以外のロケールでは時刻の欄が 16 桁
    assert_eq!(
        heading(&["-q"], &[("LC_ALL", "C.UTF-8")]),
        "Login     TTY      When            "
    );
    // -f は見出しを出さない (utmp が空なら何も出ない)
    let (out, _, _) = result(run(&["-f", "no-such-user-for-fsh-test"]));
    assert_eq!(out, "");
}

#[test]
fn long_format_unknown_user() {
    assert_eq!(
        result(run(&["-l", "no-such-user-for-fsh-test", "-b"])),
        (
            "Login name: no-such-user-for-fsh-test   In real life:  ???\n".into(),
            String::new(),
            0
        )
    );
}

#[cfg(unix)]
#[test]
fn long_format_root() {
    // root の情報はシステムで違うため、形だけを確かめる
    let (out, err, code) = result(run(&["-l", "-h", "-p", "root"]));
    assert_eq!((err.as_str(), code), ("", 0));
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines[0].starts_with("Login name: root                        In real life:  "));
    assert!(lines[1].starts_with("Directory: "));
    assert!(lines[1].contains("Shell:  "));
    assert!(out.ends_with("\n\n"));
}
