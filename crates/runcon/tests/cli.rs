//! `runcon` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `runcon` (SELinux が無効な Linux) の出力に合わせている。
//! SELinux が有効なシステムでは、コマンドの実行まで進むため一部のテストを行わない。

use std::path::Path;
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_runcon");

const TRY_HELP: &str = "Try 'runcon --help' for more information.\n";

fn run_env(args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT");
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

fn err(msg: &str) -> (String, String, i32) {
    (String::new(), msg.to_owned(), 125)
}

/// SELinux が有効そうか (selinuxfs がある)。
fn selinux_present() -> bool {
    Path::new("/sys/fs/selinux/enforce").exists() || Path::new("/selinux/enforce").exists()
}

#[test]
fn usage_errors() {
    let cases: [(&[&str], &str); 6] = [
        (&["-x"], "runcon: invalid option -- 'x'"),
        (&["-r"], "runcon: option requires an argument -- 'r'"),
        (&["--role"], "runcon: option '--role' requires an argument"),
        (&["--bogus", "x"], "runcon: unrecognized option '--bogus'"),
        // 文脈だけでコマンドが無い
        (&["true"], "runcon: no command specified"),
        (&["--", "ctx"], "runcon: no command specified"),
    ];
    for (args, msg) in cases {
        assert_eq!(
            result(run(args)),
            err(&format!("{msg}\n{TRY_HELP}")),
            "{args:?}"
        );
    }
    // 同じ部分の 2 度目の指定は、その時点でエラーにする (後ろの不正なオプションより先)
    let fatal: [(&[&str], &str); 4] = [
        (&["-r", "a", "-r", "b", "--bogus"], "runcon: multiple roles"),
        (&["-t", "a", "--type=b"], "runcon: multiple types"),
        (&["-u", "", "-u", ""], "runcon: multiple users"),
        (&["-l", "a", "-l", "b"], "runcon: multiple levelranges"),
    ];
    for (args, msg) in fatal {
        assert_eq!(result(run(args)), err(&format!("{msg}\n")), "{args:?}");
    }
}

#[test]
fn help_and_version() {
    for args in [
        &["--help"][..],
        &["--help", "-r", "a", "-r", "b"],
        &["--he"],
    ] {
        let (out, e, code) = result(run(args));
        assert_eq!((e.as_str(), code), ("", 0), "{args:?}");
        assert!(
            out.starts_with("Usage: runcon CONTEXT COMMAND [args]\n"),
            "{out}"
        );
        assert!(out.contains("  127  if COMMAND cannot be found\n"));
    }
    assert_eq!(
        result(run(&["--vers"])),
        (
            format!("runcon (fast-shell) {}\n", env!("CARGO_PKG_VERSION")),
            String::new(),
            0
        )
    );
    // オペランドの後ろのオプションは解釈しない
    if !selinux_present() {
        assert_eq!(
            result(run(&["x", "--help"])),
            err("runcon: runcon may be used only on a SELinux kernel\n")
        );
    }
}

#[test]
fn without_selinux() {
    if selinux_present() {
        return;
    }
    for args in [
        &["ctx", "true"][..],
        &["-c", "true"],
        &["-u", "x", "-r", "y", "-t", "z", "-l", "s0", "true", "a"],
        &["--", "-c", "x"],
    ] {
        assert_eq!(
            result(run(args)),
            err("runcon: runcon may be used only on a SELinux kernel\n"),
            "{args:?}"
        );
    }
}

/// 引数が無ければ自分のコンテキストを表示する (`/proc/thread-self/attr/current` の内容)。
#[test]
fn current_context() {
    if selinux_present() {
        return;
    }
    let r = result(run(&[]));
    assert_eq!(r, result(run(&["-c"])));
    if cfg!(target_os = "linux") {
        match std::fs::read("/proc/self/attr/current") {
            Ok(data) if !data.is_empty() => {
                // AppArmor などの LSM の値。NUL の手前までを表示する
                let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
                let mut expected = String::from_utf8(data[..end].to_vec()).unwrap();
                expected.push('\n');
                assert_eq!(r, (expected, String::new(), 0));
            }
            Ok(_) => assert_eq!(
                r,
                err("runcon: failed to get current context: Invalid argument\n")
            ),
            Err(e) => {
                let msg = fsh_common::io_error_message(&e);
                assert_eq!(
                    r,
                    err(&format!("runcon: failed to get current context: {msg}\n"))
                );
            }
        }
    } else {
        assert_eq!(
            r,
            err("runcon: failed to get current context: Operation not supported\n")
        );
    }
}
