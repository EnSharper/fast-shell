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
    let help = fsh_testutil::assert_help_status(
        BIN,
        &["--help"],
        "Usage: false [ignored command line arguments]\n",
        1,
    );
    assert!(help.contains("Exit with a status code indicating failure.\n"));
    fsh_testutil::assert_version_status(BIN, &["--version"], "false", 1);
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    fsh_testutil::assert_write_error(BIN, &["--version"], "false");
}
