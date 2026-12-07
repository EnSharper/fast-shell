//! `test`・`[` (lbracket) バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `test`・`[` の実際の出力に合わせている。

use std::path::PathBuf;
use std::process::{Command, Output};

const TEST: &str = env!("CARGO_BIN_EXE_test");
const LBRACKET: &str = env!("CARGO_BIN_EXE_lbracket");

fn run_with(bin: &str, args: &[&str], locale: &str) -> Output {
    Command::new(bin)
        .args(args)
        .env("LC_ALL", locale)
        .output()
        .unwrap()
}

fn run(bin: &str, args: &[&str]) -> Output {
    run_with(bin, args, "C")
}

/// 出力が無く、終了コードが `code` であることを確かめる。
fn assert_status(bin: &str, args: &[&str], code: i32) {
    let out = run(bin, args);
    assert_eq!(out.status.code(), Some(code), "{args:?}");
    assert!(out.stdout.is_empty(), "{args:?}");
    assert!(
        out.stderr.is_empty(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// 終了コード 2 と標準エラーのメッセージを確かめる。
fn assert_error(bin: &str, args: &[&str], locale: &str, msg: &str) {
    let out = run_with(bin, args, locale);
    assert_eq!(out.status.code(), Some(2), "{args:?}");
    assert!(out.stdout.is_empty(), "{args:?}");
    assert_eq!(String::from_utf8(out.stderr).unwrap(), msg, "{args:?}");
}

#[test]
fn strings_and_logic() {
    for (args, code) in [
        (&[][..], 1),
        (&[""], 1),
        (&["x"], 0),
        (&["--help"], 0),
        (&["--version"], 0),
        (&["-n", ""], 1),
        (&["-z", ""], 0),
        (&["-n"], 0),
        (&["a", "=", "a"], 0),
        (&["a", "==", "b"], 1),
        (&["a", "!=", "b"], 0),
        (&["!", ""], 0),
        (&["!", "!", "a"], 0),
        (&["(", "", ")"], 1),
        (&["(", "!", "a", ")"], 1),
        (&["a", "-a", ""], 1),
        (&["", "-o", "a"], 0),
        (&["a", "-o", "b", "-a", ""], 0),
        (&["(", "a", "-o", "b", ")", "-a", ""], 1),
        (&["!", "a", "=", "b"], 0),
        (&["-a"], 0),
        (&["!", "!"], 1),
        (&["=", "=", "="], 0),
        // `=` の左辺の `-l` は読み飛ばされ、`x` と `x` を比べる
        (&["-l", "x", "=", "x"], 0),
    ] {
        assert_status(TEST, args, code);
    }
}

#[test]
fn integers() {
    for (args, code) in [
        (&["1", "-eq", "01"][..], 0),
        (&["-0", "-eq", "+0"], 0),
        (&[" 5 ", "-gt", "\t-7"], 0),
        (&["-5", "-lt", "-7"], 1),
        (&["2", "-le", "2"], 0),
        (&["2", "-ge", "3"], 1),
        (&["2", "-ne", "3"], 0),
        // 任意の桁数を比べる
        (
            &[
                "123456789012345678901234567890",
                "-gt",
                "123456789012345678901234567889",
            ],
            0,
        ),
        (
            &["-99999999999999999999", "-lt", "-99999999999999999998"],
            0,
        ),
        (&["-l", "abc", "-eq", "3"], 0),
        (&["3", "-le", "-l", "abc"], 0),
        (&["-l", "", "-eq", "-l", ""], 0),
    ] {
        assert_status(TEST, args, code);
    }
}

#[test]
fn syntax_errors() {
    for (args, msg) in [
        (&["1", "-eq", "a"][..], "test: invalid integer 'a'\n"),
        (&["1", "-eq", "1.5"], "test: invalid integer '1.5'\n"),
        (&["1", "-eq", ""], "test: invalid integer ''\n"),
        (&["a", "b"], "test: missing argument after 'b'\n"),
        (&["-q", "x"], "test: '-q': unary operator expected\n"),
        (&["!", "-a", "x"], "test: '-a': unary operator expected\n"),
        (&["a", "b", "c"], "test: 'b': binary operator expected\n"),
        (&["a", "=", "b", "c"], "test: extra argument 'c'\n"),
        (&["(", "a", "-a", "b"], "test: ')' expected\n"),
        (
            &["(", "a", "b", "c", "d"],
            "test: ')' expected, found 'b'\n",
        ),
        (&["(", ")"], "test: missing argument after ')'\n"),
        (&["-l", "a", "-nt", "b"], "test: -nt does not accept -l\n"),
        (&["a", "-ot", "-l", "b"], "test: -ot does not accept -l\n"),
        (&["a", "-ef", "-l", "b"], "test: -ef does not accept -l\n"),
        (&["-t", "x"], "test: invalid integer 'x'\n"),
        (&["a", "-a"], "test: missing argument after '-a'\n"),
        (&["it's", "x"], "test: missing argument after 'x'\n"),
        (&["a\\b", "-eq", "1"], "test: invalid integer 'a\\\\b'\n"),
        (&["1", "-eq", "it's"], "test: invalid integer 'it\\'s'\n"),
    ] {
        assert_error(TEST, args, "C", msg);
    }
}

#[test]
fn utf8_quotes() {
    assert_error(
        TEST,
        &["1", "-eq", "a"],
        "C.UTF-8",
        "test: invalid integer \u{2018}a\u{2019}\n",
    );
    assert_error(
        LBRACKET,
        &["x"],
        "C.UTF-8",
        "[: missing \u{2018}]\u{2019}\n",
    );
}

#[test]
fn bracket() {
    for (args, code) in [
        (&["]"][..], 1),
        (&["x", "]"], 0),
        (&["", "]"], 1),
        (&["--help", "]"], 0),
        (&["]", "]"], 0),
        (&["a", "=", "a", "]"], 0),
    ] {
        assert_status(LBRACKET, args, code);
    }
    for (args, msg) in [
        (&[][..], "[: missing ']'\n"),
        (&["x"], "[: missing ']'\n"),
        (&["--he"], "[: missing ']'\n"),
        (&["--help", "x"], "[: missing ']'\n"),
        (&["(", "a", "-a", "b", "]"], "[: ')' expected, found ']'\n"),
        (&["a", "b", "]"], "[: missing argument after 'b'\n"),
    ] {
        assert_error(LBRACKET, args, "C", msg);
    }
}

#[test]
fn help_and_version() {
    // `[` は引数が --help・--version の 1 つだけのときに解釈する
    let out = run(LBRACKET, &["--help"]);
    assert_eq!(out.status.code(), Some(0));
    let help = String::from_utf8(out.stdout).unwrap();
    assert!(help.starts_with("Usage: test EXPRESSION\n  or:  test\n  or:  [ EXPRESSION ]\n"));
    assert!(help.contains("NOTE: [ honors the --help and --version options, but test does not.\n"));
    assert!(out.stderr.is_empty());

    let out = run(LBRACKET, &["--version"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("[ (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );

    // test は文字列として扱う (出力は無く、空でない文字列なので真)
    assert_status(TEST, &["--help"], 0);
    assert_status(TEST, &["--version"], 0);
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    // GNU と同じく、書き込みエラーの終了コードは 2 (TEST_FAILURE)
    let full = std::fs::File::create("/dev/full").unwrap();
    let out = Command::new(LBRACKET)
        .arg("--version")
        .env("LC_ALL", "C")
        .stdout(full)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "[: write error: No space left on device\n"
    );
}

/// テスト用の一時ディレクトリ (テストごとに別の名前)。
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fsh-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn file_tests() {
    let dir = temp_dir("files");
    let file = dir.join("file");
    std::fs::write(&file, "x").unwrap();
    let empty = dir.join("empty");
    std::fs::write(&empty, "").unwrap();
    let missing = dir.join("missing");
    let s = |p: &PathBuf| p.to_str().unwrap().to_owned();
    let (file, empty, missing, d) = (s(&file), s(&empty), s(&missing), s(&dir));
    for (args, code) in [
        (vec!["-e", &file], 0),
        (vec!["-e", &missing], 1),
        (vec!["-f", &file], 0),
        (vec!["-f", &d], 1),
        (vec!["-d", &d], 0),
        (vec!["-d", &file], 1),
        (vec!["-s", &file], 0),
        (vec!["-s", &empty], 1),
        (vec!["-r", &file], 0),
        (vec!["-w", &file], 0),
        (vec!["-r", &missing], 1),
        (vec!["-h", &file], 1),
        (vec!["-L", &missing], 1),
        (vec!["-p", &file], 1),
        (vec!["-S", &file], 1),
        (vec!["-b", &file], 1),
        (vec!["-u", &file], 1),
        (vec!["-k", &file], 1),
        (vec!["-O", &missing], 1),
        (vec!["-G", &missing], 1),
        (vec!["-e", ""], 1),
        (vec![&file, "-ef", &file], 0),
        (vec![&file, "-ef", &empty], 1),
        (vec![&file, "-ef", &missing], 1),
        (vec![&file, "-nt", &missing], 0),
        (vec![&missing, "-nt", &file], 1),
        (vec![&missing, "-ot", &file], 0),
        (vec![&file, "-ot", &missing], 1),
        (vec!["-t", "99"], 1),
        (vec!["-t", "-1"], 1),
        (vec!["-t", "99999999999999999999"], 1),
    ] {
        assert_status(TEST, &args, code);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn unix_file_tests() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let dir = temp_dir("unix");
    let file = dir.join("file");
    std::fs::write(&file, "x").unwrap();
    let old = dir.join("old");
    std::fs::write(&old, "").unwrap();
    // 時刻を古くする (mtime < file の mtime)
    std::fs::File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000))
        .unwrap();
    let exe = dir.join("exe");
    std::fs::write(&exe, "").unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let suid = dir.join("suid");
    std::fs::write(&suid, "").unwrap();
    std::fs::set_permissions(&suid, std::fs::Permissions::from_mode(0o4755)).unwrap();
    let link = dir.join("link");
    symlink(&file, &link).unwrap();
    let dangling = dir.join("dangling");
    symlink(dir.join("missing"), &dangling).unwrap();
    let hard = dir.join("hard");
    std::fs::hard_link(&file, &hard).unwrap();

    let s = |p: &PathBuf| p.to_str().unwrap().to_owned();
    let (file, old, exe, suid, link, dangling, hard) = (
        s(&file),
        s(&old),
        s(&exe),
        s(&suid),
        s(&link),
        s(&dangling),
        s(&hard),
    );
    for (args, code) in [
        (vec!["-x", &exe], 0),
        (vec!["-u", &suid], 0),
        (vec!["-g", &suid], 1),
        (vec!["-h", &link], 0),
        (vec!["-L", &dangling], 0),
        (vec!["-e", &dangling], 1),
        (vec!["-f", &link], 0),
        (vec!["-O", &file], 0),
        (vec!["-G", &file], 0),
        (vec![&link, "-ef", &file], 0),
        (vec![&hard, "-ef", &file], 0),
        (vec![&file, "-nt", &old], 0),
        (vec![&file, "-ot", &old], 1),
        (vec![&old, "-ot", &file], 0),
        (vec!["-c", "/dev/null"], 0),
        (vec!["-d", "/"], 0),
    ] {
        assert_status(TEST, &args, code);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
