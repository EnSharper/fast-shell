//! `mkfifo` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `mkfifo` の出力に合わせている。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_mkfifo");

/// テスト用の一時ディレクトリ (テストごとに別の名前)。
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fsh-mkfifo-{}-{name}", std::process::id()));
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
    let try_help = "Try 'mkfifo --help' for more information.\n";
    let cases: [(&[&str], &str); 6] = [
        (&[], "mkfifo: missing operand"),
        (&["-m", "644"], "mkfifo: missing operand"),
        (&["-m", "foo"], "mkfifo: missing operand"),
        (&["f", "-m"], "mkfifo: option requires an argument -- 'm'"),
        (&["-x"], "mkfifo: invalid option -- 'x'"),
        (
            &["--context=x", "--foo"],
            "mkfifo: warning: ignoring --context; it requires an SELinux/SMACK-enabled kernel\nmkfifo: unrecognized option '--foo'",
        ),
    ];
    for (args, msg) in cases {
        assert_eq!(
            result(run_in(&dir, args, false)),
            (String::new(), format!("{msg}\n{try_help}"), 1),
            "{args:?}"
        );
    }
    for (args, msg) in [
        (&["-m", "foo", "f"][..], "mkfifo: invalid mode\n"),
        (&["-m", "u=644", "f"], "mkfifo: invalid mode\n"),
        (
            &["-m", "1777", "f"],
            "mkfifo: mode must specify only file permission bits\n",
        ),
        (
            &["-m", "u+s", "f"],
            "mkfifo: mode must specify only file permission bits\n",
        ),
    ] {
        assert_eq!(
            result(run_in(&dir, args, false)),
            (String::new(), msg.to_owned(), 1),
            "{args:?}"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn help_and_version() {
    let dir = temp_dir("help");
    for args in [&["--he"][..], &["-m", "x", "--help"], &["--help", "--foo"]] {
        let (out, err, code) = result(run_in(&dir, args, false));
        assert_eq!((err.as_str(), code), ("", 0), "{args:?}");
        assert!(
            out.starts_with(
                "Usage: mkfifo [OPTION]... NAME...\nCreate named pipes (FIFOs) with the given NAMEs.\n\n"
            ),
            "{out}"
        );
    }
    assert_eq!(
        result(run_in(&dir, &["--v", "--help"], false)).0,
        format!("mkfifo (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
fn mode_of(path: &Path) -> (bool, u32) {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    let meta = std::fs::symlink_metadata(path).unwrap();
    (
        meta.file_type().is_fifo(),
        meta.permissions().mode() & 0o7777,
    )
}

#[cfg(unix)]
#[test]
fn creates_fifos() {
    let dir = temp_dir("create");
    // umask は親 (cargo test) から継承するため、明示的なモードだけを確かめる
    let ok = (String::new(), String::new(), 0);
    assert_eq!(result(run_in(&dir, &["-m", "600", "f1", "f2"], false)), ok);
    assert_eq!(mode_of(&dir.join("f1")), (true, 0o600));
    assert_eq!(mode_of(&dir.join("f2")), (true, 0o600));
    assert_eq!(result(run_in(&dir, &["--mode=a=rwx", "f3"], false)), ok);
    assert_eq!(mode_of(&dir.join("f3")), (true, 0o777));
    assert_eq!(
        result(run_in(&dir, &["-m", "u=rw,g=r,o=", "f4"], false)),
        ok
    );
    assert_eq!(mode_of(&dir.join("f4")), (true, 0o640));
    // -Z と --context (値なし) は何もしない
    assert_eq!(result(run_in(&dir, &["-Z", "--context", "f5"], false)), ok);
    assert!(mode_of(&dir.join("f5")).0);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `ugoa` を省いた変更 (`=rw`・`+x` 等) には umask が掛かる。
#[cfg(target_os = "linux")]
#[test]
fn umask_applies_without_who() {
    let dir = temp_dir("umask");
    for (umask, mode, name, expected) in [
        ("077", "=rw", "f1", 0o600),
        ("022", "=rw", "f2", 0o644),
        ("027", "a=rw,+x", "f3", 0o776),
        ("027", "=rwx", "f4", 0o750),
        ("077", "u=rw,+r", "f5", 0o666),
        ("000", "=rw", "f6", 0o666),
    ] {
        let out = Command::new("sh")
            .args([
                "-c",
                &format!("umask {umask}; exec \"$0\" -m {mode} {name}"),
                BIN,
            ])
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        assert_eq!(result(out), (String::new(), String::new(), 0), "{mode}");
        assert_eq!(mode_of(&dir.join(name)), (true, expected), "{umask} {mode}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn partial_failure() {
    let dir = temp_dir("partial");
    std::fs::write(dir.join("a"), "").unwrap();
    assert_eq!(
        result(run_in(&dir, &["a", "f", "no/g", "it's"], false)),
        (
            String::new(),
            "mkfifo: cannot create fifo 'a': File exists\nmkfifo: cannot create fifo 'no/g': No such file or directory\n".to_owned(),
            1
        )
    );
    assert!(mode_of(&dir.join("f")).0);
    assert!(mode_of(&dir.join("it's")).0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(windows)]
#[test]
fn unsupported_on_windows() {
    let dir = temp_dir("windows");
    assert_eq!(
        result(run_in(&dir, &["f", "g"], false)),
        (
            String::new(),
            "mkfifo: cannot create fifo 'f': Function not implemented\nmkfifo: cannot create fifo 'g': Function not implemented\n".to_owned(),
            1
        )
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let full = std::fs::File::create("/dev/full").unwrap();
    let out = Command::new(BIN)
        .arg("--help")
        .env("LC_ALL", "C")
        .stdout(full)
        .output()
        .unwrap();
    assert_eq!(
        result(out),
        (
            String::new(),
            "mkfifo: write error: No space left on device\n".to_owned(),
            1
        )
    );
}
