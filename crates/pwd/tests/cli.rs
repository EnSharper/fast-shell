//! `pwd` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `pwd` の出力に合わせている。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_pwd");

/// `cwd` で、`$PWD` を `pwd_env` にして実行する。
fn run_in(cwd: &Path, args: &[&str], pwd_env: Option<&Path>, posixly_correct: bool) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args).current_dir(cwd).env("LC_ALL", "C");
    match pwd_env {
        Some(p) => cmd.env("PWD", p),
        None => cmd.env_remove("PWD"),
    };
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

/// テストごとの作業ディレクトリ (シンボリックリンクを含まない絶対パス)。
fn work_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("pwd-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("real/sub")).unwrap();
    std::fs::canonicalize(dir).unwrap()
}

#[cfg(unix)]
#[test]
fn physical_and_logical() {
    let dir = work_dir("logical");
    std::os::unix::fs::symlink("real/sub", dir.join("link")).unwrap();
    let link = dir.join("link");
    let real = format!("{}\n", dir.join("real/sub").display());
    let logical = format!("{}\n", link.display());

    // 既定は -P (シンボリックリンクを解決したパス)
    assert_eq!(result(run_in(&link, &[], Some(&link), false)).0, real);
    assert_eq!(result(run_in(&link, &["-P"], Some(&link), false)).0, real);
    assert_eq!(
        result(run_in(&link, &["-L"], Some(&link), false)).0,
        logical
    );
    assert_eq!(
        result(run_in(&link, &["--log"], Some(&link), false)).0,
        logical
    );
    assert_eq!(result(run_in(&link, &["-LP"], Some(&link), false)).0, real);
    assert_eq!(
        result(run_in(&link, &["-PL"], Some(&link), false)).0,
        logical
    );
    // POSIXLY_CORRECT なら既定は -L
    assert_eq!(result(run_in(&link, &[], Some(&link), true)).0, logical);
    assert_eq!(result(run_in(&link, &["-P"], Some(&link), true)).0, real);

    // $PWD が使えなければ -P と同じ
    let bad: [PathBuf; 6] = [
        dir.join("link/."),
        dir.join("./link"),
        dir.join("real/../link"),
        dir.join("real"),
        PathBuf::from("link"),
        PathBuf::from("/nonexistent"),
    ];
    for pwd in &bad {
        assert_eq!(
            result(run_in(&link, &["-L"], Some(pwd), false)).0,
            real,
            "{pwd:?}"
        );
    }
    assert_eq!(result(run_in(&link, &["-L"], None, false)).0, real);
    // 末尾の `/` や `//` は (`.` と同じディレクトリなら) そのまま使う
    let slash = PathBuf::from(format!("{}/", link.display()));
    assert_eq!(
        result(run_in(&link, &["-L"], Some(&slash), false)).0,
        format!("{}/\n", link.display())
    );
}

#[cfg(unix)]
#[test]
fn ignoring_operands() {
    let dir = work_dir("operands");
    let expected = format!("{}\n", dir.display());
    assert_eq!(
        result(run_in(&dir, &["x", "y"], None, false)),
        (
            expected.clone(),
            "pwd: ignoring non-option arguments\n".into(),
            0
        )
    );
    // POSIXLY_CORRECT でなければ、オペランドの後ろのオプションも解釈する
    assert_eq!(
        result(run_in(&dir, &["x", "--help"], None, false))
            .0
            .lines()
            .next(),
        Some("Usage: pwd [OPTION]...")
    );
    assert_eq!(
        result(run_in(&dir, &["x", "--help"], None, true)).0,
        expected
    );
    assert_eq!(
        result(run_in(&dir, &["--", "-L"], None, false)).1,
        "pwd: ignoring non-option arguments\n"
    );
}

/// `getcwd` が失敗する場合は `..` をたどる (削除されたディレクトリでは見つからない)。
#[cfg(target_os = "linux")]
#[test]
fn deleted_directory() {
    let dir = work_dir("deleted");
    let gone = dir.join("gone");
    std::fs::create_dir(&gone).unwrap();
    let out = Command::new("sh")
        .args(["-c", "cd \"$1\" && rmdir \"$1\" && exec \"$0\"", BIN])
        .arg(&gone)
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    assert_eq!(
        result(out),
        (
            String::new(),
            "pwd: couldn't find directory entry in '..' with matching i-node\n".into(),
            1
        )
    );
}

#[test]
fn current_directory() {
    let dir = work_dir("current");
    let (out, err, code) = result(run_in(&dir, &[], None, false));
    assert_eq!((err.as_str(), code), ("", 0));
    #[cfg(unix)]
    assert_eq!(out, format!("{}\n", dir.display()));
    #[cfg(not(unix))]
    assert!(out.ends_with('\n') && out.len() > 1, "{out}");
}

#[test]
fn usage_errors() {
    let dir = work_dir("usage");
    let try_help = "Try 'pwd --help' for more information.\n";
    assert_eq!(
        result(run_in(&dir, &["-x"], None, false)),
        (
            String::new(),
            format!("pwd: invalid option -- 'x'\n{try_help}"),
            1
        )
    );
    assert_eq!(
        result(run_in(&dir, &["--logical=1"], None, false)),
        (
            String::new(),
            format!("pwd: option '--logical' doesn't allow an argument\n{try_help}"),
            1
        )
    );
}

#[test]
fn help_and_version() {
    let dir = work_dir("help");
    let (out, err, code) = result(run_in(&dir, &["--he"], None, false));
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.starts_with("Usage: pwd [OPTION]...\n"));
    assert!(out.contains("If no option is specified, -P is assumed.\n"));
    assert_eq!(
        result(run_in(&dir, &["--vers"], None, false)).0,
        format!("pwd (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let full = std::fs::File::create("/dev/full").unwrap();
    let out = Command::new(BIN).stdout(full).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "pwd: write error: No space left on device\n"
    );
}
