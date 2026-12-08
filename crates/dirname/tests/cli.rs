//! `dirname` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `dirname` の出力に合わせている。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_dirname");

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

/// (標準出力, 標準エラー, 終了コード)
fn run(args: &[&str]) -> (String, String, i32) {
    let out = run_env(args, false);
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn ok(args: &[&str]) -> String {
    let (out, err, code) = run(args);
    assert_eq!((err.as_str(), code), ("", 0), "{args:?}");
    out
}

#[test]
fn dir_names() {
    assert_eq!(ok(&["/usr/bin/"]), "/usr\n");
    assert_eq!(ok(&["dir1/str", "dir2/str"]), "dir1\ndir2\n");
    assert_eq!(ok(&["stdio.h"]), ".\n");
    assert_eq!(
        ok(&["", "/", "//", "///", "a/", "//a", "a//b//c//", "a/."]),
        ".\n/\n/\n/\n.\n/\na//b\na\n"
    );
    // Windows では gnulib と同じく `\` も区切りとし、ドライブ名を残す。Unix では `\` は区切りではない
    let want = if cfg!(windows) { "c:\\x\n" } else { ".\n" };
    assert_eq!(ok(&["c:\\x\\y"]), want);
}

#[test]
fn options() {
    assert_eq!(ok(&["-z", "a/b", "c/d"]), "a\0c\0");
    assert_eq!(ok(&["a/b", "--zero"]), "a\0");
    assert_eq!(ok(&["--", "-z/x"]), "-z\n");
    // POSIXLY_CORRECT では最初の NAME 以降はすべて NAME
    let out = run_env(&["a/b", "-z"], true);
    assert_eq!(out.stdout, b"a\n.\n");
}

#[test]
fn usage_errors() {
    assert_eq!(
        run(&[]),
        (
            String::new(),
            "dirname: missing operand\nTry 'dirname --help' for more information.\n".to_owned(),
            1
        )
    );
    assert_eq!(
        run(&["-x", "a"]).1,
        "dirname: invalid option -- 'x'\nTry 'dirname --help' for more information.\n"
    );
    assert_eq!(
        run(&["--zero=1", "a"]).1,
        "dirname: option '--zero' doesn't allow an argument\n\
         Try 'dirname --help' for more information.\n"
    );
}

#[test]
fn help_and_version() {
    let help = ok(&["a", "--he"]);
    assert!(help.starts_with("Usage: dirname [OPTION] NAME...\n"));
    assert_eq!(
        ok(&["--version"]),
        format!("dirname (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[cfg(unix)]
#[test]
fn non_utf8_names() {
    use std::os::unix::ffi::OsStrExt;
    let out = Command::new(BIN)
        .arg(std::ffi::OsStr::from_bytes(b"\xff\n/\xfe"))
        .output()
        .unwrap();
    assert_eq!(out.stdout, b"\xff\n\n");
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let full = std::fs::File::create("/dev/full").unwrap();
    let out = Command::new(BIN).arg("a").stdout(full).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "dirname: write error: No space left on device\n"
    );
}

#[cfg(unix)]
#[test]
fn closed_pipe_exits_quietly() {
    use std::io::Read;
    use std::process::Stdio;
    // パイプの容量を超える出力の途中で読み手が閉じても、シグナルで終了せず終了コード 0
    // macOS の ARG_MAX (1 MiB) に収まるよう、引数は少なく長くする (出力は約 200 KB)
    let names: Vec<String> = (0..200)
        .map(|i| format!("{0}/{0}{i}", "x".repeat(1000)))
        .collect();
    let mut child = Command::new(BIN)
        .args(&names)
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
