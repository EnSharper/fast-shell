//! `rmdir` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `rmdir` の出力に合わせている。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_rmdir");

const TRY_HELP: &str = "Try 'rmdir --help' for more information.\n";

/// テスト用の一時ディレクトリ (テストごとに別の名前)。
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fsh-rmdir-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn mkdirs(dir: &Path, names: &[&str]) {
    for name in names {
        std::fs::create_dir_all(dir.join(name)).unwrap();
    }
}

fn run_env(dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

fn run_in(dir: &Path, args: &[&str]) -> Output {
    run_env(dir, args, &[])
}

/// (標準出力, 標準エラー, 終了コード)
fn result(out: Output) -> (String, String, i32) {
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn ok(stdout: &str) -> (String, String, i32) {
    (stdout.to_owned(), String::new(), 0)
}

/// エラー番号 `code` の OS のエラー文 (本体と同じく `fsh_common::io_error_message` で作る)。
fn os_error(code: i32) -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(code))
}

/// ENOENT (Windows の `ERROR_FILE_NOT_FOUND` も 2)。
fn enoent() -> String {
    os_error(2)
}

/// ENOTEMPTY (Windows は `ERROR_DIR_NOT_EMPTY`)。
fn enotempty() -> String {
    #[cfg(unix)]
    return os_error(libc::ENOTEMPTY);
    #[cfg(windows)]
    return os_error(145);
}

/// ENOTDIR (Windows は `ERROR_DIRECTORY`)。
fn enotdir() -> String {
    #[cfg(unix)]
    return os_error(libc::ENOTDIR);
    #[cfg(windows)]
    return os_error(267);
}

