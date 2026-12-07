//! `users` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `users` の出力に合わせている。utmp のファイルは who の
//! 結合テストと同じものをテストの中で作る (Linux だけ)。

#[path = "../../who/tests/common/mod.rs"]
mod common;

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_users");

const TRY_HELP: &str = "Try 'users --help' for more information.\n";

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

fn run(args: &[&str]) -> Output {
    run_env(args, false)
}

/// (標準出力, 標準エラー, 終了コード)
fn result(out: Output) -> (String, String, i32) {
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn fail(msg: &str) -> (String, String, i32) {
    (String::new(), format!("users: {msg}\n{TRY_HELP}"), 1)
}

#[test]
fn usage_errors() {
    assert_eq!(result(run(&["-x"])), fail("invalid option -- 'x'"));
    assert_eq!(
        result(run(&["--foo", "--help"])),
        fail("unrecognized option '--foo'")
    );
    assert_eq!(result(run(&["a", "b", "c"])), fail("extra operand 'b'"));
    assert_eq!(
        result(run(&["--", "a", "--help"])),
        fail("extra operand '--help'")
    );
    // POSIXLY_CORRECT なら最初のオペランドで解析を止める
    assert_eq!(
        result(run_env(&["a", "--help"], true)),
        fail("extra operand '--help'")
    );
}

#[test]
fn help_and_version() {
    // 最初に現れたオプションで決まる (GNU の parse_gnu_standard_options_only)
    let (out, err, code) = result(run(&["a", "--help", "--foo"]));
    assert!(out.starts_with("Usage: users [OPTION]... [FILE]\n"));
    assert_eq!((err.as_str(), code), ("", 0));
    let (out, _, code) = result(run(&["--v"]));
    assert!(out.starts_with("users (fast-shell) "));
    assert_eq!(code, 0);
}

// macOS の utmpxname は `x` で終わらない名前を受け付けず、既定の utmpx を読む (gnulib と同じ)
#[cfg(not(target_vendor = "apple"))]
#[test]
fn unreadable_file_is_empty() {
    let dir = env!("CARGO_MANIFEST_DIR");
    assert_eq!(result(run(&[dir])), (String::new(), String::new(), 0));
}

#[cfg(target_os = "linux")]
#[test]
fn sorted_names() {
    use common::{sample, temp_file, utmp_bytes, Rec, T0};

    let f = temp_file("users-sample", &utmp_bytes(&sample()));
    assert_eq!(
        result(run(&[f.to_str().unwrap()])),
        ("alice amy bob\n".into(), String::new(), 0)
    );
    std::fs::remove_file(f).unwrap();

    let names: [&[u8]; 6] = [b"zed", b"amy", b"Bob", b"amy", b"\xc3\xa9mile", b"b"];
    let recs: Vec<Rec<'_>> = names
        .iter()
        .map(|&user| Rec {
            ut_type: 7,
            pid: 1,
            line: b"pts/0",
            id: b"0",
            user,
            host: b"",
            sec: T0,
            term: 0,
            exit: 0,
        })
        .collect();
    let f = temp_file("users-sort", &utmp_bytes(&recs));
    // strcmp の順 (バイト順)
    assert_eq!(
        result(run(&[f.to_str().unwrap()])),
        ("Bob amy amy b zed \u{e9}mile\n".into(), String::new(), 0)
    );
    std::fs::remove_file(f).unwrap();
}
