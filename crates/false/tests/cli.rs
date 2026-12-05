//! `false` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `false` に合わせている。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_false");

fn run(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .unwrap()
}

#[test]
fn ignores_arguments() {
    for args in [
        &[][..],
        &["a", "b"],
        &["--help", "--version"],
        &["--version", "x"],
        &["--he"],
        &["--vers"],
        &["-h"],
        &["--help=x"],
        &[""],
        &["--", "--help"],
    ] {
        let out = run(args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(out.stdout.is_empty() && out.stderr.is_empty(), "{args:?}");
    }
}

#[test]
fn help_and_version() {
    // GNU と同じく、--help でも終了コードは 1
    let out = run(&["--help"]);
    assert_eq!(out.status.code(), Some(1));
    let help = String::from_utf8(out.stdout).unwrap();
    assert!(help.starts_with("Usage: false [ignored command line arguments]\n"));
    assert!(help.contains("Exit with a status code indicating failure.\n"));
    assert!(out.stderr.is_empty());

    let out = run(&["--version"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("false (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let full = std::fs::File::create("/dev/full").unwrap();
    let out = Command::new(BIN)
        .arg("--version")
        .stdout(full)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "false: write error: No space left on device\n"
    );
}
