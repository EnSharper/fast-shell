//! `sum` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `sum` の出力に合わせている。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_sum");

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。
fn workdir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("sum-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn sum_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    let mut child = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env_remove("LC_CTYPE")
        .env_remove("LANG")
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // 標準入力を読まない場合に書き込みが EPIPE になっても無視する
    let _ = child.stdin.take().unwrap().write_all(stdin);
    child.wait_with_output().unwrap()
}

fn stdout_of(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).unwrap()
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8(out.stderr.clone()).unwrap()
}

#[test]
fn bsd_from_stdin() {
    let out = sum_in(Path::new("."), &[], b"hello\n");
    assert_eq!(stdout_of(&out), "36979     1\n");
    let out = sum_in(Path::new("."), &["-r"], b"");
    assert_eq!(stdout_of(&out), "00000     0\n");
    // 1 KiB 単位で切り上げる
    let out = sum_in(Path::new("."), &[], &[b'x'; 1025]);
    assert_eq!(stdout_of(&out), "00056     2\n");
}

#[test]
fn sysv_from_stdin() {
    let out = sum_in(Path::new("."), &["-s"], b"hello\n");
    assert_eq!(stdout_of(&out), "542 1\n");
    let out = sum_in(Path::new("."), &["--sysv"], &[b'x'; 100_000]);
    assert_eq!(stdout_of(&out), "7095 196\n");
}

#[test]
fn file_names_and_errors() {
    let dir = workdir("files");
    std::fs::write(dir.join("h"), b"hello\n").unwrap();
    let out = sum_in(&dir, &["h", "missing", "-"], b"abc");
    assert_eq!(stdout_of(&out), "36979     1 h\n16556     1 -\n");
    assert!(stderr_of(&out).starts_with("sum: missing: "));
    assert_eq!(out.status.code(), Some(1));
    // ファイルを 1 つだけ指定しても名前を表示する
    let out = sum_in(&dir, &["-s", "h"], b"");
    assert_eq!(stdout_of(&out), "542 1 h\n");
}

#[test]
fn option_errors() {
    let out = sum_in(Path::new("."), &["-x"], b"");
    assert_eq!(
        stderr_of(&out),
        "sum: invalid option -- 'x'\nTry 'sum --help' for more information.\n"
    );
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn help_and_version() {
    let out = sum_in(Path::new("."), &["--help"], b"");
    assert!(stdout_of(&out).starts_with("Usage: sum [OPTION]... [FILE]...\n"));
    let out = sum_in(Path::new("."), &["--version"], b"");
    assert!(stdout_of(&out).starts_with("sum (fast-shell) "));
}
