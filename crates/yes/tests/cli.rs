//! `yes` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `yes` の出力に合わせている。

use std::io::Read;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_yes");

/// 標準出力の先頭 `len` バイトを読んでから読み手を閉じ、(読んだ内容, 終了コード) を返す。
fn head(args: &[&str], len: usize) -> (Vec<u8>, Option<i32>) {
    let mut child = Command::new(BIN)
        .args(args)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = vec![0; len];
    child.stdout.take().unwrap().read_exact(&mut out).unwrap();
    let status = child.wait_with_output().unwrap();
    assert!(status.stderr.is_empty(), "{args:?}");
    (out, status.status.code())
}

fn run(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        .output()
        .unwrap()
}

#[test]
fn repeats_y() {
    let (out, code) = head(&[], 1 << 20);
    assert_eq!(out, b"y\n".repeat(1 << 19));
    // 読み手が閉じたら静かに終了する
    assert_eq!(code, Some(0));
}

#[test]
fn joins_operands() {
    assert_eq!(head(&["a b", "", "c"], 21).0, b"a b  c\n".repeat(3));
    assert_eq!(head(&[""], 5).0, b"\n\n\n\n\n");
    assert_eq!(head(&["--", "--help"], 14).0, b"--help\n--help\n");
    assert_eq!(head(&["--", "--", "-"], 10).0, b"-- -\n-- -\n");
    assert_eq!(head(&["x", "-"], 8).0, b"x -\nx -\n");
}

#[test]
fn long_lines_and_odd_lengths() {
    // バッファの大きさで割り切れない長さでも行が途切れない
    let word = "0123456789".repeat(1000) + "abc";
    let line = format!("{word}\n");
    let (out, _) = head(&[&word], line.len() * 30 + 7);
    assert_eq!(out, (line.repeat(31).as_bytes()[..line.len() * 30 + 7]));
    let (out, _) = head(&["12345678"], 9 * 100_000);
    assert_eq!(out, b"12345678\n".repeat(100_000));
}

#[test]
fn usage_errors() {
    let out = run(&["a", "-x", "--help"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "yes: invalid option -- 'x'\nTry 'yes --help' for more information.\n"
    );
    let out = run(&["--help=1"]);
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "yes: option '--help' doesn't allow an argument\nTry 'yes --help' for more information.\n"
    );
}

#[test]
fn help_and_version() {
    let out = run(&["a", "--he"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8(out.stdout)
        .unwrap()
        .starts_with("Usage: yes [STRING]...\n"));
    let out = run(&["--vers"]);
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("yes (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let full = std::fs::File::create("/dev/full").unwrap();
    let out = Command::new(BIN).stdout(full).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "yes: standard output: No space left on device\n"
    );
}
