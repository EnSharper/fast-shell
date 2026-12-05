//! `printenv` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `printenv` の出力に合わせている。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_printenv");

/// 決まった環境変数だけを持つ環境で実行する。
fn run(args: &[&str]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .env_clear()
        .env("LC_ALL", "C")
        .env("FSH_A", "1")
        .env("FSH_B", "x=y")
        .env("FSH_EMPTY", "");
    // Windows では SystemRoot が無いとプロセスの起動に失敗することがある
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root);
    }
    cmd.output().unwrap()
}

/// (標準出力, 標準エラー, 終了コード)
fn result(args: &[&str]) -> (String, String, i32) {
    let out = run(args);
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

#[test]
fn named_variables() {
    assert_eq!(result(&["FSH_A"]), ("1\n".into(), String::new(), 0));
    assert_eq!(
        result(&["FSH_B", "FSH_A", "FSH_EMPTY"]),
        ("x=y\n1\n\n".into(), String::new(), 0)
    );
    assert_eq!(result(&["-0", "FSH_A", "FSH_B"]).0, "1\0x=y\0");
    assert_eq!(result(&["--null", "FSH_A"]).0, "1\0");
    // 同じ名前を繰り返せばその分出力する
    assert_eq!(result(&["FSH_A", "FSH_A"]).0, "1\n1\n");
}

#[test]
fn missing_variables() {
    // 見つからない変数があれば (他を出力しても) 終了コード 1。メッセージは出さない
    assert_eq!(
        result(&["FSH_NOPE", "FSH_A"]),
        ("1\n".into(), String::new(), 1)
    );
    assert_eq!(result(&["FSH_NOPE"]), (String::new(), String::new(), 1));
    assert_eq!(result(&[""]), (String::new(), String::new(), 1));
    // `=` を含む名前は何も出力せず、見つからない扱い
    assert_eq!(result(&["FSH_A=1"]), (String::new(), String::new(), 1));
    assert_eq!(result(&["FSH_B=x"]), (String::new(), String::new(), 1));
    // 前方一致では見つからない
    assert_eq!(result(&["FSH_"]).2, 1);
}

#[test]
fn all_variables() {
    let (out, err, code) = result(&[]);
    assert_eq!((err.as_str(), code), ("", 0));
    for line in ["FSH_A=1", "FSH_B=x=y", "FSH_EMPTY="] {
        assert!(out.lines().any(|l| l == line), "{line}: {out}");
    }
    let (out, _, _) = result(&["-0"]);
    assert!(out.contains("\0FSH_A=1\0") || out.starts_with("FSH_A=1\0"));
    assert!(!out.contains('\n'));
}

#[test]
fn operands_stop_option_parsing() {
    // 最初の VARIABLE より後ろはオプションとみなさない ("+iu:0")
    assert_eq!(result(&["FSH_A", "-0"]), ("1\n".into(), String::new(), 1));
    assert_eq!(
        result(&["--", "-0", "FSH_A"]),
        ("1\n".into(), String::new(), 1)
    );
}

#[test]
fn usage_errors() {
    let try_help = "Try 'printenv --help' for more information.\n";
    // -i と -u NAME は受け付けるが、使い方のエラー (メッセージは Try の行だけ)
    for args in [
        &["-i"][..],
        &["-u", "FSH_A"],
        &["-0i", "FSH_A"],
        &["-i", "--help"],
    ] {
        assert_eq!(
            result(args),
            (String::new(), try_help.into(), 2),
            "{args:?}"
        );
    }
    assert_eq!(
        result(&["-u"]),
        (
            String::new(),
            format!("printenv: option requires an argument -- 'u'\n{try_help}"),
            2
        )
    );
    assert_eq!(
        result(&["-x"]),
        (
            String::new(),
            format!("printenv: invalid option -- 'x'\n{try_help}"),
            2
        )
    );
    assert_eq!(
        result(&["--null=1"]),
        (
            String::new(),
            format!("printenv: option '--null' doesn't allow an argument\n{try_help}"),
            2
        )
    );
}

#[test]
fn help_and_version() {
    let (out, err, code) = result(&["-0", "--he"]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.starts_with("Usage: printenv [OPTION]... [VARIABLE]...\n"));
    assert_eq!(
        result(&["--vers"]).0,
        format!("printenv (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[cfg(target_os = "linux")]
#[test]
fn write_error_exits_with_2() {
    let full = std::fs::File::create("/dev/full").unwrap();
    let out = Command::new(BIN).arg("PATH").stdout(full).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "printenv: write error: No space left on device\n"
    );
}
