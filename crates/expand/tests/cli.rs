//! `expand` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `expand` の出力に合わせている。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_expand");

const SAMPLE: &[u8] = b"a\tb\tc\n  \t x\ty\nab\x08\x08\tz\n";

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。
fn workdir(name: &str) -> PathBuf {
    let dir = fsh_testutil::workdir!(name);
    std::fs::create_dir_all(dir.join("d")).unwrap();
    dir
}

/// 標準入力をパイプで与えて実行する。
fn run_in(dir: &Path, args: &[&str], stdin: &[u8], locale: &str) -> Output {
    let mut child = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", locale)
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
    run_in(Path::new("."), args, stdin, "C")
}

/// 標準入力から読み、標準出力を返す (標準エラーが空で終了コード 0 であることを確認する)。
fn expand(args: &[&str], stdin: &[u8]) -> Vec<u8> {
    let out = run(args, stdin);
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0));
    out.stdout
}

/// 終了コード 1 で終わり、標準エラーが `stderr` であることを確認する。
fn fails(args: &[&str], stderr: &str) {
    let out = run(args, b"a\tb\n");
    assert_eq!(out.status.code(), Some(1), "{args:?}");
    assert_eq!(String::from_utf8_lossy(&out.stderr), stderr, "{args:?}");
}

/// OS のエラーメッセージ (ENOENT / ERROR_FILE_NOT_FOUND はどちらも 2)。
fn not_found() -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2))
}

#[test]
fn default_tabs() {
    // タブは 8 桁ごと、バックスペースは 1 桁戻る
    assert_eq!(
        expand(&[], SAMPLE),
        b"a       b       c\n         x      y\nab\x08\x08        z\n"
    );
    assert_eq!(expand(&[], b""), b"");
    // 改行で終わらない入力
    assert_eq!(expand(&[], b"\tx\t"), b"        x       ");
}

#[test]
fn initial_only() {
    assert_eq!(
        expand(&["-i"], SAMPLE),
        b"a\tb\tc\n         x\ty\nab\x08\x08\tz\n"
    );
    assert_eq!(
        expand(&["--initial", "-t", "2"], b" \t\tx\t\n"),
        b"    x\t\n"
    );
}

#[test]
fn tab_lists() {
    for (args, expected) in [
        (&["-t", "3"][..], &b"a  b  c\n    x y\nab\x08\x08   z\n"[..]),
        (&["-t", "2,5,9"], b"a b  c\n      x  y\nab\x08\x08  z\n"),
        (&["--tabs=2 5\t9"], b"a b  c\n      x  y\nab\x08\x08  z\n"),
        (
            &["-t", "2", "-t", "5,9"],
            b"a b  c\n      x  y\nab\x08\x08  z\n",
        ),
        (&["-t", "2,/6"], b"a b   c\n       x    y\nab\x08\x08  z\n"),
        (&["-t", "3,+4"], b"a  b   c\n    x  y\nab\x08\x08   z\n"),
        (
            &["-t", "/0"],
            b"a       b       c\n         x      y\nab\x08\x08        z\n",
        ),
    ] {
        assert_eq!(expand(args, SAMPLE), expected, "{args:?}");
    }
    // 明示した位置より後ろのタブは空白 1 つになる
    assert_eq!(expand(&["-t", "2,4"], b"\t\t\t\tx\n"), b"      x\n");
}

#[test]
fn obsolete_tab_stops() {
    assert_eq!(
        expand(&["-1,4"], SAMPLE),
        b"a   b c\n     x y\nab\x08\x08 z\n"
    );
    assert_eq!(expand(&["-3"], b"a\tb\n"), b"a  b\n");
    assert_eq!(expand(&["-1", "-2"], b"\t\tx\n"), b"  x\n");
    assert_eq!(expand(&["-i2"], b"\tx\ty\n"), b"  x\ty\n");
}

#[test]
fn multibyte_is_counted_in_bytes() {
    // GNU 9.4 はマルチバイト文字を扱わず、ロケールによらず 1 バイトを 1 桁と数える
    for locale in ["C", "C.UTF-8"] {
        let out = run_in(
            Path::new("."),
            &["-i"],
            "\u{3042}\t\u{3044}\n\u{a0}\tx\n".as_bytes(),
            locale,
        );
        assert_eq!(
            out.stdout,
            "\u{3042}\t\u{3044}\n\u{a0}\tx\n".as_bytes(),
            "{locale}"
        );
        let out = run_in(Path::new("."), &[], "\u{3042}\tx\n".as_bytes(), locale);
        assert_eq!(out.stdout, "\u{3042}     x\n".as_bytes(), "{locale}");
    }
}

