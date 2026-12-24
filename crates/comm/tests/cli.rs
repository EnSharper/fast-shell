//! `comm` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `comm` の出力に合わせている。

use fsh_testutil::stderr_of;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_comm");

const TRY: &str = "Try 'comm --help' for more information.\n";

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。`a`・`b` に共通の入力を置く。
fn workdir(name: &str) -> PathBuf {
    let dir = fsh_testutil::workdir!(name);
    std::fs::write(dir.join("a"), b"a\nb\nc\n").unwrap();
    // 最後の行が改行で終わらない
    std::fs::write(dir.join("b"), b"b\nc\nd").unwrap();
    dir
}

fn comm_env(dir: &Path, args: &[&str], stdin: &[u8], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("LC_CTYPE")
        .env_remove("LC_COLLATE")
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
    // 出力が大きくても詰まらないよう、別スレッドで書き込む。
    // 標準入力を読まない場合に書き込みが EPIPE になっても無視する
    let writer = std::thread::spawn(move || {
        let _ = pipe.write_all(&data);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

fn comm_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    comm_env(dir, args, stdin, &[])
}

/// 標準出力を返す (終了コード 0 と標準エラーが空であることを確認する)。
fn comm_ok(dir: &Path, args: &[&str], stdin: &[u8]) -> Vec<u8> {
    let out = comm_in(dir, args, stdin);
    assert_eq!(out.status.code(), Some(0), "{:?}", stderr_of(&out));
    assert!(out.stderr.is_empty(), "{:?}", stderr_of(&out));
    out.stdout
}

/// 終了コード 1 と標準出力・標準エラーの内容を確認する。
fn assert_fails(out: &Output, stdout: &[u8], stderr: &str) {
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, stdout);
    assert_eq!(stderr_of(out), stderr);
}

#[test]
fn three_columns() {
    let dir = workdir("columns");
    assert_eq!(comm_ok(&dir, &["a", "b"], b""), b"a\n\t\tb\n\t\tc\n\td\n");
    assert_eq!(comm_ok(&dir, &["-1", "a", "b"], b""), b"\tb\n\tc\nd\n");
    assert_eq!(comm_ok(&dir, &["-2", "a", "b"], b""), b"a\n\tb\n\tc\n");
    assert_eq!(comm_ok(&dir, &["-3", "a", "b"], b""), b"a\n\td\n");
    assert_eq!(comm_ok(&dir, &["-12", "a", "b"], b""), b"b\nc\n");
    assert_eq!(comm_ok(&dir, &["-13", "a", "b"], b""), b"d\n");
    assert_eq!(comm_ok(&dir, &["a", "-23", "b"], b""), b"a\n");
    assert_eq!(comm_ok(&dir, &["-123", "a", "b"], b""), b"");
    // 空のファイル・標準入力
    assert_eq!(comm_ok(&dir, &["-", "a"], b""), b"\ta\n\tb\n\tc\n");
    assert_eq!(comm_ok(&dir, &["b", "-"], b"a\nc\n"), b"\ta\nb\n\t\tc\nd\n");
}

#[test]
fn duplicates_and_empty_lines() {
    let dir = workdir("dup");
    std::fs::write(dir.join("x"), b"\n\na\na\nb\n").unwrap();
    std::fs::write(dir.join("y"), b"\na\nb\nb\n").unwrap();
    assert_eq!(
        comm_ok(&dir, &["x", "y"], b""),
        b"\t\t\n\n\t\ta\na\n\t\tb\n\tb\n"
    );
}

#[test]
fn output_delimiter_and_total() {
    let dir = workdir("delim");
    assert_eq!(
        comm_ok(&dir, &["--output-delimiter=::", "a", "b"], b""),
        b"a\n::::b\n::::c\n::d\n"
    );
    // 空文字列なら NUL を区切りにする
    assert_eq!(
        comm_ok(&dir, &["--output-delimiter=", "--total", "a", "b"], b""),
        b"a\n\0\0b\n\0\0c\n\0d\n1\x001\x002\0total\n"
    );
    assert_eq!(
        comm_ok(&dir, &["--total", "-3", "a", "b"], b""),
        b"a\n\td\n1\t1\t2\ttotal\n"
    );
    assert_eq!(
        comm_ok(
            &dir,
            &["--total", "-123", "--output-delimiter=ab", "a", "b"],
            b""
        ),
        b"1ab1ab2abtotal\n"
    );
    // 同じ区切りは何度指定してもよいが、異なる区切りはエラー
    assert_eq!(
        comm_ok(
            &dir,
            &[
                "--output-delimiter=x",
                "--output-delimiter=x",
                "-3",
                "a",
                "b"
            ],
            b""
        ),
        b"a\nxd\n"
    );
    assert_fails(
        &comm_in(
            &dir,
            &["--output-delimiter=", "--output-delimiter=x", "a", "b"],
            b"",
        ),
        b"",
        "comm: multiple output delimiters specified\n",
    );
}

#[test]
fn zero_terminated() {
    let dir = workdir("zero");
    std::fs::write(dir.join("x"), b"a\0b\nc\0d").unwrap();
    std::fs::write(dir.join("y"), b"b\nc\0e\0").unwrap();
    assert_eq!(
        comm_ok(&dir, &["-z", "--total", "x", "y"], b""),
        b"a\0\t\tb\nc\0d\0\te\x002\t1\t1\ttotal\0"
    );
}

#[test]
fn nul_in_lines_compares_as_smallest_byte() {
    let dir = workdir("nul");
    std::fs::write(dir.join("x"), b"a\0\na\0b\n").unwrap();
    std::fs::write(dir.join("y"), b"a\0b\nb\n").unwrap();
    assert_eq!(comm_ok(&dir, &["x", "y"], b""), b"a\0\n\t\ta\0b\n\tb\n");
}

#[test]
fn long_lines_across_buffers() {
    let dir = workdir("long");
    let mut x = vec![b'a'; 1_000_000];
    x.push(b'\n');
    let mut y = x.clone();
    x.extend_from_slice(&[b'b'; 700_000]);
    y.extend_from_slice(&[b'b'; 700_001]);
    y.push(b'\n');
    std::fs::write(dir.join("x"), &x).unwrap();
    let out = comm_ok(&dir, &["-12", "x", "-"], &y);
    assert_eq!(out, &x[..1_000_001]);
    let out = comm_ok(&dir, &["-3", "--total", "x", "-"], &y);
    let mut expected = x[1_000_001..].to_vec();
    expected.extend_from_slice(b"\n\t");
    expected.extend_from_slice(&y[1_000_001..]);
    expected.extend_from_slice(b"1\t1\t1\ttotal\n");
    assert_eq!(out, expected);
}

#[test]
fn check_order() {
    let dir = workdir("order");
    std::fs::write(dir.join("u"), b"b\na\nc\n").unwrap();
    // 対にならない行が見つかった後に並びの崩れを 1 回だけ警告し、終了コード 1
    assert_fails(
        &comm_in(&dir, &["u", "a"], b""),
        b"\ta\n\t\tb\na\n\t\tc\n",
        "comm: file 1 is not in sorted order\ncomm: input is not in sorted order\n",
    );
    // --check-order ではその時点で終了する
    assert_fails(
        &comm_in(&dir, &["--check-order", "u", "a"], b""),
        b"\ta\n\t\tb\n",
        "comm: file 1 is not in sorted order\n",
    );
    // すべての行が対になるなら既定では検査しない
    assert_eq!(comm_ok(&dir, &["u", "u"], b""), b"\t\tb\n\t\ta\n\t\tc\n");
    assert_fails(
        &comm_in(&dir, &["--check-order", "u", "u"], b""),
        b"\t\tb\n",
        "comm: file 1 is not in sorted order\n",
    );
    assert_eq!(
        comm_ok(&dir, &["--nocheck-order", "u", "a"], b""),
        b"\ta\n\t\tb\na\n\t\tc\n"
    );
    // ファイルの終わりで最後の 2 行を検査し直す
    std::fs::write(dir.join("x"), b"b\na\n").unwrap();
    std::fs::write(dir.join("y"), b"b\nz\n").unwrap();
    assert_fails(
        &comm_in(&dir, &["x", "y"], b""),
        b"\t\tb\na\n\tz\n",
        "comm: file 1 is not in sorted order\ncomm: input is not in sorted order\n",
    );
    // 両方のファイルの崩れを警告する
    assert_fails(
        &comm_in(&dir, &["u", "-"], b"c\nb\n"),
        b"b\na\n\t\tc\n\tb\n",
        "comm: file 1 is not in sorted order\ncomm: file 2 is not in sorted order\n\
         comm: input is not in sorted order\n",
    );
}

#[test]
fn both_files_from_stdin() {
    let dir = workdir("stdin");
    // 1 つの標準入力から交互に行を取り出し、最後に 2 回目の fclose が失敗する
    assert_fails(
        &comm_in(&dir, &["--total", "-", "-"], b"1\n2\n3\n4\n5\n"),
        b"1\n\t2\n3\n\t4\n5\n",
        "comm: -: Bad file descriptor\n",
    );
}

#[test]
fn file_errors() {
    let dir = workdir("errors");
    let enoent = fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2));
    assert_fails(
        &comm_in(&dir, &["nonexist", "a"], b""),
        b"",
        &format!("comm: nonexist: {enoent}\n"),
    );
    assert_fails(
        &comm_in(&dir, &["a", "no such"], b""),
        b"",
        &format!("comm: 'no such': {enoent}\n"),
    );
    // FILE1 の最初の行を読んでから FILE2 を開く
    std::fs::create_dir(dir.join("d")).unwrap();
    assert_fails(
        &comm_in(&dir, &["d", "nonexist"], b""),
        b"",
        "comm: d: Is a directory\n",
    );
    assert_fails(
        &comm_in(&dir, &["a", "d"], b""),
        b"",
        "comm: d: Is a directory\n",
    );
}

