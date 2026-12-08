//! `basename` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `basename` の出力に合わせている。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_basename");

fn run_env(args: &[&str], locale: &str) -> Output {
    Command::new(BIN)
        .args(args)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", locale)
        .output()
        .unwrap()
}

/// (標準出力, 標準エラー, 終了コード)
fn run(args: &[&str]) -> (String, String, i32) {
    let out = run_env(args, "C");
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

fn usage_error(args: &[&str]) -> String {
    let (out, err, code) = run(args);
    assert_eq!((out.as_str(), code), ("", 1), "{args:?}");
    err
}

#[test]
fn single_name() {
    assert_eq!(ok(&["/usr/bin/sort"]), "sort\n");
    assert_eq!(ok(&["a/b/"]), "b\n");
    assert_eq!(ok(&["a//b//"]), "b\n");
    assert_eq!(ok(&["/"]), "/\n");
    assert_eq!(ok(&["//"]), "/\n");
    assert_eq!(ok(&["///"]), "/\n");
    assert_eq!(ok(&[""]), "\n");
    assert_eq!(ok(&["./"]), ".\n");
    assert_eq!(ok(&["--", "-a"]), "-a\n");
    // Windows では gnulib と同じく `\` も区切りとし、ドライブ名を飛ばす。Unix では `\` は区切りではない
    let want = if cfg!(windows) { "y\n" } else { "c:\\x\\y\n" };
    assert_eq!(ok(&["c:\\x\\y"]), want);
}

#[test]
fn obsolete_suffix() {
    assert_eq!(ok(&["include/stdio.h", ".h"]), "stdio\n");
    assert_eq!(ok(&["a/b.h/", ".h"]), "b\n");
    // 名前全体と同じ接尾辞は取り除かない
    assert_eq!(ok(&["a/.h", ".h"]), ".h\n");
    assert_eq!(ok(&["abc", ""]), "abc\n");
    // 根には接尾辞を適用しない
    assert_eq!(ok(&["//", "/"]), "/\n");
    // 最初の NAME より後ろはオプションとみなさない
    assert_eq!(ok(&["a-z", "-z"]), "a\n");
}

#[test]
fn multiple_names() {
    assert_eq!(ok(&["-a", "any/str1", "any/str2"]), "str1\nstr2\n");
    assert_eq!(ok(&["-s", ".h", "include/stdio.h"]), "stdio\n");
    assert_eq!(
        ok(&["-s", ".c", "a.c", "b.c", "c.h", ".c"]),
        "a\nb\nc.h\n.c\n"
    );
    assert_eq!(ok(&["--suffix=.c", "-s.h", "a.c", "b.h"]), "a.c\nb\n");
    assert_eq!(ok(&["--mul", "a/b", "--help"]), "b\n--help\n");
    assert_eq!(ok(&["-za", "a/b", "c"]), "b\0c\0");
    assert_eq!(ok(&["--zero", "a"]), "a\0");
}

#[test]
fn usage_errors() {
    assert_eq!(
        usage_error(&[]),
        "basename: missing operand\nTry 'basename --help' for more information.\n"
    );
    assert_eq!(
        usage_error(&["-a"]),
        "basename: missing operand\nTry 'basename --help' for more information.\n"
    );
    assert_eq!(
        usage_error(&["a", "b", "c"]),
        "basename: extra operand 'c'\nTry 'basename --help' for more information.\n"
    );
    assert_eq!(
        usage_error(&["a", "b", "it's"]),
        "basename: extra operand 'it\\'s'\nTry 'basename --help' for more information.\n"
    );
    assert_eq!(
        usage_error(&["-s"]),
        "basename: option requires an argument -- 's'\n\
         Try 'basename --help' for more information.\n"
    );
    assert_eq!(
        usage_error(&["--foo", "a"]),
        "basename: unrecognized option '--foo'\nTry 'basename --help' for more information.\n"
    );
    let out = run_env(&["a", "b", "c"], "C.UTF-8");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "basename: extra operand \u{2018}c\u{2019}\nTry 'basename --help' for more information.\n"
    );
}

#[test]
fn help_and_version() {
    let help = ok(&["-a", "--he", "x"]);
    assert!(help.starts_with("Usage: basename NAME [SUFFIX]\n"));
    assert_eq!(
        ok(&["--version"]),
        format!("basename (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[cfg(unix)]
#[test]
fn non_utf8_names() {
    use std::os::unix::ffi::OsStrExt;
    let out = Command::new(BIN)
        .arg(std::ffi::OsStr::from_bytes(b"\xff/\xfe.c"))
        .arg(".c")
        .output()
        .unwrap();
    assert_eq!(out.stdout, b"\xfe\n");
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let full = std::fs::File::create("/dev/full").unwrap();
    let out = Command::new(BIN).arg("a").stdout(full).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "basename: write error: No space left on device\n"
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
        .map(|i| format!("{}{i}", "x".repeat(1000)))
        .collect();
    let mut child = Command::new(BIN)
        .args(["-a"])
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
