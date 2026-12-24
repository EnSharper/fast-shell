//! `fold` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `fold` の出力に合わせている。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_fold");

const SAMPLE: &[u8] = b"hello world foo\n\tab\tcd ef\nabc\x08defgh\rijklmn\n";

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。
fn workdir(name: &str) -> PathBuf {
    let dir = fsh_testutil::workdir!(name);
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
fn fold(args: &[&str], stdin: &[u8]) -> Vec<u8> {
    let out = run(Path::new("."), args, stdin);
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0));
    out.stdout
}

/// OS のエラーメッセージ (ENOENT / ERROR_FILE_NOT_FOUND はどちらも 2)。
fn not_found() -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2))
}

#[test]
fn columns() {
    // タブは 8 桁ごと、バックスペースは 1 桁戻り、CR は行頭に戻る
    assert_eq!(
        fold(&["-w", "5"], SAMPLE),
        b"hello\n worl\nd foo\n\t\nab\n\t\ncd ef\nabc\x08def\ngh\rijklm\nn\n"
    );
    // 幅を超える行頭のタブはそのまま 1 行にする
    assert_eq!(fold(&["-w", "5"], b"\t\tx\n"), b"\t\n\t\nx\n");
    // 既定は 80 桁
    let line = [b'a'; 100];
    assert_eq!(fold(&[], &line), [&line[..80], b"\n", &line[80..]].concat());
}

#[test]
fn bytes() {
    assert_eq!(
        fold(&["-b", "-w", "5"], SAMPLE),
        b"hello\n worl\nd foo\n\tab\tc\nd ef\nabc\x08d\nefgh\r\nijklm\nn\n"
    );
}

#[test]
fn spaces() {
    assert_eq!(
        fold(&["-s", "-w", "5"], SAMPLE),
        b"hello\n \nworld\n foo\n\t\nab\n\t\ncd ef\nabc\x08def\ngh\rijklm\nn\n"
    );
    assert_eq!(
        fold(&["-s", "-w", "4"], SAMPLE),
        b"hell\no \nworl\nd \nfoo\n\t\nab\n\t\ncd \nef\nabc\x08de\nfgh\rijkl\nmn\n"
    );
    assert_eq!(
        fold(&["-s", "-w", "1"], b"aaa bbb ccc\n"),
        b"a\na\na\n \nb\nb\nb\n \nc\nc\nc\n"
    );
}

#[test]
fn multibyte_is_counted_in_bytes() {
    // GNU 9.4 はマルチバイト文字を扱わず、ロケールによらず 1 バイトを 1 桁と数える
    for locale in ["C", "C.UTF-8"] {
        let mut child = Command::new(BIN)
            .args(["-w", "4"])
            .env("LC_ALL", locale)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all("\u{3042}\u{3044}\n".as_bytes()).unwrap();
        drop(stdin);
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.stdout, b"\xe3\x81\x82\xe3\n\x81\x84\n", "{locale}");
    }
}

#[test]
fn obsolete_width_option() {
    assert_eq!(fold(&["-3"], b"abcdefghij"), b"abc\ndef\nghi\nj");
    assert_eq!(fold(&["-s3"], b"ab cd"), b"ab \ncd");
    assert_eq!(
        fold(&["-w", "2", "-12"], b"abcdefghijklmn"),
        b"abcdefghijkl\nmn"
    );
}

#[test]
fn width_errors() {
    for (args, msg) in [
        (
            &["-w", "0"][..],
            "fold: invalid number of columns: '0': Numerical result out of range\n",
        ),
        (&["-w", "x"][..], "fold: invalid number of columns: 'x'\n"),
        (&["-1s"][..], "fold: invalid number of columns: '1s'\n"),
        (
            &["-w", "99999999999999999999"][..],
            "fold: invalid number of columns: '99999999999999999999': \
             Value too large for defined data type\n",
        ),
    ] {
        let out = run(Path::new("."), args, b"");
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert_eq!(String::from_utf8(out.stderr).unwrap(), msg);
    }
    let out = run(Path::new("."), &["-w"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "fold: option requires an argument -- 'w'\nTry 'fold --help' for more information.\n"
    );
}

#[test]
fn files_and_errors() {
    let dir = workdir("files");
    std::fs::write(dir.join("a"), "abcdef\n").unwrap();
    std::fs::write(dir.join("nonl"), "xyz").unwrap();
    // ファイルごとに桁を数え直す (行末の無いファイルに改行は付けない)
    let out = run(&dir, &["-w", "4", "nonl", "a", "nofile", "-"], b"stdin!");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"xyzabcd\nef\nstdi\nn!");
    assert_eq!(
        out.stderr,
        format!("fold: nofile: {}\n", not_found()).as_bytes()
    );
    // Windows でも Unix と同じ文言の読み込みエラーにしている
    let out = run(&dir, &["a", "d", "nonl"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"abcdef\nxyz");
    assert_eq!(out.stderr, b"fold: d: Is a directory\n".as_slice());
}

#[test]
fn long_lines() {
    // 改行の無い長い行 (読み込みバッファより長い) と、桁が増えない長い行
    let line = vec![b'x'; 1 << 20];
    let out = fold(&["-w", "1000"], &line);
    let expected: Vec<u8> = line.chunks(1000).collect::<Vec<_>>().join(&b'\n');
    assert!(out == expected);
    let spin: Vec<u8> = b"ab\r".repeat(400_000);
    assert!(fold(&["-w", "3"], &spin) == spin);
    let words: Vec<u8> = b"word ".repeat(200_000);
    let out = fold(&["-s", "-w", "12"], &words);
    // 最後の行は改行で終わらない
    assert!(out == [&b"word word \n".repeat(99_999)[..], b"word word "].concat());
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(BIN, &["--help"], "Usage: fold [OPTION]... [FILE]...\n");
    fsh_testutil::assert_version(BIN, &["--version"], "fold");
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

/// 続くタブの桁の数え方 (まとめて進める) を、1 バイトずつ数えた結果と比べる。
#[test]
fn tab_runs() {
    let mut input = Vec::new();
    for n in [1usize, 2, 3, 9, 10, 11, 64, 200] {
        for before in [
            "", "a", "abcdefg", "abcdefgh", "abc\x08", "\x08", "\t\x08", "ab\r",
        ] {
            input.extend_from_slice(before.as_bytes());
            input.resize(input.len() + n, b'\t');
            input.extend_from_slice(b"x\n");
        }
    }
    input.resize(input.len() + 200_000, b'\t');
    for width in [1usize, 7, 8, 9, 16, 23, 80] {
        let mut expected = Vec::new();
        let (mut column, mut empty) = (0, true);
        for &b in &input {
            let step = |column: usize| match b {
                b'\t' => column + 8 - column % 8,
                b'\x08' => column.saturating_sub(1),
                b'\r' => 0,
                _ => column + 1,
            };
            if b == b'\n' {
                (column, empty) = (0, true);
            } else {
                if step(column) > width && !empty {
                    expected.push(b'\n');
                    column = 0;
                }
                (column, empty) = (step(column), false);
            }
            expected.push(b);
        }
        let width = width.to_string();
        assert!(fold(&["-w", &width], &input) == expected, "width={width}");
    }
    // `-b` ではタブも 1 桁
    let tabs = [b'\t'; 100];
    for width in [1usize, 7, 8, 9, 80] {
        let expected: Vec<&[u8]> = tabs.chunks(width).collect();
        assert_eq!(
            fold(&["-b", "-w", &width.to_string()], &tabs),
            expected.join(&b'\n'),
            "width={width}"
        );
    }
}
