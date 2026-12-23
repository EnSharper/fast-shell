//! `tsort` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `tsort` の出力に合わせている。

use fsh_testutil::{stderr_of, workdir};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_tsort");

/// 標準入力をパイプで与えて実行する。
fn run_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    let mut child = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child_stdin = child.stdin.take().unwrap();
    let stdin = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = child_stdin.write_all(&stdin);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

fn run(args: &[&str], stdin: &[u8]) -> Output {
    run_in(Path::new("."), args, stdin)
}

/// 標準入力から読み、標準出力を返す (標準エラーが空で終了コード 0 であることを確認する)。
fn tsort(stdin: &[u8]) -> String {
    let out = run(&[], stdin);
    assert!(out.stderr.is_empty(), "{}", stderr_of(&out));
    assert_eq!(out.status.code(), Some(0));
    String::from_utf8(out.stdout).unwrap()
}

/// 存在しないファイルのエラーの文言 (OS による)。
fn not_found() -> String {
    // ENOENT (Unix) と ERROR_FILE_NOT_FOUND (Windows) はどちらも 2
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2))
}

#[test]
fn basic_order() {
    assert_eq!(tsort(b""), "");
    assert_eq!(tsort(b"a b\nb c\n"), "a\nb\nc\n");
    // 先行する要素の無いものは文字列 (バイト) の順に、後続は追加の逆順に出力する
    assert_eq!(tsort(b"b a\na c\n"), "b\na\nc\n");
    assert_eq!(tsort(b"3 1\n3 2\n1 2\n"), "3\n1\n2\n");
    assert_eq!(tsort(b"a b a c"), "a\nc\nb\n");
    assert_eq!(tsort(b"x x\n"), "x\n");
    assert_eq!(tsort(b"B a A b"), "A\nB\nb\na\n");
}

#[test]
fn delimiters() {
    // 区切りは空白・タブ・改行だけ (CR・VT・FF はトークンの一部)
    assert_eq!(tsort(b"\t a \n\n b\t"), "a\nb\n");
    assert_eq!(tsort(b"a\rb c"), "a\rb\nc\n");
    assert_eq!(tsort(b"a\x0bb c\x0cd"), "a\x0bb\nc\x0cd\n");
}

#[test]
fn nul_truncates_tokens() {
    // NUL より後ろは比較にも出力にも使わない (GNU は C の文字列として扱う)
    assert_eq!(tsort(b"a b\0x a\0y c"), "a\nc\nb\n");
    assert_eq!(tsort(b"\0 x"), "\nx\n");
}

#[test]
fn loops() {
    let out = run(&[], b"a b\nb c\nc a\nd e\n");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stdout.clone()).unwrap(),
        "d\ne\na\nb\nc\n"
    );
    assert_eq!(
        stderr_of(&out),
        "tsort: -: input contains a loop:\ntsort: a\ntsort: b\ntsort: c\n"
    );

    let out = run(&[], b"a b b a c c");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(String::from_utf8(out.stdout.clone()).unwrap(), "c\na\nb\n");
    assert_eq!(
        stderr_of(&out),
        "tsort: -: input contains a loop:\ntsort: a\ntsort: b\n"
    );

    // ループごとに報告する
    let out = run(&[], b"1 2 2 1 3 4 4 3");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stdout.clone()).unwrap(),
        "1\n2\n3\n4\n"
    );
    assert_eq!(
        stderr_of(&out),
        "tsort: -: input contains a loop:\ntsort: 1\ntsort: 2\n\
         tsort: -: input contains a loop:\ntsort: 3\ntsort: 4\n"
    );
}

#[test]
fn odd_number_of_tokens() {
    let out = run(&[], b"a b c");
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert_eq!(
        stderr_of(&out),
        "tsort: -: input contains an odd number of tokens\n"
    );
}

#[test]
fn files() {
    let dir = workdir!("files");
    std::fs::write(dir.join("in"), b"y x\n").unwrap();
    std::fs::write(dir.join("a b"), b"a b\nb a\n").unwrap();
    let out = run_in(&dir, &["in"], b"");
    assert_eq!(String::from_utf8(out.stdout.clone()).unwrap(), "y\nx\n");
    assert_eq!(out.status.code(), Some(0));

    // ファイル名は必要なら引用する
    let out = run_in(&dir, &["a b"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        "tsort: 'a b': input contains a loop:\ntsort: a\ntsort: b\n"
    );

    let out = run_in(&dir, &["-"], b"p q");
    assert_eq!(String::from_utf8(out.stdout.clone()).unwrap(), "p\nq\n");

    let out = run_in(&dir, &["missing"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        format!("tsort: missing: {}\n", not_found())
    );

    std::fs::create_dir(dir.join("sub")).unwrap();
    let out = run_in(&dir, &["sub"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr_of(&out), "tsort: sub: read error: Is a directory\n");
}

#[test]
fn usage_errors() {
    let out = run(&["a", "b"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        "tsort: extra operand 'b'\nTry 'tsort --help' for more information.\n"
    );
    let out = run(&["-x"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        "tsort: invalid option -- 'x'\nTry 'tsort --help' for more information.\n"
    );
    // `--` の後ろはオペランド
    let out = run(&["--", "--help"], b"");
    assert_eq!(stderr_of(&out), format!("tsort: --help: {}\n", not_found()));
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(BIN, &["a", "--he"], "Usage: tsort [OPTION] [FILE]\n");
    fsh_testutil::assert_version(BIN, &["--vers"], "tsort");
}

/// `/dev/full` に書き、終了コードと標準エラーを返す。
#[cfg(target_os = "linux")]
fn run_to_full(args: &[&str], stdin: &[u8]) -> (Option<i32>, String) {
    let full = fsh_testutil::dev_full();
    let mut child = Command::new(BIN)
        .args(args)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(full)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    let out = child.wait_with_output().unwrap();
    (out.status.code(), stderr_of(&out))
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    assert_eq!(
        run_to_full(&["--help"], b""),
        (
            Some(1),
            "tsort: write error: No space left on device\n".to_owned()
        )
    );
    // 書き込みエラーの後もループの報告は続け、最後に書き込みエラーを表示する
    assert_eq!(
        run_to_full(&[], b"a b b a"),
        (
            Some(1),
            "tsort: -: input contains a loop:\ntsort: a\ntsort: b\n\
             tsort: write error: No space left on device\n"
                .to_owned()
        )
    );
}

/// 出力先のパイプが閉じられたら、静かに終了コード 0 で終了する (GNU は SIGPIPE で終了)。
#[cfg(unix)]
#[test]
fn broken_pipe() {
    // 出力がパイプの容量 (64 KiB) を超えるようにし、読み側を閉じる前に書き終わらないようにする
    let input: String = (0..100_000)
        .map(|i| format!("k{i:06} k{:06}\n", i + 1))
        .collect();
    let mut child = Command::new(BIN)
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty(), "{}", stderr_of(&out));
}

/// 1 行 (`head` の行の後の、改行の無い 100 MiB) を溜めるメモリが足りなければ、それまでの出力を書き出して
/// `memory exhausted` で終わる (GNU の `xalloc_die`)。
#[cfg(target_os = "linux")]
#[test]
fn memory_exhausted() {
    let dir = std::env::temp_dir().join(format!("fsh-tsort-memory-{}", std::process::id()));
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
        .args(["big"])
        .env("LC_ALL", "C")
        .current_dir(&dir)
        .output()
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "tsort: memory exhausted\n"
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
    assert_eq!(out.status.code(), Some(1));
}
