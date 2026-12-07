//! `logname` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `logname` の出力に合わせている。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_logname");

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
    let try_help = "Try 'logname --help' for more information.\n";
    let cases: [(&[&str], &str); 6] = [
        (&["a"], "logname: extra operand 'a'"),
        (&["--", "--help"], "logname: extra operand '--help'"),
        (&["-x"], "logname: invalid option -- 'x'"),
        (&["-h"], "logname: invalid option -- 'h'"),
        (&["--foo", "--help"], "logname: unrecognized option '--foo'"),
        (
            &["--help=1"],
            "logname: option '--help' doesn't allow an argument",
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
        format!("logname: extra operand 'a'\n{try_help}")
    );
}

#[test]
fn help_and_version() {
    // 最初のオプションだけを解釈する (オペランドの後ろのオプションも解釈する)
    for args in [&["--he"][..], &["a", "--help"], &["--help", "--foo"]] {
        let (out, err, code) = result(run(args));
        assert_eq!((err.as_str(), code), ("", 0), "{args:?}");
        assert!(
            out.starts_with("Usage: logname [OPTION]\nPrint the user's login name.\n\n"),
            "{out}"
        );
    }
    assert_eq!(
        result(run(&["--v", "--help"])).0,
        format!("logname (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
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
            "logname: write error: No space left on device\n".into(),
            1
        )
    );
}

/// ログイン名が無ければ `no login name` で終了コード 1。
#[test]
fn login_name() {
    let (out, err, code) = result(run(&[]));
    match code {
        0 => assert!(
            err.is_empty() && out.len() > 1 && out.ends_with('\n'),
            "{out:?}"
        ),
        _ => assert_eq!(
            (out.as_str(), err.as_str(), code),
            ("", "logname: no login name\n", 1)
        ),
    }
}

/// `/proc/self/loginuid` が設定されていれば、その利用者の名前を出力する
/// (書き込みには CAP_AUDIT_CONTROL が要るので、書けない環境では確かめない)。
#[cfg(target_os = "linux")]
#[test]
fn login_uid() {
    let out = Command::new("sh")
        .args([
            "-c",
            "echo 0 >/proc/self/loginuid 2>/dev/null || exit 77; exec \"$0\"",
            BIN,
        ])
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    if out.status.code() != Some(77) {
        assert_eq!(result(out), ("root\n".into(), String::new(), 0));
    }
}
