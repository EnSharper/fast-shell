//! `sha512sum` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `sha512sum` の出力に合わせている。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_sha512sum");
const TAG: &str = "SHA512";
/// `hello\n` のダイジェスト。
const HELLO: &str = "e7c22b994c59d9cf2b48e549b1e24666636045930d3da7c1acb299d1c3b7f931f94aae41edda2c2b207a36e10f8bcb8d45223e54878f5b316e7ce3b6bc019629";
/// `x` のダイジェスト。
const X: &str = "a4abd4448c49562d828115d13a1fccea927f52b4d5459297f8b43e42da89238bc13626e43dcb38ddb082488927ec904fb42057443983e88585179d50551afe62";

/// 存在しないファイルを開いたときのエラーの文面 (OS によって異なる)。
fn enoent() -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2))
}

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。
fn workdir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("sha512sum-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("h"), b"hello\n").unwrap();
    std::fs::write(dir.join("x"), b"x").unwrap();
    dir
}

fn run_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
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

/// (標準出力, 標準エラー出力, 終了コード)
fn run(dir: &Path, args: &[&str], stdin: &[u8]) -> (String, String, i32) {
    let out = run_in(dir, args, stdin);
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn ok(stdout: String) -> (String, String, i32) {
    (stdout, String::new(), 0)
}

fn usage_error(msg: &str) -> (String, String, i32) {
    (
        String::new(),
        format!("sha512sum: {msg}\nTry 'sha512sum --help' for more information.\n"),
        1,
    )
}

#[test]
fn stdin_and_files() {
    let dir = workdir("files");
    assert_eq!(run(&dir, &[], b"hello\n"), ok(format!("{HELLO}  -\n")));
    assert_eq!(
        run(&dir, &["h", "-", "x"], b"x"),
        ok(format!("{HELLO}  h\n{X}  -\n{X}  x\n"))
    );
    assert_eq!(run(&dir, &["-b", "h"], b""), ok(format!("{HELLO} *h\n")));
    assert_eq!(run(&dir, &["-t", "h"], b""), ok(format!("{HELLO}  h\n")));
    assert_eq!(
        run(&dir, &["--tag", "h"], b""),
        ok(format!("{TAG} (h) = {HELLO}\n"))
    );
    assert_eq!(
        run(&dir, &["-z", "h", "--tag", "x"], b""),
        ok(format!("{TAG} (h) = {HELLO}\0{TAG} (x) = {X}\0"))
    );
}

#[cfg(unix)] // Windows では `\` がパスの区切りになる
#[test]
fn file_name_escaping() {
    let dir = workdir("escape");
    std::fs::write(dir.join("a\\b"), b"x").unwrap();
    assert_eq!(run(&dir, &["a\\b"], b""), ok(format!("\\{X}  a\\\\b\n")));
    assert_eq!(
        run(&dir, &["--tag", "a\\b"], b""),
        ok(format!("\\{TAG} (a\\\\b) = {X}\n"))
    );
    // -z ではエスケープしない
    assert_eq!(run(&dir, &["-z", "a\\b"], b""), ok(format!("{X}  a\\b\0")));
    // 一覧からエスケープを戻して検証する
    let list = run_in(&dir, &["a\\b", "--tag", "x"], b"").stdout;
    std::fs::write(dir.join("list"), list).unwrap();
    assert_eq!(
        run(&dir, &["-c", "list"], b""),
        ok("\\a\\\\b: OK\nx: OK\n".into())
    );
}

#[test]
fn errors() {
    let dir = workdir("errors");
    assert_eq!(
        run(&dir, &["nosuch", "h"], b""),
        (
            format!("{HELLO}  h\n"),
            format!("sha512sum: nosuch: {}\n", enoent()),
            1
        )
    );
    assert_eq!(
        run(&dir, &["-a", "md5"], b""),
        usage_error("invalid option -- 'a'")
    );
    assert_eq!(
        run(&dir, &["--untagged"], b""),
        usage_error("unrecognized option '--untagged'")
    );
    assert_eq!(
        run(&dir, &["--tag", "-t"], b""),
        usage_error("--tag does not support --text mode")
    );
    assert_eq!(
        run(&dir, &["-c", "--tag"], b""),
        usage_error("the --tag option is meaningless when verifying checksums")
    );
    assert_eq!(
        run(&dir, &["-c", "-b"], b""),
        usage_error("the --binary and --text options are meaningless when verifying checksums")
    );
    assert_eq!(
        run(&dir, &["-c", "-z"], b""),
        usage_error("the --zero option is not supported when verifying checksums")
    );
    assert_eq!(
        run(&dir, &["--status"], b""),
        usage_error("the --status option is meaningful only when verifying checksums")
    );
}

#[test]
fn check() {
    let dir = workdir("check");
    let list = format!("{HELLO}  h\n{TAG} (x) = {X}\n");
    assert_eq!(
        run(&dir, &["-c"], list.as_bytes()),
        ok("h: OK\nx: OK\n".into())
    );
    // 大文字の 16 進数・CRLF・コメント・空行
    let list = format!("# c\n\n{}  h\r\n", HELLO.to_uppercase());
    assert_eq!(
        run(&dir, &["-c", "--quiet"], list.as_bytes()),
        ok(String::new())
    );
    let bad = "0".repeat(HELLO.len());
    let list = format!("{bad}  h\ngarbage\n{HELLO}  nosuch\n");
    assert_eq!(
        run(&dir, &["-c", "-w", "-"], list.as_bytes()),
        (
            "h: FAILED\nnosuch: FAILED open or read\n".into(),
            format!(
                "sha512sum: 'standard input': 2: improperly formatted SHA512 checksum line\n\
             sha512sum: nosuch: {}\n\
             sha512sum: WARNING: 1 line is improperly formatted\n\
             sha512sum: WARNING: 1 listed file could not be read\n\
             sha512sum: WARNING: 1 computed checksum did NOT match\n",
                enoent()
            ),
            1
        )
    );
    assert_eq!(
        run(&dir, &["-c", "--status"], list.as_bytes()),
        (
            String::new(),
            format!("sha512sum: nosuch: {}\n", enoent()),
            1
        )
    );
    let list = format!("{HELLO}  h\n{HELLO}  nosuch\n");
    assert_eq!(
        run(&dir, &["-c", "--ignore-missing"], list.as_bytes()),
        ok("h: OK\n".into())
    );
    assert_eq!(
        run(
            &dir,
            &["-c", "--strict"],
            format!("{HELLO}  h\nx\n").as_bytes()
        ),
        (
            "h: OK\n".into(),
            "sha512sum: WARNING: 1 line is improperly formatted\n".into(),
            1
        )
    );
    assert_eq!(
        run(&dir, &["-c"], b"x\n"),
        (
            String::new(),
            "sha512sum: 'standard input': no properly formatted checksum lines found\n".into(),
            1
        )
    );
    // BSD 逆順形式 (区切りの空白が 1 つ)
    assert_eq!(
        run(&dir, &["-c"], format!("{HELLO} h\n").as_bytes()),
        ok("h: OK\n".into())
    );
}

#[test]
fn help_and_version() {
    let dir = workdir("help");
    let (out, _, code) = run(&dir, &["--help"], b"");
    assert_eq!(code, 0);
    assert!(out.starts_with(
        "Usage: sha512sum [OPTION]... [FILE]...\nPrint or check SHA512 (512-bit) checksums.\n"
    ));
    let (out, _, code) = run(&dir, &["--vers"], b"");
    assert_eq!(code, 0);
    assert!(out.starts_with("sha512sum (fast-shell) "));
}
