//! `unexpand` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `unexpand` の出力に合わせている。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_unexpand");

const SAMPLE: &[u8] = b"        a       b        c\nabcdefg  x\n       \tz\n a  b   c\n";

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
fn unexpand(args: &[&str], stdin: &[u8]) -> Vec<u8> {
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
    let out = run(args, b"        a\n");
    assert_eq!(out.status.code(), Some(1), "{args:?}");
    assert_eq!(String::from_utf8_lossy(&out.stderr), stderr, "{args:?}");
}

/// OS のエラーメッセージ (ENOENT / ERROR_FILE_NOT_FOUND はどちらも 2)。
fn not_found() -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2))
}

#[test]
fn leading_blanks_only() {
    assert_eq!(
        unexpand(&[], SAMPLE),
        b"\ta       b        c\nabcdefg  x\n\tz\n a  b   c\n"
    );
    assert_eq!(unexpand(&[], b""), b"");
    // 改行で終わらない入力の末尾の空白
    assert_eq!(unexpand(&[], b"         "), b"\t ");
    assert_eq!(unexpand(&[], b"        "), b"\t");
}

#[test]
fn all_blanks() {
    let expected = b"\ta\tb\t c\nabcdefg\t x\n\tz\n a  b\tc\n";
    assert_eq!(unexpand(&["-a"], SAMPLE), expected);
    assert_eq!(unexpand(&["--all"], SAMPLE), expected);
    // バックスペースは 1 桁戻り、直前の空白の扱いを打ち切る
    assert_eq!(
        unexpand(&["-a"], b"ab\x08\x08       x\n"),
        b"ab\x08\x08       x\n"
    );
}

#[test]
fn tab_lists() {
    for (args, expected) in [
        // -t は -a も有効にする
        (
            &["-t", "4"][..],
            &b"\t\ta\t\tb\t\t c\nabcdefg\t x\n\t\tz\n a\tb\tc\n"[..],
        ),
        // --first-only は -a を打ち消す
        (
            &["-t", "4", "--first-only"],
            b"\t\ta       b        c\nabcdefg  x\n\t\tz\n a  b   c\n",
        ),
        (
            &["-a", "-t", "2,/6"],
            b"\t\t  a\t    b\t\t c\nabcdefg  x\n\t\t\tz\n a  b\t  c\n",
        ),
        (
            &["-t", "3,+4"],
            b"\t\t a\t\t b\t\t  c\nabcdefg  x\n\t\t\tz\n a\t b\t c\n",
        ),
        // 明示した位置より後ろの空白は変換しない
        (
            &["-t", "2,5"],
            b"\t\t   a       b        c\nabcdefg  x\n\t\t  \tz\n a  b   c\n",
        ),
    ] {
        assert_eq!(unexpand(args, SAMPLE), expected, "{args:?}");
    }
}

#[test]
fn obsolete_tab_stops() {
    // 旧形式の指定は -a を有効にしない
    assert_eq!(
        unexpand(&["-4"], SAMPLE),
        b"\t\ta       b        c\nabcdefg  x\n\t\tz\n a  b   c\n"
    );
    // 数字は別の要素でもつなげる
    assert_eq!(unexpand(&["-1", "-2"], &[b' '; 13]), b"\t ");
    assert_eq!(unexpand(&["-3,5"], b"     x\n"), b"\t\tx\n");
}

#[test]
fn multibyte_is_counted_in_bytes() {
    // GNU 9.4 はマルチバイト文字を扱わず、ロケールによらず 1 バイトを 1 桁と数える。
    // U+00A0 なども空白ではない
    for locale in ["C", "C.UTF-8"] {
        let out = run_in(
            Path::new("."),
            &["-a"],
            "\u{3042}     x\n\u{a0}      y\n".as_bytes(),
            locale,
        );
        assert_eq!(
            out.stdout,
            "\u{3042}\tx\n\u{a0}\ty\n".as_bytes(),
            "{locale}"
        );
    }
}

#[test]
fn tab_list_errors() {
    for (args, msg) in [
        (&["-t", "0"][..], "unexpand: tab size cannot be 0\n"),
        (&["-5,3"], "unexpand: tab sizes must be ascending\n"),
        (
            &["-99999999999999999999"],
            "unexpand: tab stop value is too large\n",
        ),
        (
            &["-t", "1/2"],
            "unexpand: '/' specifier not at start of number: '/2'\n",
        ),
        (
            &["-i"],
            "unexpand: invalid option -- 'i'\n\
             Try 'unexpand --help' for more information.\n",
        ),
    ] {
        fails(args, msg);
    }
}

#[test]
fn line_too_long() {
    // 桁があふれたら、それまでの出力を書き出してからエラーにする (溜めた空白は書かない)
    let out = run(&["-t", "1,/18446744073709551615"], b"\t\t  x\n");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"\t\t");
    assert_eq!(out.stderr, b"unexpand: input line is too long\n");
}

#[test]
fn memory_exhausted() {
    // GNU と同じく、空白を溜めるバッファをタブの間隔の大きさで確保する。
    // 32 ビット環境では、間隔が SIZE_MAX を超えるため先に別のエラーになる
    let out = run(&["-t", "9223372036854775808"], b"x\n");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"");
    let expected: &[u8] = if cfg!(target_pointer_width = "64") {
        b"unexpand: memory exhausted\n"
    } else {
        b"unexpand: tabs are too far apart\n"
    };
    assert_eq!(out.stderr, expected);
}

#[test]
fn files_and_errors() {
    let dir = workdir("files");
    std::fs::write(dir.join("a"), "   z\n").unwrap();
    std::fs::write(dir.join("nonl"), "abc     ").unwrap();
    // 行の状態はファイルをまたいで引き継ぐ
    let out = run_in(&dir, &["-a", "nonl", "a", "nofile", "-"], b"        q", "C");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"abc\t   z\n\tq");
    assert_eq!(
        out.stderr,
        format!("unexpand: nofile: {}\n", not_found()).as_bytes()
    );
    // Windows でも Unix と同じ文言の読み込みエラーにしている
    let out = run_in(&dir, &["a", "d", "nonl"], b"", "C");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"   z\nabc     ");
    assert_eq!(out.stderr, b"unexpand: d: Is a directory\n".as_slice());
}

#[test]
fn long_lines() {
    // 読み込みバッファより長い行
    let mut input = b"ab      ".repeat(200_000);
    input.push(b'\n');
    let out = unexpand(&["-a"], &input);
    let mut expected = b"ab\t".repeat(200_000);
    expected.push(b'\n');
    assert!(out == expected);
    // 大きなタブ間隔
    let mut input = vec![b' '; 100_001];
    input.push(b'x');
    assert_eq!(unexpand(&["-t", "100000"], &input), b"\t x");
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(BIN, &["--help"], "Usage: unexpand [OPTION]... [FILE]...\n");
    fsh_testutil::assert_version(BIN, &["--version"], "unexpand");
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
    // 空白の無い行はまとめて書くので、出力のパイプも広げる
    assert_eq!((stdin, stdout), (256 << 10, 256 << 10));
    assert!(out.len() >= input.len());
    // 小さい入力では変えない
    let small = &input[..10_000];
    let got = fsh_testutil::pipe_capacities(cmd(), small).map(|g| (g.0, g.1));
    assert_eq!(got.unwrap_or((64 << 10, 64 << 10)), (64 << 10, 64 << 10));
}
