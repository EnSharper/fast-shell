//! `mktemp` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `mktemp` の出力に合わせている。名前の乱数の部分は
//! 62 文字 (`a-z A-Z 0-9`) のいずれかであることだけを確かめる。

use fsh_testutil::workdir;
use std::path::Path;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_mktemp");

/// (標準出力, 標準エラー, 終了コード)
fn run_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (String, String, i32) {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("TMPDIR", "T")
        .env("LC_ALL", "C");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

/// 成功して出力した名前 (改行を除く)。
fn ok_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> String {
    let (out, err, code) = run_env(dir, args, env);
    assert_eq!((err.as_str(), code), ("", 0), "{args:?}");
    out.strip_suffix('\n').unwrap().to_owned()
}

fn ok(dir: &Path, args: &[&str]) -> String {
    ok_env(dir, args, &[])
}

/// 失敗して標準エラーに出したメッセージ。
fn fails_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> String {
    let (out, err, code) = run_env(dir, args, env);
    assert_eq!((out.as_str(), code), ("", 1), "{args:?}");
    err
}

fn fails(dir: &Path, args: &[&str]) -> String {
    fails_env(dir, args, &[])
}

/// `name` が `pattern` の `X` の位置を 62 文字のいずれかに置き換えた形か。
fn matches(name: &str, pattern: &str) -> bool {
    name.len() == pattern.len()
        && name.bytes().zip(pattern.bytes()).all(|(n, p)| {
            if p == b'X' {
                n.is_ascii_alphanumeric()
            } else {
                n == p
            }
        })
}

#[track_caller]
fn assert_matches(name: &str, pattern: &str) {
    assert!(matches(name, pattern), "{name:?} !~ {pattern:?}");
}

/// 権限 (Unix のみ)。
#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

const TRY: &str = "Try 'mktemp --help' for more information.\n";

#[test]
fn help_and_version() {
    let help =
        fsh_testutil::assert_help(BIN, &["--help"], "Usage: mktemp [OPTION]... [TEMPLATE]\n");
    assert!(help.contains("  -p DIR, --tmpdir[=DIR]  interpret TEMPLATE relative to DIR;"));
    for v in ["--vers", "-V"] {
        fsh_testutil::assert_version(BIN, &[v], "mktemp");
    }
}

#[test]
fn creates_file() {
    let dir = workdir!("file");
    let name = ok(&dir, &["bar.XXXX"]);
    assert_matches(&name, "bar.XXXX");
    let path = dir.join(&name);
    assert!(path.is_file());
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
    #[cfg(unix)]
    assert_eq!(mode(&path), 0o600);
    // 2 回目は別の名前
    assert_ne!(ok(&dir, &["bar.XXXX"]), name);

    let name = ok(&dir, &["--", "-XXXX"]);
    assert_matches(&name, "-XXXX");
    assert!(dir.join(&name).is_file());
}

#[test]
fn creates_directory() {
    let dir = workdir!("dir");
    let name = ok(&dir, &["-d", "f.XXXX"]);
    assert_matches(&name, "f.XXXX");
    let path = dir.join(&name);
    assert!(path.is_dir());
    #[cfg(unix)]
    assert_eq!(mode(&path), 0o700);
    // X だけの雛形 (雛形と同じ名前があっても置き換える)
    std::fs::create_dir(dir.join("XXXX")).unwrap();
    let name = ok(&dir, &["--directory", "XXXX"]);
    assert_matches(&name, "XXXX");
    assert!(dir.join(&name).is_dir());
}

#[test]
fn dry_run() {
    let dir = workdir!("dry");
    for args in [&["-u", "f.XXXX"][..], &["-d", "--dry-run", "d.XXXX"]] {
        let name = ok(&dir, args);
        assert_matches(&name, if args[0] == "-u" { "f.XXXX" } else { "d.XXXX" });
        assert!(!dir.join(&name).exists());
    }
    // 無いディレクトリでも名前を出す
    let name = ok_env(&dir, &["-u"], &[("TMPDIR", "no/such/dir")]);
    assert_matches(&name, "no/such/dir/tmp.XXXXXXXXXX");
}

#[test]
fn suffixes() {
    let dir = workdir!("suffix");
    assert_matches(&ok(&dir, &["aXXXXb"]), "aXXXXb");
    assert_matches(&ok(&dir, &["-d", "aXXXXb"]), "aXXXXb");
    // 最後の X より後ろが接尾辞
    let name = ok(&dir, &["aXXXXaaXXXXa"]);
    assert!(name.starts_with("aXXXXaa"));
    assert_matches(&name[7..], "XXXXa");
    let name = ok(&dir, &["-d", "--suffix=", "aXXXXaaXXXX"]);
    assert!(name.starts_with("aXXXXaa"));
    assert_matches(&name[7..], "XXXX");
    assert_matches(&ok(&dir, &["--suffix=b", "aXXXX"]), "aXXXXb");
    let name = ok(&dir, &["--suffix=X", "aXXXX"]);
    assert!(name.ends_with('X'));
    assert_matches(&name[..5], "aXXXX");
    // GNU と同じく、オペランドの後ろのオプションも解釈する
    assert_matches(&ok(&dir, &["aXXXX", "--suffix=b"]), "aXXXXb");
    // 末尾の区切りは最後の要素の一部
    assert_matches(&ok(&dir, &["-u", "--suffix=b/", "aXXX"]), "aXXXb/");
    let name = ok_env(&dir, &["--suffix=.txt"], &[("TMPDIR", ".")]);
    assert_matches(&name, "./tmp.XXXXXXXXXX.txt");
    assert!(dir.join(&name).is_file());
}

#[test]
fn template_errors() {
    let dir = workdir!("errors");
    let cases: &[(&[&str], &str)] = &[
        (
            &["-q", "foo.XX"],
            "mktemp: too few X's in template 'foo.XX'\n",
        ),
        (&["aXXb"], "mktemp: too few X's in template 'aXXb'\n"),
        (
            &["-d", "--suffix=X", "aXX"],
            "mktemp: too few X's in template 'aXXX'\n",
        ),
        (&[""], "mktemp: too few X's in template ''\n"),
        (
            &["--suffix", "/b", "aXXXX"],
            "mktemp: invalid suffix '/b', contains directory separator\n",
        ),
        (
            &["aXXXX/b"],
            "mktemp: invalid suffix '/b', contains directory separator\n",
        ),
        (
            &["aXXX/"],
            "mktemp: invalid suffix '/', contains directory separator\n",
        ),
        (
            &["--suffix=", "aXXXXb"],
            "mktemp: with --suffix, template 'aXXXXb' must end in X\n",
        ),
        (
            &["-d", "--suffix=aXXXXb", ""],
            "mktemp: with --suffix, template '' must end in X\n",
        ),
        (
            &["-t", "a/bXXXX"],
            "mktemp: invalid template, 'a/bXXXX', contains directory separator\n",
        ),
        (
            &["--tmpdir=a", "/bXXXX"],
            "mktemp: invalid template, '/bXXXX'; with --tmpdir, it may not be absolute\n",
        ),
    ];
    for (args, expected) in cases {
        assert_eq!(fails(&dir, args), *expected, "{args:?}");
    }
    // 雛形の検査は作成より前 (何も作らない)
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
}

#[test]
fn usage_errors() {
    let dir = workdir!("usage");
    assert_eq!(
        fails(&dir, &["-q", "a", "b"]),
        format!("mktemp: too many templates\n{TRY}")
    );
    assert_eq!(
        fails_env(&dir, &["aXXXX", "--suffix=b"], &[("POSIXLY_CORRECT", "1")]),
        format!("mktemp: too many templates\n{TRY}")
    );
    assert_eq!(
        fails(&dir, &["-x"]),
        format!("mktemp: invalid option -- 'x'\n{TRY}")
    );
    assert_eq!(
        fails(&dir, &["-p"]),
        format!("mktemp: option requires an argument -- 'p'\n{TRY}")
    );
    assert_eq!(
        fails(&dir, &["--d"]),
        format!(
            "mktemp: option '--d' is ambiguous; possibilities: '--directory' '--dry-run'\n{TRY}"
        )
    );
}

#[test]
fn directories() {
    let dir = workdir!("dirs");
    std::fs::create_dir(dir.join("a")).unwrap();
    std::fs::create_dir(dir.join("T")).unwrap();
    // TEMPLATE を省略すると TMPDIR の tmp.XXXXXXXXXX
    assert_matches(&ok(&dir, &[]), "T/tmp.XXXXXXXXXX");
    // -p は TMPDIR より優先。空の -p は無視する
    assert_matches(&ok(&dir, &["-p", "a", "bXXX"]), "a/bXXX");
    assert_matches(&ok(&dir, &["-p", "", "bXXX"]), "T/bXXX");
    assert_matches(&ok(&dir, &["--tmpdir", "bXXX"]), "T/bXXX");
    // 引数の無い --tmpdir は前の -p を取り消す
    assert_matches(&ok(&dir, &["-p", "a", "--tmpdir", "bXXX"]), "T/bXXX");
    // --tmpdir では TEMPLATE に区切りを含められる
    assert_matches(&ok(&dir, &["--tmpdir=.", "a/bXXXX"]), "./a/bXXXX");
    // -t は TMPDIR を -p より優先する
    assert_matches(
        &ok_env(
            &dir,
            &["-t", "-p", "no/such/dir", "foo.XXX"],
            &[("TMPDIR", ".")],
        ),
        "./foo.XXX",
    );
    assert_matches(
        &ok_env(&dir, &["-t", "-p", "a", "foo.XXX"], &[("TMPDIR", "")]),
        "a/foo.XXX",
    );
    // 区切りは 1 つにまとめる
    assert_matches(
        &ok_env(&dir, &["-u"], &[("TMPDIR", "a//")]),
        "a/tmp.XXXXXXXXXX",
    );
}

#[test]
fn creation_errors() {
    let dir = workdir!("create");
    let err = fails_env(&dir, &[], &[("TMPDIR", "no/such/dir")]);
    assert!(
        err.starts_with(
            "mktemp: failed to create file via template 'no/such/dir/tmp.XXXXXXXXXX': "
        ),
        "{err}"
    );
    let err = fails(&dir, &["-d", "nodir/aXXX"]);
    assert!(
        err.starts_with("mktemp: failed to create directory via template 'nodir/aXXX': "),
        "{err}"
    );
    // -q は作成の失敗を表示しない
    assert_eq!(fails(&dir, &["-q", "nodir/aXXX"]), "");
    assert_eq!(fails(&dir, &["-dq", "nodir/aXXX"]), "");
}

#[cfg(unix)]
#[test]
fn not_a_directory() {
    let dir = workdir!("notdir");
    std::fs::write(dir.join("f"), "").unwrap();
    assert_eq!(
        fails(&dir, &["f/XXX"]),
        "mktemp: failed to create file via template 'f/XXX': Not a directory\n"
    );
    assert_eq!(
        fails(&dir, &["-u", "f/XXX"]),
        "mktemp: failed to create file via template 'f/XXX': Not a directory\n"
    );
}

#[test]
fn utf8_quotes() {
    let dir = workdir!("utf8");
    assert_eq!(
        fails_env(&dir, &["\u{e9}XX"], &[("LC_ALL", "C.UTF-8")]),
        "mktemp: too few X's in template \u{2018}\u{e9}XX\u{2019}\n"
    );
    assert_eq!(
        fails(&dir, &["\u{e9}XX"]),
        "mktemp: too few X's in template '\\303\\251XX'\n"
    );
}

/// 名前を書けなければ、作ったものを消して失敗する。
#[cfg(target_os = "linux")]
#[test]
fn write_error_removes() {
    let dir = workdir!("full");
    for args in [
        &["aXXX"][..],
        &["-d", "aXXX"],
        &["-q", "aXXX"],
        &["-u", "aXXX"],
        &["-uq", "aXXX"],
    ] {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .stdout(fsh_testutil::dev_full())
            .output()
            .unwrap();
        let expected = if args[0] == "-q" {
            ""
        } else {
            "mktemp: write error: No space left on device\n"
        };
        assert_eq!(
            (
                String::from_utf8(out.stderr).unwrap().as_str(),
                out.status.code()
            ),
            (expected, Some(1)),
            "{args:?}"
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    }
}

/// 書き込みは成功し、終了時の標準出力の `close` で初めて失敗が分かった場合も、GNU と同じく失敗として報告する。
#[test]
fn stdout_close_errors_are_reported() {
    let dir = fsh_testutil::workdir!("stdout_close_errors");
    std::fs::write(dir.join("in"), "a\n").unwrap();
    let args = &["-p", ".", "tXXXXXX"];
    let Some(out) = fsh_testutil::run_with_close_failure(BIN, args, &dir, "so", Some("so")) else {
        return;
    };
    assert_eq!(out.stderr, "mktemp: write error: Input/output error\n");
    assert_eq!(out.code, Some(1));
    // 名前を伝えられなかったので、作ったファイルは消す
    let mut left: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    left.sort();
    assert_eq!(left, ["in", "so"]);
}
