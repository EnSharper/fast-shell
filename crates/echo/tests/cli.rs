//! `echo` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `echo` の出力に合わせている。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_echo");

fn run_env(args: &[&str], posixly_correct: bool) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args).env("LC_ALL", "C");
    if posixly_correct {
        cmd.env("POSIXLY_CORRECT", "1");
    } else {
        cmd.env_remove("POSIXLY_CORRECT");
    }
    cmd.output().unwrap()
}

fn ok_env(args: &[&str], posixly_correct: bool) -> Vec<u8> {
    let out = run_env(args, posixly_correct);
    assert_eq!(out.status.code(), Some(0), "{args:?}");
    assert!(out.stderr.is_empty(), "{args:?}");
    out.stdout
}

fn ok(args: &[&str]) -> Vec<u8> {
    ok_env(args, false)
}

#[test]
fn plain_strings() {
    assert_eq!(ok(&[]), b"\n");
    assert_eq!(ok(&["hello", "world"]), b"hello world\n");
    assert_eq!(ok(&["a  b", "", "c"]), b"a  b  c\n");
    // 既定ではエスケープを解釈しない
    assert_eq!(ok(&["a\\tb"]), b"a\\tb\n");
    assert_eq!(ok(&["é", "日本"]), "é 日本\n".as_bytes());
}

#[test]
fn options() {
    assert_eq!(ok(&["-n", "a"]), b"a");
    assert_eq!(ok(&["-n"]), b"");
    assert_eq!(ok(&["-e", "a\\tb"]), b"a\tb\n");
    assert_eq!(ok(&["-eE", "a\\tb"]), b"a\\tb\n");
    assert_eq!(ok(&["-E", "-e", "-n", "a\\nb"]), b"a\nb");
    assert_eq!(ok(&["-nnee", "x"]), b"x");
    // e・E・n 以外を含む引数や `-`・`--` は文字列。以降はすべて文字列
    assert_eq!(ok(&["-nx", "-n"]), b"-nx -n\n");
    assert_eq!(ok(&["-", "a"]), b"- a\n");
    assert_eq!(ok(&["--", "-n"]), b"-- -n\n");
    assert_eq!(ok(&["a", "-n"]), b"a -n\n");
    // --help / --version は引数が 1 つのときだけ。省略形は文字列
    assert_eq!(ok(&["--help", "x"]), b"--help x\n");
    assert_eq!(ok(&["-n", "--version"]), b"--version");
    assert_eq!(ok(&["--he"]), b"--he\n");
}

#[test]
fn escapes() {
    assert_eq!(
        ok(&["-e", "\\a\\b\\e\\f\\n\\r\\t\\v\\\\"]),
        b"\x07\x08\x1b\x0c\n\r\t\x0b\\\n"
    );
    // 認識できないエスケープと末尾の `\` はそのまま
    assert_eq!(ok(&["-e", "\\q\\", "\\"]), b"\\q\\ \\\n");
    assert_eq!(ok(&["-e", "\\x41\\x4g\\xZ\\x"]), b"A\x04g\\xZ\\x\n");
    assert_eq!(ok(&["-e", "\\0101\\01010\\0\\08"]), b"AA0\x00\x008\n");
    assert_eq!(ok(&["-e", "\\101\\1010\\18\\777"]), b"AA0\x018\xff\n");
    // \c 以降は (改行も) 出力しない
    assert_eq!(ok(&["-e", "a\\cb", "c"]), b"a");
    assert_eq!(ok(&["-e", "a", "\\c"]), b"a ");
}

#[test]
fn posixly_correct() {
    // 最初の引数がちょうど -n のときだけオプションを解釈し、エスケープは常に解釈する
    assert_eq!(ok_env(&["a\\tb"], true), b"a\tb\n");
    assert_eq!(ok_env(&["-e", "x"], true), b"-e x\n");
    assert_eq!(ok_env(&["-n", "-E", "a\\tb"], true), b"a\tb");
    assert_eq!(ok_env(&["-nE", "x"], true), b"-nE x\n");
    assert_eq!(ok_env(&["--help"], true), b"--help\n");
    assert_eq!(ok_env(&["--version"], true), b"--version\n");
}

#[test]
fn help_and_version() {
    let help = fsh_testutil::assert_help(
        BIN,
        &["--help"],
        "Usage: echo [SHORT-OPTION]... [STRING]...\n",
    );
    assert!(
        help.contains("  \\0NNN   byte with octal value NNN (1 to 3 digits)\n"),
        "{help}"
    );
    fsh_testutil::assert_version(BIN, &["--version"], "echo");
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    fsh_testutil::assert_write_error(BIN, &["x"], "echo");
}

#[cfg(unix)]
#[test]
fn closed_stdout_is_write_error() {
    let out = Command::new("sh")
        .args(["-c", "\"$0\" x >&-", BIN])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let ebadf = fsh_common::io_error_message(&std::io::Error::from_raw_os_error(libc::EBADF));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        format!("echo: write error: {ebadf}\n")
    );
}

#[test]
fn closed_pipe_exits_quietly() {
    use std::io::Read;
    use std::process::Stdio;
    // パイプの容量を超える出力の途中で読み手が閉じても、シグナルで終了せず終了コード 0。
    // Linux のパイプの容量は 64 KiB なので約 200 KB 出力する。Windows はコマンドライン全体が
    // 32,767 文字までだが、匿名パイプの既定の容量が小さいため約 20 KB で足りる
    let count = if cfg!(windows) { 20 } else { 200 };
    let args: Vec<String> = (0..count)
        .map(|i| format!("{}{i}", "x".repeat(1000)))
        .collect();
    let mut child = Command::new(BIN)
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = [0; 1];
    child.stdout.take().unwrap().read_exact(&mut first).unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
}

#[test]
fn many_arguments() {
    let args: Vec<String> = (0..5000).map(|i| i.to_string()).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    assert_eq!(ok(&args), (args.join(" ") + "\n").as_bytes());
}

/// UTF-8 として正しくない引数も、そのままのバイト列で出力する。
#[cfg(unix)]
#[test]
fn invalid_utf8_argument() {
    use std::os::unix::ffi::OsStrExt;
    let arg = std::ffi::OsStr::from_bytes(b"a\xffb");
    let out = Command::new(BIN).arg(arg).arg("").output().unwrap();
    assert_eq!(out.stdout, b"a\xffb \n");
}