#[test]
fn usage_errors() {
    let dir = temp_dir("usage");
    let cases: [(&[&str], &str); 7] = [
        (&[], "rmdir: missing operand"),
        (&["-p", "-v"], "rmdir: missing operand"),
        (&["-x", "a"], "rmdir: invalid option -- 'x'"),
        (&["--foo", "--help"], "rmdir: unrecognized option '--foo'"),
        (
            &["--verbose=1"],
            "rmdir: option '--verbose' doesn't allow an argument",
        ),
        (
            &["--ve"],
            "rmdir: option '--ve' is ambiguous; possibilities: '--verbose' '--version'",
        ),
        (&["-pvx", "a"], "rmdir: invalid option -- 'x'"),
    ];
    for (args, msg) in cases {
        assert_eq!(
            result(run_in(&dir, args)),
            (String::new(), format!("{msg}\n{TRY_HELP}"), 1),
            "{args:?}"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn help_and_version() {
    let dir = temp_dir("help");
    for args in [&["--help"][..], &["--help", "--foo"], &["x", "--he"]] {
        let (out, err, code) = result(run_in(&dir, args));
        assert_eq!((err.as_str(), code), ("", 0), "{args:?}");
        assert!(
            out.starts_with(
                "Usage: rmdir [OPTION]... DIRECTORY...\nRemove the DIRECTORY(ies), if they are empty.\n\n"
            ),
            "{out}"
        );
    }
    assert_eq!(
        result(run_in(&dir, &["--vers", "--help"])),
        ok(&format!(
            "rmdir (fast-shell) {}\n",
            env!("CARGO_PKG_VERSION")
        ))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn removes_empty_directories() {
    let dir = temp_dir("basic");
    mkdirs(&dir, &["e", "ne/x", "a/b"]);
    std::fs::write(dir.join("f"), "").unwrap();
    assert_eq!(result(run_in(&dir, &["e"])), ok(""));
    assert!(!dir.join("e").exists());
    // 失敗しても残りのオペランドは処理する
    assert_eq!(
        result(run_in(&dir, &["ne", "nonexist", "f", "a/b", "f/"])),
        (
            String::new(),
            format!(
                "rmdir: failed to remove 'ne': {}\n\
                 rmdir: failed to remove 'nonexist': {}\n\
                 rmdir: failed to remove 'f': {}\n\
                 rmdir: failed to remove 'f/': {}\n",
                enotempty(),
                enoent(),
                enotdir(),
                enotdir()
            ),
            1
        )
    );
    assert!(!dir.join("a/b").exists());
    assert!(dir.join("a").exists());
    // `.` は Unix の rmdir(2) では EINVAL (Windows では別の理由で失敗する)
    #[cfg(unix)]
    assert_eq!(
        result(run_in(&dir, &["."])),
        (
            String::new(),
            format!("rmdir: failed to remove '.': {}\n", os_error(libc::EINVAL)),
            1
        )
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn parents_and_verbose() {
    let dir = temp_dir("parents");
    mkdirs(&dir, &["a/b/c", "p/q/r", "x/y"]);
    std::fs::write(dir.join("p/q/file"), "").unwrap();
    assert_eq!(
        result(run_in(&dir, &["-pv", "a//b/c//"])),
        ok("rmdir: removing directory, 'a//b/c//'\n\
            rmdir: removing directory, 'a//b'\n\
            rmdir: removing directory, 'a'\n")
    );
    assert!(!dir.join("a").exists());
    // 親が空でなければそこで止まる
    assert_eq!(
        result(run_in(&dir, &["--parents", "p/q/r"])),
        (
            String::new(),
            format!("rmdir: failed to remove directory 'p/q': {}\n", enotempty()),
            1
        )
    );
    assert!(dir.join("p/q").exists());
    // --ignore-fail-on-non-empty なら黙って止める
    std::fs::create_dir(dir.join("p/q/r")).unwrap();
    assert_eq!(
        result(run_in(&dir, &["-p", "--ignore-fail-on-non-empty", "p/q/r"])),
        ok("")
    );
    assert!(dir.join("p/q").exists() && !dir.join("p/q/r").exists());
    // 標準出力とエラーの順序 (エラーの前に -v の出力を書き出す)
    #[cfg(unix)]
    verbose_order(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `-v` の出力とエラーメッセージを同じパイプに出したときの順序。
#[cfg(unix)]
fn verbose_order(dir: &Path) {
    let out = Command::new("sh")
        .arg("-c")
        .arg(format!("'{BIN}' -v p x/y 2>&1"))
        .current_dir(dir)
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!(
            "rmdir: removing directory, 'p'\n\
             rmdir: failed to remove 'p': {}\n\
             rmdir: removing directory, 'x/y'\n",
            enotempty()
        )
    );
}

#[test]
fn ignore_fail_on_non_empty() {
    let dir = temp_dir("ignore");
    mkdirs(&dir, &["ne/x"]);
    assert_eq!(
        result(run_in(&dir, &["--ign", "ne", "nonexist"])),
        (
            String::new(),
            format!("rmdir: failed to remove 'nonexist': {}\n", enoent()),
            1
        )
    );
    assert_eq!(result(run_in(&dir, &["--ign", "ne"])), ok(""));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn posixly_correct_and_quoting() {
    let dir = temp_dir("posix");
    mkdirs(&dir, &["e", "sp ace", "é"]);
    assert_eq!(
        result(run_env(&dir, &["e", "-v"], &[("POSIXLY_CORRECT", "1")])),
        (
            String::new(),
            format!("rmdir: failed to remove '-v': {}\n", enoent()),
            1
        )
    );
    assert!(!dir.join("e").exists());
    assert_eq!(
        result(run_in(&dir, &["-v", "sp ace", "é"])),
        ok("rmdir: removing directory, 'sp ace'\nrmdir: removing directory, ''$'\\303\\251'\n")
    );
    mkdirs(&dir, &["é"]);
    assert_eq!(
        result(run_env(&dir, &["-v", "é"], &[("LC_ALL", "C.UTF-8")])),
        ok("rmdir: removing directory, 'é'\n")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn symlinks() {
    let dir = temp_dir("symlink");
    mkdirs(&dir, &["e"]);
    std::fs::write(dir.join("f"), "").unwrap();
    std::os::unix::fs::symlink("e", dir.join("le")).unwrap();
    std::os::unix::fs::symlink("f", dir.join("lf")).unwrap();
    std::os::unix::fs::symlink("nothing", dir.join("broken")).unwrap();
    let (_, err, code) = result(run_in(&dir, &["le/", "le", "lf/", "broken/"]));
    assert_eq!(code, 1);
    let mut expected = String::new();
    // Linux の rmdir(2) は末尾の / が付いたシンボリックリンクを辿らない
    if cfg!(target_os = "linux") {
        expected.push_str("rmdir: failed to remove 'le/': Symbolic link not followed\n");
    }
    expected.push_str(&format!("rmdir: failed to remove 'le': {}\n", enotdir()));
    expected.push_str(&format!("rmdir: failed to remove 'lf/': {}\n", enotdir()));
    if cfg!(target_os = "linux") {
        expected.push_str("rmdir: failed to remove 'broken/': Symbolic link not followed\n");
        assert_eq!(err, expected);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn write_errors() {
    let dir = temp_dir("write");
    mkdirs(&dir, &["e1", "e2", "ne/x"]);
    let sh = |script: &str| {
        let out = Command::new("sh")
            .arg("-c")
            .arg(script)
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .env("R", BIN)
            .output()
            .unwrap();
        (
            String::from_utf8(out.stdout).unwrap(),
            out.status.code().unwrap(),
        )
    };
    assert_eq!(
        sh("\"$R\" -v e1 2>&1 >/dev/full; echo $?"),
        (
            "rmdir: write error: No space left on device\n1\n".to_owned(),
            0
        )
    );
    // 途中の書き出しだけが失敗した場合は原因を付けない
    assert_eq!(
        sh("\"$R\" -v ne 2>&1 >/dev/full; echo $?"),
        (
            format!(
                "rmdir: failed to remove 'ne': {}\nrmdir: write error\n1\n",
                enotempty()
            ),
            0
        )
    );
    assert_eq!(
        sh("\"$R\" -v e2 2>&1 >&-; echo $?"),
        ("rmdir: write error: Bad file descriptor\n1\n".to_owned(), 0)
    );
    // -v が無ければ標準出力を使わない
    std::fs::create_dir(dir.join("e2")).unwrap();
    assert_eq!(sh("\"$R\" e2 >&-; echo $?"), ("0\n".to_owned(), 0));
    std::fs::remove_dir_all(&dir).unwrap();
}
