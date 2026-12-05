//! `join` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `join` の出力に合わせている。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_join");

const TRY: &str = "Try 'join --help' for more information.\n";

/// テストごとの作業ディレクトリ (`target/tmp` 以下) を作り、`files` を置く。
fn workdir(name: &str, files: &[(&str, &[u8])]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("join-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (n, data) in files {
        std::fs::write(dir.join(n), data).unwrap();
    }
    dir
}

fn join_env(dir: &Path, args: &[&str], stdin: &[u8], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("LC_CTYPE")
        .env_remove("LANG")
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    let mut pipe = child.stdin.take().unwrap();
    let data = stdin.to_vec();
    // 出力が大きくても詰まらないよう、別スレッドで書き込む (EPIPE は無視する)
    let writer = std::thread::spawn(move || {
        let _ = pipe.write_all(&data);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

fn join_in(dir: &Path, args: &[&str]) -> Output {
    join_env(dir, args, b"", &[])
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8(out.stderr.clone()).unwrap()
}

/// 終了コード 0 で、標準エラーが空であることを確認して標準出力を返す。
fn ok(out: Output) -> Vec<u8> {
    assert_eq!(out.status.code(), Some(0), "{:?}", stderr_of(&out));
    assert!(out.stderr.is_empty(), "{:?}", stderr_of(&out));
    out.stdout
}

/// 終了コード 1 で、標準出力が空、標準エラーが `stderr` であることを確認する。
fn assert_fails(out: &Output, stderr: &str) {
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty(), "{:?}", out.stdout);
    assert_eq!(stderr_of(out), stderr);
}

const A: &[u8] = b"a 1\nb 2\nc 3\n";
const B: &[u8] = b"a x\nb y\nd z\n";

fn basic_dir(name: &str) -> PathBuf {
    workdir(name, &[("a", A), ("b", B)])
}

#[test]
fn default_join() {
    let dir = basic_dir("default");
    assert_eq!(ok(join_in(&dir, &["a", "b"])), b"a 1 x\nb 2 y\n");
    // 標準入力
    let out = join_env(&dir, &["-", "b"], A, &[]);
    assert_eq!(ok(out), b"a 1 x\nb 2 y\n");
    let out = join_env(&dir, &["a", "-"], B, &[]);
    assert_eq!(ok(out), b"a 1 x\nb 2 y\n");
}

#[test]
fn unpairable_lines() {
    let dir = basic_dir("unpairable");
    assert_eq!(
        ok(join_in(&dir, &["-a1", "-a2", "a", "b"])),
        b"a 1 x\nb 2 y\nc 3\nd z\n"
    );
    assert_eq!(ok(join_in(&dir, &["-v2", "a", "b"])), b"d z\n");
    assert_eq!(ok(join_in(&dir, &["-v1", "-v2", "a", "b"])), b"c 3\nd z\n");
}

#[test]
fn output_format_and_filler() {
    let dir = basic_dir("format");
    assert_eq!(
        ok(join_in(
            &dir,
            &["-o", "0,2.2,1.2", "-a2", "-e", "-", "a", "b"]
        )),
        b"a x 1\nb y 2\nd z -\n"
    );
    // 旧形式: `-o` の後ろの余分なオペランドはフィールドの指定
    assert_eq!(
        ok(join_in(&dir, &["-o", "1.1", "2.1", "a", "b"])),
        b"a a\nb b\n"
    );
    // `-o auto` は先頭行のフィールド数に揃える (末尾の空白の後ろは空のフィールド)
    let dir = workdir(
        "auto",
        &[("t", b"a b \nc d\n"), ("a", A), ("short", b"a\nc\n")],
    );
    assert_eq!(
        ok(join_in(&dir, &["-o", "auto", "-e", "X", "-a1", "t", "a"])),
        b"a b X 1\nc d X 3\n"
    );
    assert_eq!(
        ok(join_in(&dir, &["-o", "auto", "-e", "X", "a", "short"])),
        b"a 1\nc 3\n"
    );
}

#[test]
fn tab_separator() {
    let dir = workdir(
        "tab",
        &[
            ("c1", b"a,1,x\nb,,y\nc,3\n"),
            ("c2", b",q\na,p\nc,r,s\nd,t\n"),
        ],
    );
    assert_eq!(
        ok(join_in(
            &dir,
            &["-t", ",", "-a1", "-a2", "-e", "E", "c1", "c2"]
        )),
        b"E,q\na,1,x,p\nb,E,y\nc,3,r,s\nd,t\n"
    );
    // `-t ''` は行全体が 1 つのフィールド
    let dir = basic_dir("whole");
    assert_eq!(ok(join_in(&dir, &["-t", "", "a", "a"])), A);
}

#[test]
fn blanks_are_normalized() {
    let dir = workdir(
        "blanks",
        &[("x", b"  a \t 1  2\nb\n"), ("y", b"a\tq\nb  r \n")],
    );
    assert_eq!(ok(join_in(&dir, &["x", "y"])), b"a 1 2 q\nb r \n");
}

#[test]
fn duplicate_keys_make_cross_product() {
    let dir = workdir(
        "dups",
        &[("d1", b"a 1\na 2\nb 3\n"), ("d2", b"a x\na y\nb z\n")],
    );
    assert_eq!(
        ok(join_in(&dir, &["d1", "d2"])),
        b"a 1 x\na 1 y\na 2 x\na 2 y\nb 3 z\n"
    );
}

#[test]
fn join_fields_and_obsolete_forms() {
    let dir = workdir(
        "fields",
        &[
            ("f2", b"1 a\n2 b\n3 c\n"),
            ("f2b", b"x 1 p\ny 2 q\nz 4 r\n"),
        ],
    );
    assert_eq!(
        ok(join_in(&dir, &["-1", "2", "f2b", "f2"])),
        b"1 x p a\n2 y q b\n"
    );
    assert_eq!(
        ok(join_in(&dir, &["-j2", "2", "f2", "f2b"])),
        b"1 a x p\n2 b y q\n"
    );
    // `-j1 2` は `-1 2` (FILE2 は 1 つ目のフィールド)
    assert_eq!(ok(join_in(&dir, &["-j1", "2", "f2", "f2b"])), b"");
}

#[test]
fn ignore_case_and_header() {
    let dir = workdir(
        "case",
        &[
            ("c1", b"A 1\nb 2\nC 3\n"),
            ("c2", b"a x\nB y\nc z\n"),
            ("h1", b"K V1\na 1\nb 2\n"),
            ("h2", b"K V2\nb x\nc y\n"),
        ],
    );
    assert_eq!(
        ok(join_in(&dir, &["-i", "c1", "c2"])),
        b"A 1 x\nb 2 y\nC 3 z\n"
    );
    assert_eq!(
        ok(join_in(&dir, &["--header", "h1", "h2"])),
        b"K V1 V2\nb 2 x\n"
    );
}

#[test]
fn zero_terminated() {
    let dir = workdir(
        "zero",
        &[("z1", b"a 1\0b\n2\0c 3\0"), ("z2", b"a x\0b\ny\0d z\0")],
    );
    assert_eq!(ok(join_in(&dir, &["-z", "z1", "z2"])), b"a 1 x\0b 2 y\0");
}

#[test]
fn order_check() {
    let dir = workdir(
        "order",
        &[
            ("u", b"b 1\na 2\nc 3\na 4\n"),
            ("u2", b"a x\nc y\nb z\n"),
            ("b", B),
        ],
    );
    // 対にならない行があれば警告し、最後に終了コード 1
    let out = join_in(&dir, &["u", "b"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"b 1 y\n");
    assert_eq!(
        stderr_of(&out),
        "join: u:2: is not sorted: a 2\njoin: input is not in sorted order\n"
    );
    // 警告はファイルごとに 1 回
    let out = join_in(&dir, &["-a1", "u", "u2"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"b 1\na 2\nc 3 y\na 4\n");
    assert_eq!(
        stderr_of(&out),
        "join: u:2: is not sorted: a 2\njoin: u2:3: is not sorted: b z\n\
         join: input is not in sorted order\n"
    );
    // --check-order では最初の誤りで終了する
    assert_fails(
        &join_in(&dir, &["--check-order", "u", "b"]),
        "join: u:2: is not sorted: a 2\n",
    );
    // --nocheck-order では警告しない
    let out = join_in(&dir, &["--nocheck-order", "u", "b"]);
    assert_eq!(ok(out), b"b 1 y\n");
}

#[test]
fn argument_errors() {
    let dir = basic_dir("argerr");
    assert_fails(
        &join_in(&dir, &[]),
        &format!("join: missing operand\n{TRY}"),
    );
    assert_fails(
        &join_in(&dir, &["a"]),
        &format!("join: missing operand after 'a'\n{TRY}"),
    );
    assert_fails(
        &join_in(&dir, &["a", "b", "c d"]),
        &format!("join: extra operand 'c d'\n{TRY}"),
    );
    assert_fails(
        &join_in(&dir, &["-a", "3", "a", "b"]),
        "join: invalid field number: '3'\n",
    );
    assert_fails(
        &join_in(&dir, &["-1", "1", "-1", "2", "a", "b"]),
        "join: incompatible join fields 0, 1\n",
    );
    assert_fails(
        &join_in(&dir, &["-o", "3.1", "a", "b"]),
        "join: invalid file number in field spec: '3.1'\n",
    );
    assert_fails(
        &join_in(&dir, &["-t", "ab", "a", "b"]),
        "join: multi-character tab 'ab'\n",
    );
    assert_fails(
        &join_in(&dir, &["-t", ",", "-t", ";", "a", "b"]),
        "join: incompatible tabs\n",
    );
    assert_fails(
        &join_in(&dir, &["-e", "x", "-e", "y", "a", "b"]),
        "join: conflicting empty-field replacement strings\n",
    );
    assert_fails(
        &join_in(&dir, &["-x"]),
        &format!("join: invalid option -- 'x'\n{TRY}"),
    );
    // UTF-8 ロケールでは引用符が変わる
    let out = join_env(&dir, &["-t", "é", "a", "b"], b"", &[("LC_ALL", "C.UTF-8")]);
    assert_fails(&out, "join: multi-character tab \u{2018}é\u{2019}\n");
}

#[test]
fn file_errors() {
    let dir = basic_dir("fileerr");
    let enoent = fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2));
    assert_fails(
        &join_in(&dir, &["nonexist", "a"]),
        &format!("join: nonexist: {enoent}\n"),
    );
    assert_fails(
        &join_in(&dir, &["-", "-"]),
        "join: both files cannot be standard input\n",
    );
    let out = join_env(&dir, &["-", "-"], b"", &[("LC_ALL", "C.UTF-8")]);
    assert_fails(
        &out,
        &format!("join: both files cannot be standard input: {enoent}\n"),
    );
    // フィールド番号のあふれは ERANGE を残す (後の数値の解析が成功すると消える)
    let erange = "join: both files cannot be standard input: Numerical result out of range\n";
    for args in [
        &["-1", "99999999999999999999", "-", "-"][..],
        &["-1", "-99999999999999999999", "-", "-"],
        &["-o", "1.99999999999999999999", "-", "-"],
        &["-j1", "99999999999999999999", "-", "-"],
    ] {
        assert_fails(&join_in(&dir, args), erange);
    }
    let out = join_env(
        &dir,
        &["-j", "99999999999999999999", "-", "-"],
        b"",
        &[("LC_ALL", "C.UTF-8")],
    );
    assert_fails(&out, erange);
    let out = join_env(
        &dir,
        &["-1", "99999999999999999999", "-2", "3", "-", "-"],
        b"",
        &[("LC_ALL", "C.UTF-8")],
    );
    assert_fails(&out, "join: both files cannot be standard input\n");
    std::fs::create_dir_all(dir.join("d")).unwrap();
    assert_fails(
        &join_in(&dir, &["a", "d"]),
        "join: read error: Is a directory\n",
    );
}

#[test]
fn help_and_version() {
    let dir = basic_dir("help");
    let help = ok(join_in(&dir, &["--help"]));
    assert!(help.starts_with(b"Usage: join [OPTION]... FILE1 FILE2\n"));
    let version = ok(join_in(&dir, &["--version"]));
    assert!(version.starts_with(b"join (fast-shell) "));
}
