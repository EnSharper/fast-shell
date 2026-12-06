//! `md5sum` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `md5sum` の出力に合わせている。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_md5sum");
const TAG: &str = "MD5";
/// `hello\n` のダイジェスト。
const HELLO: &str = "b1946ac92492d2347c6235b4d2611184";
/// `x` のダイジェスト。
const X: &str = "9dd4e461268c8034f5c8564e155c67a6";

/// 存在しないファイルを開いたときのエラーの文面 (OS によって異なる)。
fn enoent() -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2))
}

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。
fn workdir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("md5sum-{name}"));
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
        format!("md5sum: {msg}\nTry 'md5sum --help' for more information.\n"),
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
            format!("md5sum: nosuch: {}\n", enoent()),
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
                "md5sum: 'standard input': 2: improperly formatted MD5 checksum line\n\
             md5sum: nosuch: {}\n\
             md5sum: WARNING: 1 line is improperly formatted\n\
             md5sum: WARNING: 1 listed file could not be read\n\
             md5sum: WARNING: 1 computed checksum did NOT match\n",
                enoent()
            ),
            1
        )
    );
    assert_eq!(
        run(&dir, &["-c", "--status"], list.as_bytes()),
        (String::new(), format!("md5sum: nosuch: {}\n", enoent()), 1)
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
            "md5sum: WARNING: 1 line is improperly formatted\n".into(),
            1
        )
    );
    assert_eq!(
        run(&dir, &["-c"], b"x\n"),
        (
            String::new(),
            "md5sum: 'standard input': no properly formatted checksum lines found\n".into(),
            1
        )
    );
    // BSD 逆順形式 (区切りの空白が 1 つ)
    assert_eq!(
        run(&dir, &["-c"], format!("{HELLO} h\n").as_bytes()),
        ok("h: OK\n".into())
    );
    // 長さ付きのタグ・Base64 は cksum と違って受け付けず、短すぎる行も受け付けない
    let b64 = "sZRqySSS0jR8YjW00mERhA==";
    for line in [
        format!("MD5-128 (h) = {HELLO}\n"),
        format!("MD5 (h) = {b64}\n"),
        format!("{b64}  h\n"),
        format!("{} h\n", &HELLO[..31]),
    ] {
        assert_eq!(
            run(&dir, &["-c"], line.as_bytes()),
            (
                String::new(),
                "md5sum: 'standard input': no properly formatted checksum lines found\n".into(),
                1
            ),
            "{line:?}"
        );
    }
}

#[test]
fn help_and_version() {
    let dir = workdir("help");
    let (out, _, code) = run(&dir, &["--help"], b"");
    assert_eq!(code, 0);
    assert!(out.starts_with(
        "Usage: md5sum [OPTION]... [FILE]...\nPrint or check MD5 (128-bit) checksums.\n"
    ));
    let (out, _, code) = run(&dir, &["--vers"], b"");
    assert_eq!(code, 0);
    assert!(out.starts_with("md5sum (fast-shell) "));
}
