//! `groups` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `groups` の出力に合わせている。グループの一覧の表示は id と
//! 共通 (id の結合テストでも確かめる) なので、groups に固有の解釈と表示を確かめる。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_groups");

const TRY_HELP: &str = "Try 'groups --help' for more information.\n";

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

#[test]
fn usage_errors() {
    let cases: [(&[&str], &str); 4] = [
        (&["-x"], "invalid option -- 'x'"),
        (&["-n"], "invalid option -- 'n'"),
        (&["--foo", "--help"], "unrecognized option '--foo'"),
        (&["--help=1"], "option '--help' doesn't allow an argument"),
    ];
    for (args, msg) in cases {
        assert_eq!(
            result(run(args)),
            (String::new(), format!("groups: {msg}\n{TRY_HELP}"), 1),
            "{args:?}"
        );
    }
}

#[test]
fn help_and_version() {
    let (out, err, code) = result(run(&["root", "--he"]));
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(
        out.starts_with("Usage: groups [OPTION]... [USERNAME]...\n"),
        "{out}"
    );
    assert_eq!(
        result(run(&["--v", "--help"])).0,
        format!("groups (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn no_such_user() {
    assert_eq!(
        result(run(&["fsh-no-such-user", ""])),
        (
            String::new(),
            "groups: 'fsh-no-such-user': no such user\ngroups: '': no such user\n".into(),
            1
        )
    );
    // 数字はユーザー名として引く (id と違い UID として扱わない)
    assert_eq!(result(run(&["--", "-1"])).1, "groups: '-1': no such user\n");
    // POSIXLY_CORRECT なら最初のオペランド以降はユーザー名
    assert_eq!(
        result(run_env(&["fsh-no-such-user", "--help"], true)).1,
        "groups: 'fsh-no-such-user': no such user\ngroups: '--help': no such user\n"
    );
}

/// `USER : グループ...` の形式。root のグループの先頭はログイングループ。
#[cfg(unix)]
#[test]
fn named_user() {
    let (out, err, code) = result(run(&["root", "fsh-no-such-user", "root"]));
    assert_eq!(
        (err.as_str(), code),
        ("groups: 'fsh-no-such-user': no such user\n", 1)
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2, "{out:?}");
    assert_eq!(lines[0], lines[1]);
    assert!(lines[0].starts_with("root : "), "{out:?}");
}

/// システムの `groups`・`id -Gn` (GNU coreutils) と同じ出力になる。
#[cfg(target_os = "linux")]
#[test]
fn same_as_system_groups() {
    let gnu = |prog: &str, args: &[&str]| {
        Command::new(prog)
            .args(args)
            .env("LC_ALL", "C")
            .env_remove("POSIXLY_CORRECT")
            .output()
            .ok()
    };
    let is_gnu = gnu("groups", &["--version"])
        .is_some_and(|o| String::from_utf8_lossy(&o.stdout).contains("GNU coreutils"));
    if !is_gnu {
        return;
    }
    for args in [&[][..], &["root"], &["root", "root"]] {
        let want = gnu("groups", args).unwrap();
        let got = run(args);
        assert_eq!(
            (got.stdout, got.status.code()),
            (want.stdout, want.status.code()),
            "{args:?}"
        );
    }
    // 引数なしは id -Gn と同じ
    let id = gnu("id", &["-Gn"]).unwrap();
    assert_eq!(run(&[]).stdout, id.stdout);
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let full = std::fs::File::create("/dev/full").unwrap();
    let out = Command::new(BIN).stdout(full).output().unwrap();
    assert_eq!(
        result(out),
        (
            String::new(),
            "groups: write error: No space left on device\n".into(),
            1
        )
    );
}

#[cfg(windows)]
#[test]
fn current_process() {
    let (out, err, code) = result(run(&[]));
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.ends_with('\n') && out.len() > 1, "{out:?}");
}
