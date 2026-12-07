//! `truncate` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `truncate` の出力に合わせている。

use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_truncate");

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。
fn workdir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("truncate-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// (標準出力, 標準エラー, 終了コード)
fn run_in(dir: &Path, args: &[&str], locale: &str) -> (String, String, i32) {
    let out = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", locale)
        .output()
        .unwrap();
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn run(dir: &Path, args: &[&str]) -> (String, String, i32) {
    run_in(dir, args, "C")
}

fn ok(dir: &Path, args: &[&str]) {
    assert_eq!(
        run(dir, args),
        (String::new(), String::new(), 0),
        "{args:?}"
    );
}

/// 失敗して標準エラーに出したメッセージ。
fn fails(dir: &Path, args: &[&str]) -> String {
    let (out, err, code) = run(dir, args);
    assert_eq!((out.as_str(), code), ("", 1), "{args:?}");
    err
}

fn write(dir: &Path, name: &str, len: usize) {
    std::fs::write(dir.join(name), vec![b'x'; len]).unwrap();
}

fn size(dir: &Path, name: &str) -> u64 {
    std::fs::metadata(dir.join(name)).unwrap().len()
}

/// OS のエラーメッセージ (Windows では OS の文言になる)。
fn os_message(code: i32) -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(code))
}

const TRY: &str = "Try 'truncate --help' for more information.\n";

#[test]
fn help_and_version() {
    let dir = workdir("help");
    let (out, err, code) = run(&dir, &["--help"]);
    assert!(out.starts_with("Usage: truncate OPTION... FILE...\n"));
    assert!(out.contains("'/' round down to multiple of, '%' round up to multiple of.\n"));
    assert_eq!((err.as_str(), code), ("", 0));
    let (out, _, code) = run(&dir, &["--vers"]);
    assert!(out.starts_with("truncate (fast-shell) "));
    assert_eq!(code, 0);
}

#[test]
fn absolute_sizes() {
    let dir = workdir("abs");
    write(&dir, "a", 100);
    ok(&dir, &["-s", "10", "a", "new"]);
    assert_eq!((size(&dir, "a"), size(&dir, "new")), (10, 10));
    ok(&dir, &["--size=1K", "a"]);
    assert_eq!(size(&dir, "a"), 1024);
    ok(&dir, &["-s", "1KB", "a"]);
    assert_eq!(size(&dir, "a"), 1000);
    ok(&dir, &["-s", "1KiB", "a"]);
    assert_eq!(size(&dir, "a"), 1024);
    ok(&dir, &["-s", "1k", "a"]);
    assert_eq!(size(&dir, "a"), 1024);
    // 2 GiB を超える大きさ (32 ビットのターゲットでも扱える)
    ok(&dir, &["-s", "5g", "a"]);
    assert_eq!(size(&dir, "a"), 5 << 30);
    ok(&dir, &["-s", " 0", "a"]);
    assert_eq!(size(&dir, "a"), 0);
}

#[test]
fn relative_sizes() {
    let dir = workdir("rel");
    write(&dir, "a", 100);
    let check = |arg: &str, expect: u64| {
        ok(&dir, &["-s", arg, "a"]);
        assert_eq!(size(&dir, "a"), expect, "{arg}");
    };
    check("+10", 110);
    check("-20", 90);
    check("<50", 50);
    check("<60", 50);
    check(">40", 50);
    check("> 70", 70);
    check("%32", 96);
    check("/ 40", 80);
    check("%7", 84);
    check("-1000", 0);
    // 修飾子は -s を繰り返しても残る
    ok(&dir, &["-s", "+1", "-s", "5", "a"]);
    assert_eq!(size(&dir, "a"), 5);
}

#[test]
fn reference() {
    let dir = workdir("ref");
    write(&dir, "r", 300);
    write(&dir, "a", 10);
    ok(&dir, &["-r", "r", "a"]);
    assert_eq!(size(&dir, "a"), 300);
    ok(&dir, &["--reference=r", "-s", "+5", "a"]);
    assert_eq!(size(&dir, "a"), 305);
    ok(&dir, &["-r", "r", "-s", "%128", "a"]);
    assert_eq!(size(&dir, "a"), 384);
    assert_eq!(
        fails(&dir, &["-r", "nope", "a"]),
        format!("truncate: cannot stat 'nope': {}\n", os_message(2))
    );
}

#[test]
fn no_create() {
    let dir = workdir("no-create");
    ok(&dir, &["-c", "-s", "5", "nope"]);
    assert!(!dir.join("nope").exists());
    // -c では、親ディレクトリが無い場合 (ENOENT) もエラーにしない
    #[cfg(unix)]
    ok(&dir, &["-c", "-s", "5", "nodir/x"]);
}

#[test]
fn partial_failure() {
    let dir = workdir("partial");
    write(&dir, "a", 10);
    write(&dir, "b", 10);
    let err = fails(&dir, &["-s", "3", "a", "nodir/x", "b"]);
    assert!(err.starts_with("truncate: cannot open 'nodir/x' for writing: "));
    assert_eq!((size(&dir, "a"), size(&dir, "b")), (3, 3));
}

