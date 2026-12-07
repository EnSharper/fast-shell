//! `readlink` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `readlink` の出力に合わせている。

use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_readlink");

/// (標準出力, 標準エラー, 終了コード)
type Res = (String, String, i32);

fn run_in(cwd: &Path, args: &[&str]) -> Res {
    let out = Command::new(BIN)
        .args(args)
        .current_dir(cwd)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT")
        .output()
        .unwrap();
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

/// テストごとの作業ディレクトリ (シンボリックリンクを含まない絶対パス)。`d/g`・`f` を作る。
fn work_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("readlink-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("d")).unwrap();
    std::fs::write(dir.join("f"), "").unwrap();
    std::fs::write(dir.join("d/g"), "").unwrap();
    std::fs::canonicalize(dir).unwrap()
}

#[test]
fn usage_errors() {
    let dir = work_dir("usage");
    let try_help = "Try 'readlink --help' for more information.\n";
    let err = |args: &[&str]| {
        let (out, err, code) = run_in(&dir, args);
        assert_eq!((out.as_str(), code), ("", 1), "{args:?}");
        err
    };
    assert_eq!(err(&[]), format!("readlink: missing operand\n{try_help}"));
    assert_eq!(
        err(&["-n"]),
        format!("readlink: missing operand\n{try_help}")
    );
    assert_eq!(
        err(&["--canon", "f"]),
        format!(
            "readlink: option '--canon' is ambiguous; possibilities: '--canonicalize' \
             '--canonicalize-existing' '--canonicalize-missing'\n{try_help}"
        )
    );
    assert_eq!(
        err(&["-x", "f"]),
        format!("readlink: invalid option -- 'x'\n{try_help}")
    );
    let (out, _, code) = run_in(&dir, &["--help"]);
    assert!(out.starts_with("Usage: readlink [OPTION]... FILE...\n"));
    assert_eq!(code, 0);
    let (out, _, code) = run_in(&dir, &["--version"]);
    assert!(out.starts_with("readlink (fast-shell) "));
    assert_eq!(code, 0);
}

#[test]
fn not_a_symlink() {
    let dir = work_dir("plain");
    // 既定ではエラーメッセージを表示しない
    assert_eq!(
        run_in(&dir, &["f", "x", ""]),
        (String::new(), String::new(), 1)
    );
    let (_, err, code) = run_in(&dir, &["-v", "x", "f"]);
    assert_eq!(code, 1);
    assert!(err.starts_with("readlink: x: "), "{err}");
    assert_eq!(err.lines().count(), 2, "{err}");
    let (_, err, _) = run_in(&dir, &["-vq", "f"]);
    assert_eq!(err, "");
}

#[cfg(unix)]
#[test]
fn symlinks() {
    use std::os::unix::fs::symlink;
    let dir = work_dir("symlinks");
    symlink("d", dir.join("l_d")).unwrap();
    symlink("nowhere/x", dir.join("dangling")).unwrap();
    symlink("loop2", dir.join("loop1")).unwrap();
    symlink("loop1", dir.join("loop2")).unwrap();
    let t = |s: &str| s.replace('T', dir.to_str().unwrap());
    let run = |args: &[&str]| run_in(&dir, args);
    let ok = |s: &str| (t(s), String::new(), 0);

    assert_eq!(run(&["l_d", "dangling"]), ok("d\nnowhere/x\n"));
    assert_eq!(
        run(&["-v", "f"]),
        (String::new(), "readlink: f: Invalid argument\n".into(), 1)
    );
    assert_eq!(run(&["-n", "l_d"]), ok("d"));
    assert_eq!(run(&["-z", "l_d"]), ok("d\0"));
    assert_eq!(
        run(&["-n", "l_d", "dangling"]),
        (
            "d\nnowhere/x\n".into(),
            "readlink: ignoring --no-newline with multiple arguments\n".into(),
            0
        )
    );
    // 正規化
    assert_eq!(
        run(&["-f", "l_d/g", "l_d/..", "x", "."]),
        ok("T/d/g\nT\nT/x\nT\n")
    );
    assert_eq!(
        run(&["-f", "dangling", "loop1"]),
        (String::new(), String::new(), 1)
    );
    assert_eq!(
        run(&["-fv", "dangling", "loop1"]),
        (
            String::new(),
            "readlink: dangling: No such file or directory\n\
             readlink: loop1: Too many levels of symbolic links\n"
                .into(),
            1
        )
    );
    assert_eq!(
        run(&["-ev", "x", "f"]),
        (
            t("T/f\n"),
            "readlink: x: No such file or directory\n".into(),
            1
        )
    );
    assert_eq!(
        run(&["-m", "dangling", "loop1/y"]),
        ok("T/nowhere/x\nT/loop1/y\n")
    );
    assert_eq!(run(&["-fn", "l_d"]), ok("T/d"));
    // 最後に指定したものが有効
    assert_eq!(run(&["-mf", "dangling"]).2, 1);
}

/// `/` を足すと PATH_MAX に届く存在しない名前は、GNU と同じく `File name too long` で失敗する。
#[cfg(target_os = "linux")]
#[test]
fn dir_check_at_path_max() {
    let dir = work_dir("pathmax");
    let mut p = dir.to_str().unwrap().to_owned();
    while 4095 - p.len() - 1 > 255 {
        p.push('/');
        p.push_str(&"x".repeat(200));
    }
    std::fs::create_dir_all(&p).unwrap();
    let q = format!("{p}/{}", "q".repeat(4095 - p.len() - 1));
    assert_eq!(
        run_in(&dir, &["-f", &format!("{q}/")]),
        (String::new(), String::new(), 1)
    );
    let (out, err, code) = run_in(&dir, &["-fv", &format!("{q}/")]);
    assert_eq!((out.as_str(), code), ("", 1));
    assert!(err.ends_with(": File name too long\n"), "{err}");
}
