//! `hostid` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `hostid` の出力に合わせている。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_hostid");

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
    let try_help = "Try 'hostid --help' for more information.\n";
    let cases: [(&[&str], &str); 6] = [
        (&["a"], "hostid: extra operand 'a'"),
        (&["--", "--help"], "hostid: extra operand '--help'"),
        (&["-x"], "hostid: invalid option -- 'x'"),
        (&["-h"], "hostid: invalid option -- 'h'"),
        (&["--foo", "--help"], "hostid: unrecognized option '--foo'"),
        (
            &["--help=1"],
            "hostid: option '--help' doesn't allow an argument",
        ),
    ];
    for (args, msg) in cases {
        assert_eq!(
            result(run(args)),
            (String::new(), format!("{msg}\n{try_help}"), 1),
            "{args:?}"
        );
    }
    // POSIXLY_CORRECT なら最初のオペランドで解析を止める
    assert_eq!(
        result(run_env(&["a", "--help"], true)).1,
        format!("hostid: extra operand 'a'\n{try_help}")
    );
}

#[test]
fn help_and_version() {
    // 最初のオプションだけを解釈する (オペランドの後ろのオプションも解釈する)
    for args in [&["--he"][..], &["a", "--help"], &["--help", "--foo"]] {
        let (out, err, code) = result(run(args));
        assert_eq!((err.as_str(), code), ("", 0), "{args:?}");
        assert!(out.starts_with("Usage: hostid [OPTION]\nPrint the numeric identifier (in hexadecimal) for the current host.\n\n"), "{out}");
    }
    assert_eq!(
        result(run(&["--v", "--help"])).0,
        format!("hostid (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let full = std::fs::File::create("/dev/full").unwrap();
    let out = Command::new(BIN)
        .arg("--help")
        .stdout(full)
        .output()
        .unwrap();
    assert_eq!(
        result(out),
        (
            String::new(),
            "hostid: write error: No space left on device\n".into(),
            1
        )
    );
}

/// 8 桁の 16 進数を出力する。
#[test]
fn host_id() {
    let (out, err, code) = result(run(&[]));
    assert_eq!((err.as_str(), code), ("", 0));
    assert_eq!(out.len(), 9, "{out:?}");
    assert!(
        out[..8]
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "{out:?}"
    );
    assert!(out.ends_with('\n'));
}
