//! `base64` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `base64` の出力に合わせている。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_base64");

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。
fn workdir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("base64-{name}"));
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
    assert_eq!(ok(&[], b"foobar"), b"Zm9vYmFy\n");
    assert_eq!(ok(&[], b"\xfb\xff"), b"+/8=\n");
    assert_eq!(ok(&[], b""), b"");
    assert_eq!(
        ok(&["-w", "5"], b"hello world!"),
        b"aGVsb\nG8gd2\n9ybGQ\nh\n"
    );
    assert_eq!(ok(&["-w0"], b"hello world!"), b"aGVsbG8gd29ybGQh");
    // 既定は 76 桁 (57 バイト)
    let out = ok(&[], &[0u8; 100]);
    assert_eq!(out.len(), 136 + 2);
    assert_eq!(out[76], b'\n');
    // SIMD で符号化する長さとその残り
    let input: Vec<u8> = (0..=255).cycle().take(100_000).collect();
    let out = ok(&["-w", "0"], &input);
    assert_eq!(ok(&["-d"], &out), input);
}

#[test]
fn decode() {
    assert_eq!(ok(&["-d"], b"Zm9v\nYmFy\n"), b"foobar");
    assert_eq!(ok(&["--decode"], b"YQ==YQ=="), b"aa");
    assert_eq!(ok(&["-di"], b"Zm9v!YmFy\r\n"), b"foobar");
    // 不正な組の途中まで復号できたバイトも出力する
    let (out, err) = fail(&["-d"], b"YQ=A");
    assert_eq!(out, b"a");
    assert_eq!(err, "base64: invalid input\n");
    let (out, _) = fail(&["-d"], b"YQ");
    assert_eq!(out, b"a");
    let (out, _) = fail(&["-d"], b"Zm9v\r\n");
    assert_eq!(out, b"foo");
    // base64url の文字は受け付けない
    let (out, _) = fail(&["-d"], b"-_8=");
    assert!(out.is_empty());
}

#[test]
fn usage_errors() {
    let (_, err) = fail(&["-w", "x"], b"");
    assert_eq!(err, "base64: invalid wrap size: 'x'\n");
    let (_, err) = fail(&["a", "b"], b"");
    assert_eq!(
        err,
        "base64: extra operand 'b'\nTry 'base64 --help' for more information.\n"
    );
    let (_, err) = fail(&["--base64"], b"");
    assert_eq!(
        err,
        "base64: unrecognized option '--base64'\nTry 'base64 --help' for more information.\n"
    );
    let dir = workdir("errors");
    let out = run_in(&dir, &["d"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stderr, b"base64: read error: Is a directory\n");
}

#[test]
fn help_and_version() {
    let help = String::from_utf8(ok(&["--help"], b"")).unwrap();
    assert!(help.starts_with(
        "Usage: base64 [OPTION]... [FILE]\nBase64 encode or decode FILE, or standard input, to standard output.\n"
    ));
    assert!(help.contains("described for the base64 alphabet in RFC 4648."));
    let version = String::from_utf8(ok(&["--version"], b"")).unwrap();
    assert!(version.starts_with("base64 (fast-shell) "));
}