#[test]
fn usage_errors() {
    let dir = workdir("usage");
    assert_fails(
        &comm_in(&dir, &[], b""),
        b"",
        &format!("comm: missing operand\n{TRY}"),
    );
    assert_fails(
        &comm_in(&dir, &["-3", "a"], b""),
        b"",
        &format!("comm: missing operand after 'a'\n{TRY}"),
    );
    // --output-delimiter は次の引数を値にする
    assert_fails(
        &comm_in(&dir, &["--output-delimiter", "a", "b"], b""),
        b"",
        &format!("comm: missing operand after 'b'\n{TRY}"),
    );
    assert_fails(
        &comm_in(&dir, &["a", "b", "c", "d"], b""),
        b"",
        &format!("comm: extra operand 'c'\n{TRY}"),
    );
    assert_fails(
        &comm_in(&dir, &["-4", "a", "b"], b""),
        b"",
        &format!("comm: invalid option -- '4'\n{TRY}"),
    );
    assert_fails(
        &comm_in(&dir, &["--total=1", "a", "b"], b""),
        b"",
        &format!("comm: option '--total' doesn't allow an argument\n{TRY}"),
    );
}

#[test]
fn posix_environment() {
    let dir = workdir("posix");
    std::fs::write(dir.join("-1"), b"b\n").unwrap();
    // POSIXLY_CORRECT では最初のファイル名より後ろはすべてファイル名
    let out = comm_env(&dir, &["a", "-1"], b"", &[("POSIXLY_CORRECT", "1")]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout, b"a\n\t\tb\nc\n");
    let out = comm_env(&dir, &["a", "-1"], b"", &[]);
    assert_eq!(
        stderr_of(&out),
        format!("comm: missing operand after 'a'\n{TRY}")
    );
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(
        BIN,
        &["--help", "--bogus"],
        "Usage: comm [OPTION]... FILE1 FILE2\n",
    );
    fsh_testutil::assert_version(BIN, &["-1", "a", "--version"], "comm");
}

