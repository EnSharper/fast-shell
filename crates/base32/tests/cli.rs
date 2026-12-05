//! `base32` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `base32` の出力に合わせている。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_base32");

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。
fn workdir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("base32-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("d")).unwrap();
    dir
}

/// 標準入力をパイプで与えて実行する。
fn run_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    let mut child = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child_stdin = child.stdin.take().unwrap();
    let stdin = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = child_stdin.write_all(&stdin);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

fn run(args: &[&str], stdin: &[u8]) -> Output {
    run_in(Path::new("."), args, stdin)
}

/// 正常終了を確かめて標準出力を返す。
fn ok(args: &[&str], stdin: &[u8]) -> Vec<u8> {
    let out = run(args, stdin);
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0));
    out.stdout
}

/// 終了コード 1 を確かめて (標準出力, 標準エラー) を返す。
fn fail(args: &[&str], stdin: &[u8]) -> (Vec<u8>, String) {
    let out = run(args, stdin);
    assert_eq!(out.status.code(), Some(1));
    (out.stdout, String::from_utf8(out.stderr).unwrap())
}

#[test]
fn encode() {
    assert_eq!(ok(&[], b"foobar"), b"MZXW6YTBOI======\n");
    assert_eq!(ok(&[], b""), b"");
    assert_eq!(ok(&["-w", "7"], b"hello"), b"NBSWY3D\nP\n");
    assert_eq!(ok(&["-w0"], b"hello"), b"NBSWY3DP");
    let input: Vec<u8> = (0..=255).cycle().take(100_000).collect();
    let out = ok(&[], &input);
    assert_eq!(ok(&["-d"], &out), input);
}

#[test]
fn decode() {
    assert_eq!(ok(&["-d"], b"MZXW\n6YQ=\n"), b"foob");
    assert_eq!(ok(&["-di"], b"MZ XW\n6YQ="), b"foob");
    let (out, err) = fail(&["-d"], b"MZXW6Y=A");
    assert_eq!(out, b"foo");
    assert_eq!(err, "base32: invalid input\n");
    // 8 文字に満たない組は何も出力しない
    let (out, _) = fail(&["-d"], b"MZXW6YQ");
    assert!(out.is_empty());
    // 小文字は受け付けない
    let (out, _) = fail(&["-d"], b"mzxw6yq=");
    assert!(out.is_empty());
}

#[test]
fn usage_errors() {
    let (_, err) = fail(&["-w", "1k"], b"");
    assert_eq!(err, "base32: invalid wrap size: '1k'\n");
    let (_, err) = fail(&["-x"], b"");
    assert_eq!(
        err,
        "base32: invalid option -- 'x'\nTry 'base32 --help' for more information.\n"
    );
    let dir = workdir("errors");
    let out = run_in(&dir, &["-d", "d"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stderr, b"base32: read error: Is a directory\n");
}

#[test]
fn help_and_version() {
    let help = String::from_utf8(ok(&["--help"], b"")).unwrap();
    assert!(help.starts_with(
        "Usage: base32 [OPTION]... [FILE]\nBase32 encode or decode FILE, or standard input, to standard output.\n"
    ));
    let version = String::from_utf8(ok(&["--version"], b"")).unwrap();
    assert!(version.starts_with("base32 (fast-shell) "));
}
