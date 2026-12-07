//! `unlink` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `unlink` の出力に合わせている。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_unlink");

/// テスト用の一時ディレクトリ (テストごとに別の名前)。
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fsh-unlink-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_in(dir: &Path, args: &[&str], posixly_correct: bool) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args).current_dir(dir).env("LC_ALL", "C");
    if posixly_correct {
        cmd.env("POSIXLY_CORRECT", "1");
    } else {
        cmd.env_remove("POSIXLY_CORRECT");
    }
    cmd.output().unwrap()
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
    let dir = temp_dir("usage");
    let try_help = "Try 'unlink --help' for more information.\n";
    let cases: [(&[&str], &str); 7] = [
        (&[], "unlink: missing operand"),
        (&["--"], "unlink: missing operand"),
        (&["a", "b", "c"], "unlink: extra operand 'b'"),
        (&["-f", "a"], "unlink: invalid option -- 'f'"),
        (&["--foo", "--help"], "unlink: unrecognized option '--foo'"),
        (
            &["--version=1"],
            "unlink: option '--version' doesn't allow an argument",
        ),
        (&["--", "a", "--help"], "unlink: extra operand '--help'"),
    ];
    for (args, msg) in cases {
        assert_eq!(
            result(run_in(&dir, args, false)),
            (String::new(), format!("{msg}\n{try_help}"), 1),
            "{args:?}"
        );
    }
    // POSIXLY_CORRECT なら最初のオペランドで解析を止める
    assert_eq!(
        result(run_in(&dir, &["a", "--"], true)).1,
        format!("unlink: extra operand '--'\n{try_help}")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn help_and_version() {
    let dir = temp_dir("help");
    for args in [&["--he"][..], &["a", "b", "--help"], &["--help", "--foo"]] {
        let (out, err, code) = result(run_in(&dir, args, false));
        assert_eq!((err.as_str(), code), ("", 0), "{args:?}");
        assert!(out.starts_with("Usage: unlink FILE\n  or:  unlink OPTION\nCall the unlink function to remove the specified FILE.\n\n"), "{out}");
    }
    assert_eq!(
        result(run_in(&dir, &["--v", "--help"], false)).0,
        format!("unlink (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn removes_file() {
    let dir = temp_dir("remove");
    std::fs::write(dir.join("a"), "").unwrap();
    std::fs::write(dir.join("-x"), "").unwrap();
    assert_eq!(
        result(run_in(&dir, &["a"], false)),
        (String::new(), String::new(), 0)
    );
    assert!(!dir.join("a").exists());
    assert_eq!(result(run_in(&dir, &["--", "-x"], false)).2, 0);
    assert!(!dir.join("-x").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn unlink_errors() {
    let dir = temp_dir("errors");
    std::fs::write(dir.join("a"), "").unwrap();
    std::fs::create_dir(dir.join("d")).unwrap();
    let cases: [(&[&str], &str); 4] = [
        (
            &["missing"],
            "unlink: cannot unlink 'missing': No such file or directory",
        ),
        (&["d"], "unlink: cannot unlink 'd': Is a directory"),
        (&["a/"], "unlink: cannot unlink 'a/': Not a directory"),
        (
            &["sp ace"],
            "unlink: cannot unlink 'sp ace': No such file or directory",
        ),
    ];
    for (args, msg) in cases {
        assert_eq!(
            result(run_in(&dir, args, false)),
            (String::new(), format!("{msg}\n"), 1),
            "{args:?}"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// シンボリックリンクは辿らず、リンクそのものを削除する。
#[cfg(unix)]
#[test]
fn removes_symlink_itself() {
    let dir = temp_dir("symlink");
    std::fs::write(dir.join("a"), "").unwrap();
    std::os::unix::fs::symlink("a", dir.join("sl")).unwrap();
    assert_eq!(result(run_in(&dir, &["sl"], false)).2, 0);
    assert!(dir.join("a").exists());
    assert!(std::fs::symlink_metadata(dir.join("sl")).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let full = std::fs::File::create("/dev/full").unwrap();
    let out = Command::new(BIN)
        .arg("--version")
        .env("LC_ALL", "C")
        .stdout(full)
        .output()
        .unwrap();
    assert_eq!(
        result(out),
        (
            String::new(),
            "unlink: write error: No space left on device\n".to_owned(),
            1
        )
    );
}