/// 書き込みエラーが他のエラーと重なった場合は、元のメッセージの後に `write error` を表示する。
#[cfg(target_os = "linux")]
#[test]
fn write_error_after_other_errors() {
    let dir = workdir("full");
    std::fs::write(dir.join("u"), b"b\na\n").unwrap();
    let run = |args: &[&str], stdin: &[u8]| {
        let full = fsh_testutil::dev_full();
        let out = Command::new(BIN)
            .args(args)
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .env_remove("POSIXLY_CORRECT")
            .stdin(Stdio::piped())
            .stdout(full)
            .stderr(Stdio::piped())
            .spawn()
            .and_then(|mut child| {
                child.stdin.take().unwrap().write_all(stdin)?;
                child.wait_with_output()
            })
            .unwrap();
        (out.status.code(), String::from_utf8(out.stderr).unwrap())
    };
    let enospc = fsh_common::io_error_message(&std::io::Error::from_raw_os_error(28));
    assert_eq!(
        run(&["--check-order", "u", "a"], b""),
        (
            Some(1),
            "comm: file 1 is not in sorted order\ncomm: write error\n".into()
        )
    );
    assert_eq!(
        run(&["-", "-"], b"a\nb\n"),
        (
            Some(1),
            "comm: -: Bad file descriptor\ncomm: write error\n".into()
        )
    );
    assert_eq!(
        run(&["u", "a"], b""),
        (
            Some(1),
            format!("comm: file 1 is not in sorted order\ncomm: write error: {enospc}\n")
        )
    );
}

/// 1 行 (`head` の行の後の、改行の無い 100 MiB) を溜めるメモリが足りなければ、それまでの出力を書き出して
/// `memory exhausted` で終わる (GNU の `xalloc_die`)。
#[cfg(target_os = "linux")]
#[test]
fn memory_exhausted() {
    let dir = std::env::temp_dir().join(format!("fsh-comm-memory-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("big"), "head\n").unwrap();
    let f = std::fs::File::options()
        .write(true)
        .open(dir.join("big"))
        .unwrap();
    f.set_len(100 << 20).unwrap();
    std::fs::write(dir.join("small"), "a\n").unwrap();
    // アドレス空間を 64 MiB までに制限する
    let out = Command::new("sh")
        .args(["-c", "ulimit -v 65536; exec \"$0\" \"$@\"", BIN])
        .args(["big", "small"])
        .env("LC_ALL", "C")
        .current_dir(&dir)
        .output()
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "comm: memory exhausted\n"
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "\ta\nhead\n");
    assert_eq!(out.status.code(), Some(1));
}
