//! `pathchk` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `pathchk` の出力に合わせている。

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_pathchk");

/// (標準出力, 標準エラー, 終了コード)
fn run_locale(args: &[&str], locale: &str) -> (String, String, i32) {
    let out = Command::new(BIN)
        .args(args)
        .env("LC_ALL", locale)
        .env_remove("POSIXLY_CORRECT")
        .output()
        .unwrap();
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn run(args: &[&str]) -> (String, String, i32) {
    run_locale(args, "C")
}

/// 失敗したときの標準エラー (終了コード 1 を確認する)。
fn err(args: &[&str]) -> String {
    let (out, err, code) = run(args);
    assert_eq!((out.as_str(), code), ("", 1), "{args:?}");
    err
}

fn ok(args: &[&str]) {
    assert_eq!(run(args), (String::new(), String::new(), 0), "{args:?}");
}

#[test]
fn valid_names() {
    ok(&[
        "a",
        "a/b/c",
        "nonexist-dir/abcdefghijklmn",
        "/",
        "Cargo.toml",
    ]);
    ok(&["-p", "a/b-c.d_E9", "-x"]);
    ok(&["-P", "a-b/c", "a b"]);
    ok(&["--portability", "a/b"]);
}

#[test]
fn extra_portability() {
    assert_eq!(
        err(&["-P", "--", "-a"]),
        "pathchk: leading '-' in a component of file name '-a'\n"
    );
    assert_eq!(
        err(&["-P", "a/-b"]),
        "pathchk: leading '-' in a component of file name 'a/-b'\n"
    );
    assert_eq!(err(&["-P", ""]), "pathchk: empty file name\n");
    assert_eq!(err(&["-p", ""]), "pathchk: empty file name\n");
    #[cfg(unix)]
    assert_eq!(err(&[""]), "pathchk: '': No such file or directory\n");
}

#[test]
fn basic_portability() {
    assert_eq!(
        err(&["-p", "a b"]),
        "pathchk: non-portable character ' ' in file name 'a b'\n"
    );
    assert_eq!(
        err(&["-p", "a'b"]),
        "pathchk: non-portable character '\\'' in file name \"a'b\"\n"
    );
    assert_eq!(
        err(&["-p", "abcdefghijklmno"]),
        "pathchk: limit 14 exceeded by length 15 of file name component 'abcdefghijklmno'\n"
    );
    let long = "a/".repeat(128);
    assert_eq!(
        err(&["-p", &long]),
        format!("pathchk: limit 255 exceeded by length 256 of file name '{long}'\n")
    );
    // UTF-8 では 1 文字 (バイト数は mbrlen) を ‘’ で囲む。長さはバイト数
    assert_eq!(
        run_locale(&["-p", "aé/€x"], "C.UTF-8").1,
        "pathchk: non-portable character \u{2018}é\u{2019} in file name 'aé/€x'\n"
    );
    assert_eq!(
        run_locale(&["-p", "aé/€x"], "C").1,
        "pathchk: non-portable character '\\303' in file name 'a'$'\\303\\251''/'$'\\342\\202\\254''x'\n"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn system_limits() {
    let x256 = "x".repeat(256);
    assert_eq!(
        err(&[&format!("nonexist-dir/{x256}")]),
        format!("pathchk: limit 255 exceeded by length 256 of file name component '{x256}'\n")
    );
    assert_eq!(
        err(&[&x256]),
        format!("pathchk: {x256}: File name too long\n")
    );
    assert_eq!(
        err(&["Cargo.toml/x"]),
        "pathchk: Cargo.toml/x: Not a directory\n"
    );
}

#[test]
fn multiple_names() {
    let (out, err, code) = run(&["-p", "a", "abcdefghijklmno", "", "b c", "ok"]);
    assert_eq!(out, "");
    assert_eq!(
        err,
        "pathchk: limit 14 exceeded by length 15 of file name component 'abcdefghijklmno'\n\
         pathchk: empty file name\n\
         pathchk: non-portable character ' ' in file name 'b c'\n"
    );
    assert_eq!(code, 1);
}

/// 2 GiB 以上のファイル (32bit の glibc の LFS でない `lstat` は `EOVERFLOW` になる)。
#[cfg(target_os = "linux")]
#[test]
fn large_file() {
    let name = std::env::temp_dir().join(format!("fsh-pathchk-large-{}", std::process::id()));
    let file = std::fs::File::create(&name).unwrap();
    file.set_len(3 << 30).unwrap();
    drop(file);
    let r = run(&[name.to_str().unwrap()]);
    std::fs::remove_file(&name).unwrap();
    assert_eq!(r, (String::new(), String::new(), 0));
}

#[test]
fn usage_errors() {
    assert_eq!(
        err(&[]),
        "pathchk: missing operand\nTry 'pathchk --help' for more information.\n"
    );
    assert_eq!(
        err(&["-p"]),
        "pathchk: missing operand\nTry 'pathchk --help' for more information.\n"
    );
    assert_eq!(
        err(&["-x", "a"]),
        "pathchk: invalid option -- 'x'\nTry 'pathchk --help' for more information.\n"
    );
    assert_eq!(
        err(&["--portability=1", "a"]),
        "pathchk: option '--portability' doesn't allow an argument\n\
         Try 'pathchk --help' for more information.\n"
    );
    // 最初の NAME 以降はオプションとして扱わない
    ok(&["a", "-p"]);
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(BIN, &["--help"], "Usage: pathchk [OPTION]... NAME...\n");
    fsh_testutil::assert_version(BIN, &["--version", "a"], "pathchk");
}

/// 更新時刻が 2038 年より後の項目 (32bit の glibc の `time_t` が 32 ビットの版の `stat` は `EOVERFLOW` に
/// なる)。
#[cfg(unix)]
#[test]
fn mtime_after_2038() {
    let p = std::env::temp_dir().join(format!("fsh-pathchk-y2038-{}", std::process::id()));
    std::fs::write(&p, "x").unwrap();
    let far = std::time::UNIX_EPOCH + std::time::Duration::from_secs(2_300_000_000);
    std::fs::File::open(&p).unwrap().set_modified(far).unwrap();
    ok(&[p.to_str().unwrap()]);
    std::fs::remove_file(&p).unwrap();
}
