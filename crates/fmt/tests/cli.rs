//! `fmt` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `fmt` の出力に合わせている。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_fmt");

const SAMPLE: &[u8] = b"one two three four five six seven eight nine ten eleven twelve.  \
Thirteen fourteen fifteen.\n  indented para here\n  and more of it\n";

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。
fn workdir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("fmt-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("d")).unwrap();
    dir
}

/// 標準入力をパイプで与えて実行する。
fn run(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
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

/// 標準入力から読み、標準出力を返す (標準エラーが空で終了コード 0 であることを確認する)。
fn fmt(args: &[&str], stdin: &[u8]) -> Vec<u8> {
    let out = run(Path::new("."), args, stdin);
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0));
    out.stdout
}

/// 失敗する実行の標準エラーを返す (終了コード 1 と標準出力が空であることを確認する)。
fn fail(args: &[&str]) -> String {
    let out = run(Path::new("."), args, b"");
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    String::from_utf8(out.stderr).unwrap()
}

/// OS のエラーメッセージ (ENOENT / ERROR_FILE_NOT_FOUND はどちらも 2)。
fn not_found() -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2))
}

#[test]
fn fill_paragraphs() {
    assert_eq!(
        fmt(&["-w", "30"], SAMPLE),
        b"one two three four five six\nseven eight nine ten eleven\n\
twelve.  Thirteen fourteen\nfifteen.\n  indented para here and more\n  of it\n"
    );
    // 旧形式の幅
    assert_eq!(fmt(&["-30"], SAMPLE), fmt(&["-w", "30"], SAMPLE));
    // 既定 (幅 75) なら 1 行に収まる
    assert_eq!(fmt(&[], b"a b\nc d\n\n\ne\n"), b"a b c d\n\n\ne\n".to_vec());
}

#[test]
fn spacing() {
    // 文末の後の 2 つの空白は保ち、行末の文末は 2 つにする
    assert_eq!(fmt(&[], b"a  b.  c\td\n"), b"a  b.  c\td\n");
    assert_eq!(fmt(&["-u"], b"a  b.  c\td\n"), b"a b.  c d\n");
    assert_eq!(fmt(&[], b"end.\nnext\n"), b"end.  next\n");
    // 改行で終わらない入力にも改行を付ける
    assert_eq!(fmt(&[], b"no newline"), b"no newline\n");
    assert_eq!(fmt(&[], b""), b"");
}

#[test]
fn indentation_modes() {
    let input = b"  first line of\nsecond line here\nthird\n";
    assert_eq!(
        fmt(&["-c", "-w", "15"], input),
        b"  first line\nof second line\nhere third\n"
    );
    assert_eq!(
        fmt(&["-t", "-w", "15"], input),
        b"  first line\nof second line\nhere third\n"
    );
    // 既定ではインデントが変わると段落が分かれる
    assert_eq!(
        fmt(&["-w", "15"], input),
        b"  first\n  line of\nsecond line\nhere third\n"
    );
    assert_eq!(
        fmt(&["-s", "-w", "10"], b"one two three four five six\n"),
        b"one two\nthree\nfour\nfive six\n"
    );
    // 入力にタブがあれば、出力のインデントもタブにする
    assert_eq!(
        fmt(&["-w", "20"], b"\tTab indented words go here and wrap\n"),
        b"\tTab\n\tindented\n\twords\n\tgo here\n\tand wrap\n"
    );
}

#[test]
fn prefix() {
    assert_eq!(
        fmt(
            &["-p", ">", "-w", "12"],
            b"> quoted text\n> more quoted text here\nplain\n"
        ),
        b"> quoted\n> text more\n> quoted\n> text here\nplain\n"
    );
    // GNU のテスト (tests/fmt/base.pl)
    assert_eq!(
        fmt(&["-p", ">"], b" 1\n  2\n\t3\n\t\t4\n> quoted\n> text\n"),
        b" 1\n  2\n\t3\n\t\t4\n> quoted text\n"
    );
    assert_eq!(fmt(&["-p", ">"], b">\n"), b">\n");
    assert_eq!(fmt(&["-p", "foo"], b"fo\n"), b"fo\n");
    assert_eq!(
        fmt(&["-p", "\u{e7}"], "\u{e7}a\n\u{e7}b\n".as_bytes()),
        "\u{e7}a b\n".as_bytes()
    );
    assert_eq!(fmt(&["-p", "x"], b"x"), b"x\n");
}

#[test]
fn long_paragraphs() {
    // 語数 (1000) と文字数 (5000) の上限を超える段落も GNU と同じ位置で書き出す
    let words: Vec<String> = (0..3000).map(|i| format!("w{}", i % 97)).collect();
    let input = words.join(" ") + "\n";
    let out = fmt(&[], input.as_bytes());
    let lines: Vec<&[u8]> = out.split(|&b| b == b'\n').collect();
    assert!(lines.iter().all(|l| l.len() <= 75));
    let rejoined: Vec<&[u8]> = out
        .split(|&b| b == b' ' || b == b'\n')
        .filter(|w| !w.is_empty())
        .collect();
    assert_eq!(rejoined.len(), 3000);
    // 1 語が 5000 バイトを超える場合は、読んだ部分を 5000 バイトごとにそのまま書き出す
    let long = "x".repeat(12000);
    assert_eq!(
        fmt(&[], format!("  {long} y\n").as_bytes()),
        format!("{}  {}\n  y\n", &long[..10000], &long[10000..]).as_bytes()
    );
}

#[test]
fn nul_and_control_bytes() {
    assert_eq!(fmt(&[], b"abc\0. def\n"), b"abc\0. def\n");
    assert_eq!(fmt(&["-w", "3"], b"a\rb c\n"), b"a\n\rb\nc\n");
}

#[test]
fn files_and_errors() {
    let dir = workdir("files");
    std::fs::write(dir.join("a"), b"x\ny\n").unwrap();
    let out = run(&dir, &["a", "missing", "-", "d"], b"z\n");
    assert_eq!(out.stdout, b"x y\nz\n");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        format!(
            "fmt: cannot open 'missing' for reading: {}\nfmt: read error\n",
            not_found()
        )
    );
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn argument_errors() {
    assert_eq!(
        fail(&["-w", "2501"]),
        "fmt: invalid width: '2501': Numerical result out of range\n"
    );
    assert_eq!(fail(&["-72x"]), "fmt: invalid width: '72x'\n");
    assert_eq!(
        fail(&["-w", "2147483647"]),
        "fmt: invalid width: '2147483647': Value too large for defined data type\n"
    );
    assert_eq!(
        fail(&["-g", "76"]),
        "fmt: invalid width: '76': Numerical result out of range\n"
    );
    assert_eq!(
        fail(&["-c", "-72"]),
        "fmt: invalid option -- 7; -WIDTH is recognized only when it is the first\n\
         option; use -w N instead\nTry 'fmt --help' for more information.\n"
    );
    assert_eq!(
        fail(&["-x"]),
        "fmt: invalid option -- 'x'\nTry 'fmt --help' for more information.\n"
    );
    assert_eq!(
        fail(&["-w"]),
        "fmt: option requires an argument -- 'w'\nTry 'fmt --help' for more information.\n"
    );
}

#[test]
fn help_and_version() {
    let help = fmt(&["--help"], b"");
    assert!(help.starts_with(b"Usage: fmt [-WIDTH] [OPTION]... [FILE]...\n"));
    let version = fmt(&["--version"], b"");
    assert!(version.starts_with(b"fmt (fast-shell) "));
}
