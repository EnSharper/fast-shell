//! `link` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `link` の出力に合わせている。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_link");

/// テスト用の一時ディレクトリ (テストごとに別の名前)。
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fsh-link-{}-{name}", std::process::id()));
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
    let try_help = "Try 'link --help' for more information.\n";
    let cases: [(&[&str], &str); 9] = [
        (&[], "link: missing operand"),
        (&["--"], "link: missing operand"),
        (&["a"], "link: missing operand after 'a'"),
        (&["a", "b", "c"], "link: extra operand 'c'"),
        (&["a", "--", "b", "c", "d"], "link: extra operand 'c'"),
        (&["-s", "a", "b"], "link: invalid option -- 's'"),
        (&["--foo", "--help"], "link: unrecognized option '--foo'"),
        (
            &["--help=1"],
            "link: option '--help' doesn't allow an argument",
        ),
        (&["--", "--help"], "link: missing operand after '--help'"),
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
        result(run_in(&dir, &["a", "b", "--help"], true)).1,
        format!("link: extra operand '--help'\n{try_help}")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn help_and_version() {
    let dir = temp_dir("help");
    // 最初のオプションだけを解釈する (オペランドの後ろのオプションも解釈する)
    for args in [
        &["--he"][..],
        &["a", "b", "c", "--help"],
        &["--help", "--foo"],
    ] {
        let (out, err, code) = result(run_in(&dir, args, false));
        assert_eq!((err.as_str(), code), ("", 0), "{args:?}");
        assert!(out.starts_with("Usage: link FILE1 FILE2\n  or:  link OPTION\nCall the link function to create a link named FILE2 to an existing FILE1.\n\n"), "{out}");
    }
    assert_eq!(
        result(run_in(&dir, &["--v", "--help"], false)).0,
        format!("link (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn creates_hard_link() {
    let dir = temp_dir("create");
    std::fs::write(dir.join("a"), "data").unwrap();
    assert_eq!(
        result(run_in(&dir, &["a", "b"], false)),
        (String::new(), String::new(), 0)
    );
    assert_eq!(std::fs::read(dir.join("b")).unwrap(), b"data");
    // `--` の後ろの `-x` はオペランド
    assert_eq!(result(run_in(&dir, &["--", "a", "-x"], false)).2, 0);
    std::fs::write(dir.join("a"), "new").unwrap();
    assert_eq!(std::fs::read(dir.join("-x")).unwrap(), b"new");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn link_errors() {
    let dir = temp_dir("errors");
    std::fs::write(dir.join("a"), "").unwrap();
    std::fs::write(dir.join("b"), "").unwrap();
    std::fs::create_dir(dir.join("d")).unwrap();
    let cases: [(&[&str], &str); 5] = [
        (
            &["a", "b"],
            "link: cannot create link 'b' to 'a': File exists",
        ),
        (
            &["missing", "x"],
            "link: cannot create link 'x' to 'missing': No such file or directory",
        ),
        (
            &["d", "x"],
            "link: cannot create link 'x' to 'd': Operation not permitted",
        ),
        (
            &["a", "no/x"],
            "link: cannot create link 'no/x' to 'a': No such file or directory",
        ),
        (
            &["a", "it's"],
            "link: cannot create link \"it's\" to 'a': File exists",
        ),
    ];
    std::fs::write(dir.join("it's"), "").unwrap();
    for (args, msg) in cases {
        assert_eq!(
            result(run_in(&dir, args, false)),
            (String::new(), format!("{msg}\n"), 1),
            "{args:?}"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// シンボリックリンクは辿らず、リンクそのものへのハードリンクを作る (Linux の link と同じ)。
#[cfg(target_os = "linux")]
#[test]
fn does_not_follow_symlink() {
    let dir = temp_dir("symlink");
    std::os::unix::fs::symlink("missing", dir.join("dangling")).unwrap();
    assert_eq!(result(run_in(&dir, &["dangling", "x"], false)).2, 0);
    assert_eq!(
        std::fs::read_link(dir.join("x")).unwrap(),
        Path::new("missing")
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
            "link: write error: No space left on device\n".to_owned(),
            1
        )
    );
}