#[cfg(unix)]
#[test]
fn directories_and_devices() {
    let dir = workdir("special");
    std::fs::create_dir(dir.join("d")).unwrap();
    assert_eq!(
        fails(&dir, &["-s", "0", "d"]),
        "truncate: cannot open 'd' for writing: Is a directory\n"
    );
    // 文字デバイスへの ftruncate の結果は OS による。GNU も特別扱いせず ftruncate の結果に
    // 従う (Linux は EINVAL、macOS は成功する)。
    if cfg!(target_vendor = "apple") {
        ok(&dir, &["-s", "0", "/dev/null"]);
    } else {
        assert_eq!(
            fails(&dir, &["-s", "0", "/dev/null"]),
            "truncate: failed to truncate '/dev/null' at 0 bytes: Invalid argument\n"
        );
    }
    // 通常ファイル以外の -r は末尾の位置を大きさとする
    write(&dir, "a", 10);
    ok(&dir, &["-r", "/dev/null", "a"]);
    assert_eq!(size(&dir, "a"), 0);
}

#[test]
fn block_mode() {
    let dir = workdir("blocks");
    write(&dir, "a", 10);
    ok(&dir, &["-o", "-s", "2", "a"]);
    let blocks = size(&dir, "a");
    assert!(blocks > 0 && blocks % 512 == 0);
    let err = fails(&dir, &["-o", "-s", "1E", "a"]);
    assert!(
        err.starts_with("truncate: overflow in 1152921504606846976 * "),
        "{err}"
    );
    assert!(err.ends_with(" byte blocks for file 'a'\n"), "{err}");
}

#[test]
fn overflow() {
    let dir = workdir("overflow");
    write(&dir, "a", 10);
    assert_eq!(
        fails(&dir, &["-s", "+9223372036854775807", "a"]),
        "truncate: overflow extending size of file 'a'\n"
    );
    assert_eq!(
        fails(&dir, &["-s", "8E", "a"]),
        "truncate: Invalid number: '8E': Value too large for defined data type\n"
    );
    assert_eq!(size(&dir, "a"), 10);
}

#[test]
fn invalid_sizes() {
    let dir = workdir("invalid");
    assert_eq!(
        fails(&dir, &["-s", "1x", "a"]),
        "truncate: Invalid number: '1x'\n"
    );
    assert_eq!(
        fails(&dir, &["-s", "< ", "a"]),
        "truncate: Invalid number: ''\n"
    );
    assert_eq!(
        fails(&dir, &["-s", "%0", "a"]),
        "truncate: division by zero\n"
    );
    assert_eq!(
        fails(&dir, &["-s", "<+5", "a"]),
        format!("truncate: multiple relative modifiers specified\n{TRY}")
    );
    assert_eq!(
        fails(&dir, &["-s", "+<5", "a"]),
        "truncate: Invalid number: '+<5'\n"
    );
    // 値の解析は -s を読んだ時点で行う
    assert_eq!(
        fails(&dir, &["-s", "x", "--bogus"]),
        "truncate: Invalid number: 'x'\n"
    );
    assert!(!dir.join("a").exists());
    let (_, err, code) = run_in(&dir, &["-s", "x", "a"], "C.UTF-8");
    assert_eq!(
        (err.as_str(), code),
        ("truncate: Invalid number: \u{2018}x\u{2019}\n", 1)
    );
}

#[test]
fn usage_errors() {
    let dir = workdir("usage");
    assert_eq!(
        fails(&dir, &["a"]),
        format!("truncate: you must specify either '--size' or '--reference'\n{TRY}")
    );
    assert_eq!(
        fails(&dir, &["-r", "a", "-s", "5", "b"]),
        format!("truncate: you must specify a relative '--size' with '--reference'\n{TRY}")
    );
    assert_eq!(
        fails(&dir, &["-o", "-r", "a", "b"]),
        format!("truncate: '--io-blocks' was specified but '--size' was not\n{TRY}")
    );
    assert_eq!(
        fails(&dir, &["-s", "0"]),
        format!("truncate: missing file operand\n{TRY}")
    );
    assert_eq!(
        fails(&dir, &["-s"]),
        format!("truncate: option requires an argument -- 's'\n{TRY}")
    );
    let (_, err, _) = run_in(&dir, &["a"], "C.UTF-8");
    assert_eq!(
        err,
        format!("truncate: you must specify either \u{2018}--size\u{2019} or \u{2018}--reference\u{2019}\n{TRY}")
    );
}

#[test]
fn quoting() {
    let dir = workdir("quote");
    assert_eq!(
        fails(&dir, &["-s", "0", "no dir/it's"]),
        format!(
            "truncate: cannot open \"no dir/it's\" for writing: {}\n",
            os_message(if cfg!(windows) { 3 } else { 2 })
        )
    );
}