#[test]
fn tab_list_errors() {
    for (args, msg) in [
        (&["-t", "0"][..], "expand: tab size cannot be 0\n"),
        (&["-t", "3,2"], "expand: tab sizes must be ascending\n"),
        (
            &["-t", "x"],
            "expand: tab size contains invalid character(s): 'x'\n",
        ),
        (
            &["-4a"],
            "expand: tab size contains invalid character(s): 'a'\n",
        ),
        (
            &["-t", "1+2/3"],
            "expand: '+' specifier not at start of number: '+2/3'\n\
             expand: '/' specifier not at start of number: '/3'\n",
        ),
        (
            &["-t", "/2,/3"],
            "expand: '/' specifier only allowed with the last value\n",
        ),
        (
            &["-t", "+3,/2"],
            "expand: '/' specifier is mutually exclusive with '+'\n",
        ),
        (
            &["-t", "99999999999999999999x"],
            "expand: tab stop is too large '99999999999999999999'\n\
             expand: tab size contains invalid character(s): 'x'\n",
        ),
        (
            &["-t"],
            "expand: option requires an argument -- 't'\n\
             Try 'expand --help' for more information.\n",
        ),
    ] {
        fails(args, msg);
    }
    // UTF-8 ロケールの引用符
    let out = run_in(Path::new("."), &["-t", "x"], b"", "C.UTF-8");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "expand: tab size contains invalid character(s): \u{2018}x\u{2019}\n"
    );
}

#[test]
fn line_too_long() {
    // 桁があふれたら、それまでの出力を書き出してからエラーにする
    let out = run(&["-t", "5,+18446744073709551615"], b"1234567\tb\n");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"1234567");
    assert_eq!(out.stderr, b"expand: input line is too long\n");
}

#[test]
fn files_and_errors() {
    let dir = workdir("files");
    std::fs::write(dir.join("a"), "\tz\n").unwrap();
    std::fs::write(dir.join("nonl"), "abc\tdef").unwrap();
    // 行の状態はファイルをまたいで引き継ぐ
    let out = run_in(&dir, &["nonl", "a", "nofile", "-"], b"\tq", "C");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"abc     def     z\n        q");
    assert_eq!(
        out.stderr,
        format!("expand: nofile: {}\n", not_found()).as_bytes()
    );
    // Windows でも Unix と同じ文言の読み込みエラーにしている
    let out = run_in(&dir, &["a", "d", "nonl"], b"", "C");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"        z\nabc     def");
    assert_eq!(out.stderr, b"expand: d: Is a directory\n".as_slice());
}

#[test]
fn long_lines() {
    // 読み込みバッファより長い行
    let mut input = b"ab\t".repeat(200_000);
    input.push(b'\n');
    let out = expand(&["-t", "4"], &input);
    let mut expected = b"ab  ".repeat(200_000);
    expected.push(b'\n');
    assert!(out == expected);
    // 大きなタブ間隔
    let out = expand(&["-t", "100000"], b"x\ty\n");
    assert_eq!(out.len(), 100_002);
    assert!(out[1..99_999].iter().all(|&b| b == b' '));
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(BIN, &["--help"], "Usage: expand [OPTION]... [FILE]...\n");
    fsh_testutil::assert_version(BIN, &["--version"], "expand");
}

/// 大きな入出力が続いたら、既定の容量のパイプを広げる (`fsh_common::pipegrow`)。
#[cfg(target_os = "linux")]
#[test]
fn large_transfers_grow_the_pipes() {
    let cmd = || {
        let mut cmd = Command::new(BIN);
        cmd.env("LC_ALL", "C");
        cmd
    };
    let input = b"0123456789abcdefghijklmnopqrstuvwxyz\n".repeat(200_000);
    let Some((stdin, stdout, out)) = fsh_testutil::pipe_capacities(cmd(), &input) else {
        return;
    };
    assert_eq!((stdin, stdout), (256 << 10, 256 << 10));
    assert!(out.len() >= input.len());
    // 小さい入力では変えない
    let small = &input[..10_000];
    let got = fsh_testutil::pipe_capacities(cmd(), small).map(|g| (g.0, g.1));
    assert_eq!(got.unwrap_or((64 << 10, 64 << 10)), (64 << 10, 64 << 10));
}

/// 続く空行 (まとめて読み飛ばす) の後でも、桁とタブ位置は行頭から数える。
#[test]
fn blank_line_runs() {
    for n in [0usize, 1, 2, 7, 8, 9, 15, 16, 17, 63, 64, 65, 70_000] {
        let blank = "\n".repeat(n);
        let input = format!("{blank}a\tb\n{blank}\tc\n{blank}abc\n{blank}\t");
        let expected = format!("{blank}a       b\n{blank}        c\n{blank}abc\n{blank}        ");
        assert_eq!(expand(&[], input.as_bytes()), expected.as_bytes(), "n={n}");
    }
}
