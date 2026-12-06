//! `b2sum` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `b2sum` の出力に合わせている。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_b2sum");
const TAG: &str = "BLAKE2b";
/// `hello\n` のダイジェスト。
const HELLO: &str = "f60ce482e5cc1229f39d71313171a8d9f4ca3a87d066bf4b205effb528192a75f14f3271e2c1a90e1de53f275b4d4793eef2f5e31ea90d2ce29d2e481c36435f";
/// `x` のダイジェスト。
const X: &str = "0909377ad35110cafb2909e185672b7f2728d1f5094f8ad68d6fac6274bf1f499485a80ea364c04ed006d29459ea3cb7c600280e2f83e032529906f88ae30d0a";

/// 存在しないファイルを開いたときのエラーの文面 (OS によって異なる)。
fn enoent() -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2))
}

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。
fn workdir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("b2sum-{name}"));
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
        format!("b2sum: {msg}\nTry 'b2sum --help' for more information.\n"),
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
            format!("b2sum: nosuch: {}\n", enoent()),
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
                "b2sum: 'standard input': 2: improperly formatted BLAKE2b checksum line\n\
             b2sum: nosuch: {}\n\
             b2sum: WARNING: 1 line is improperly formatted\n\
             b2sum: WARNING: 1 listed file could not be read\n\
             b2sum: WARNING: 1 computed checksum did NOT match\n",
                enoent()
            ),
            1
        )
    );
    assert_eq!(
        run(&dir, &["-c", "--status"], list.as_bytes()),
        (String::new(), format!("b2sum: nosuch: {}\n", enoent()), 1)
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
            "b2sum: WARNING: 1 line is improperly formatted\n".into(),
            1
        )
    );
    assert_eq!(
        run(&dir, &["-c"], b"x\n"),
        (
            String::new(),
            "b2sum: 'standard input': no properly formatted checksum lines found\n".into(),
            1
        )
    );
    // BSD 逆順形式 (区切りの空白が 1 つ)
    assert_eq!(
        run(&dir, &["-c"], format!("{HELLO} h\n").as_bytes()),
        ok("h: OK\n".into())
    );
    // Base64・短すぎる行は受け付けない
    let b64 =
        "9gzkguXMEinznXExMXGo2fTKOofQZr9LIF7/tSgZKnXxTzJx4sGpDh3lPydbTUeT7vL14x6pDSzinS5IHDZDXw==";
    for line in [
        format!("BLAKE2b (h) = {b64}\n"),
        format!("{b64}  h\n"),
        "ab\n".to_owned(),
    ] {
        assert_eq!(
            run(&dir, &["-c"], line.as_bytes()),
            (
                String::new(),
                "b2sum: 'standard input': no properly formatted checksum lines found\n".into(),
                1
            ),
            "{line:?}"
        );
    }
    // 長さ付きのタグは受け付ける
    assert_eq!(
        run(
            &dir,
            &["-c"],
            b"BLAKE2b-8 (h) = 27\nBLAKE2b-16 (h) = 9265\n"
        ),
        ok("h: OK\nh: OK\n".into())
    );
}

#[test]
fn help_and_version() {
    let dir = workdir("help");
    let (out, _, code) = run(&dir, &["--help"], b"");
    assert_eq!(code, 0);
    assert!(out.starts_with(
        "Usage: b2sum [OPTION]... [FILE]...\nPrint or check BLAKE2b (512-bit) checksums.\n"
    ));
    let (out, _, code) = run(&dir, &["--vers"], b"");
    assert_eq!(code, 0);
    assert!(out.starts_with("b2sum (fast-shell) "));
}

#[test]
fn length() {
    let dir = workdir("length");
    assert_eq!(
        run(&dir, &["-l", "64", "h"], b""),
        ok("4ad30d407a645613  h\n".into())
    );
    assert_eq!(
        run(&dir, &["--tag", "--length=64", "h"], b""),
        ok("BLAKE2b-64 (h) = 4ad30d407a645613\n".into())
    );
    assert_eq!(
        run(&dir, &["-l", "0", "h"], b""),
        ok(format!("{HELLO}  h\n"))
    );
    assert_eq!(
        run(&dir, &["-l", "1024", "h"], b""),
        (
            String::new(),
            "b2sum: invalid length: '1024'\nb2sum: maximum digest length for 'BLAKE2b' is 512 bits\n"
                .into(),
            1
        )
    );
    assert_eq!(
        run(&dir, &["-l", "12", "h"], b""),
        (
            String::new(),
            "b2sum: invalid length: '12'\nb2sum: length is not a multiple of 8\n".into(),
            1
        )
    );
    // 検証では行ごとに長さを決める
    let list = format!("BLAKE2b-64 (h) = 4ad30d407a645613\n4ad30d407a645613  h\n{HELLO}  h\n");
    assert_eq!(
        run(&dir, &["-c"], list.as_bytes()),
        ok("h: OK\nh: OK\nh: OK\n".into())
    );
}
