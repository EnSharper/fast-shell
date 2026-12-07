//! `whoami` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `whoami` の出力に合わせている。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_whoami");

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
    let try_help = "Try 'whoami --help' for more information.\n";
    let cases: [(&[&str], &str); 6] = [
        (&["a"], "whoami: extra operand 'a'"),
        (&["--", "--help"], "whoami: extra operand '--help'"),
        (&["-x"], "whoami: invalid option -- 'x'"),
        (&["-h"], "whoami: invalid option -- 'h'"),
        (&["--foo", "--help"], "whoami: unrecognized option '--foo'"),
        (
            &["--help=1"],
            "whoami: option '--help' doesn't allow an argument",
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
        format!("whoami: extra operand 'a'\n{try_help}")
    );
}

#[test]
fn help_and_version() {
    // 最初のオプションだけを解釈する (オペランドの後ろのオプションも解釈する)
    for args in [&["--he"][..], &["a", "--help"], &["--help", "--foo"]] {
        let (out, err, code) = result(run(args));
        assert_eq!((err.as_str(), code), ("", 0), "{args:?}");
        assert!(out.starts_with("Usage: whoami [OPTION]...\nPrint the user name associated with the current effective user ID.\nSame as id -un.\n\n"), "{out}");
    }
    assert_eq!(
        result(run(&["--v", "--help"])).0,
        format!("whoami (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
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
            "whoami: write error: No space left on device\n".into(),
            1
        )
    );
}

/// `id -un` と同じ名前を出力する。
///
/// passwd に無い UID で実行している環境 (`docker run --user 1234` 等) では、
/// `cannot find name for user ID N` で終了コード 1 になることを確かめる。
#[cfg(unix)]
#[test]
fn user_name() {
    let (out, err, code) = result(run(&[]));
    if code == 1 {
        assert!(out.is_empty(), "{out:?}");
        assert!(
            err.starts_with("whoami: cannot find name for user ID "),
            "{err:?}"
        );
        return;
    }
    assert_eq!((err.as_str(), code), ("", 0));
    if let Ok(id) = Command::new("id").arg("-un").output() {
        if id.status.success() {
            assert_eq!(out.as_bytes(), id.stdout);
        }
    }
    assert!(out.len() > 1 && out.ends_with('\n'), "{out:?}");
}

#[cfg(windows)]
#[test]
fn user_name() {
    let (out, err, code) = result(run(&[]));
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.len() > 1 && out.ends_with('\n'), "{out:?}");
}
