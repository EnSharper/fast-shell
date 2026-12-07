//! `hostname` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `hostname` の出力に合わせている。
//! ホスト名を実際に変える経路は使わない (設定はカーネルが必ず拒む長すぎる名前でだけ確かめる)。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_hostname");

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
    let try_help = "Try 'hostname --help' for more information.\n";
    let cases: [(&[&str], &str); 8] = [
        (&["a", "b"], "hostname: extra operand 'b'"),
        (&["a", "b", "c"], "hostname: extra operand 'b'"),
        (&["a", "--", "--help"], "hostname: extra operand '--help'"),
        (&["-x"], "hostname: invalid option -- 'x'"),
        (&["-h"], "hostname: invalid option -- 'h'"),
        (&["a", "-s"], "hostname: invalid option -- 's'"),
        (
            &["--foo", "--help"],
            "hostname: unrecognized option '--foo'",
        ),
        (
            &["--help=1"],
            "hostname: option '--help' doesn't allow an argument",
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
        format!("hostname: extra operand '--help'\n{try_help}")
    );
}

#[test]
fn help_and_version() {
    // 最初のオプションだけを解釈する (オペランドの後ろのオプションも解釈する)
    for args in [
        &["--he"][..],
        &["a", "--help"],
        &["a", "b", "--help", "--foo"],
    ] {
        let (out, err, code) = result(run(args));
        assert_eq!((err.as_str(), code), ("", 0), "{args:?}");
        assert!(
            out.starts_with(
                "Usage: hostname [NAME]\n  or:  hostname OPTION\nPrint or set the hostname of the current system.\n\n"
            ),
            "{out}"
        );
    }
    assert_eq!(
        result(run(&["--v", "--help"])).0,
        format!("hostname (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    for args in [&["--help"][..], &[]] {
        let full = std::fs::File::create("/dev/full").unwrap();
        let out = Command::new(BIN).args(args).stdout(full).output().unwrap();
        assert_eq!(
            result(out),
            (
                String::new(),
                "hostname: write error: No space left on device\n".into(),
                1
            ),
            "{args:?}"
        );
    }
}

/// 1 行のホスト名を出力する。
#[test]
fn print_hostname() {
    let (out, err, code) = result(run(&[]));
    assert_eq!((err.as_str(), code), ("", 0));
    let name = out.strip_suffix('\n').unwrap();
    assert!(!name.is_empty() && !name.contains('\n'), "{out:?}");
    // `--` だけなら表示
    assert_eq!(result(run(&["--"])).0, out);
}

/// 設定に失敗したときのメッセージ。
///
/// Linux のホスト名は 64 バイトまでなので、65 バイト以上の名前はカーネルが必ず拒む
/// (root なら EINVAL、権限が無ければ EPERM)。ホスト名は変わらない。
#[cfg(target_os = "linux")]
#[test]
fn set_hostname_fails() {
    let name = "x".repeat(100);
    let (out, err, code) = result(run(&[&name]));
    assert_eq!((out.as_str(), code), ("", 1));
    let prefix = format!("hostname: cannot set name to '{name}': ");
    let reason = err.strip_prefix(&prefix).unwrap_or_else(|| panic!("{err}"));
    assert!(
        ["Invalid argument\n", "Operation not permitted\n"].contains(&reason),
        "{err}"
    );
}

/// Windows では設定せず、GNU (gnulib) と同じく `Operation not supported` で失敗する。
#[cfg(windows)]
#[test]
fn set_hostname_unsupported() {
    assert_eq!(
        result(run(&["x"])),
        (
            String::new(),
            "hostname: cannot set name to 'x': Operation not supported\n".into(),
            1
        )
    );
}
