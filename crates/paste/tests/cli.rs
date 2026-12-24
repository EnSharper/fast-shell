//! `paste` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `paste` の出力に合わせている。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_paste");

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。`a` `b` `nonl` `empty` `z` と
/// ディレクトリ `d` を置く。
fn workdir(name: &str) -> PathBuf {
    let dir = fsh_testutil::workdir!(name);
    std::fs::create_dir_all(dir.join("d")).unwrap();
    std::fs::write(dir.join("a"), "1\n2\n3\n").unwrap();
    std::fs::write(dir.join("b"), "x\ny\n").unwrap();
    std::fs::write(dir.join("nonl"), "p\nq").unwrap();
    std::fs::write(dir.join("empty"), "").unwrap();
    std::fs::write(dir.join("z"), "z1\0z2\0z3").unwrap();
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

/// 標準出力を返す (標準エラーが空で終了コード 0 であることを確認する)。
fn ok(dir: &Path, args: &[&str], stdin: &[u8]) -> Vec<u8> {
    let out = run(dir, args, stdin);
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
fn parallel() {
    let dir = workdir("parallel");
    assert_eq!(
        ok(&dir, &["a", "b", "nonl"], b""),
        b"1\tx\tp\n2\ty\tq\n3\t\t\n"
    );
    assert_eq!(ok(&dir, &["b", "a"], b""), b"x\t1\ny\t2\n\t3\n");
    assert_eq!(ok(&dir, &["a", "empty"], b""), b"1\t\n2\t\n3\t\n");
    assert_eq!(ok(&dir, &["empty", "empty"], b""), b"");
    // 最後のファイルの行末が無くても改行を付ける
    assert_eq!(ok(&dir, &["nonl"], b""), b"p\nq\n");
}

#[test]
fn delimiters() {
    let dir = workdir("delimiters");
    // 区切りは順に繰り返して使い、行ごとに最初から使う
    assert_eq!(
        ok(&dir, &["-d", ":,", "a", "b", "a"], b""),
        b"1:x,1\n2:y,2\n3:,3\n"
    );
    assert_eq!(ok(&dir, &["-d", "", "a", "b"], b""), b"1x\n2y\n3\n");
    assert_eq!(ok(&dir, &["-d", r"\0", "a", "b"], b""), b"1x\n2y\n3\n");
    assert_eq!(
        ok(&dir, &["-d", r"\n\t\\\b\f\r\v\q", "a", "b", "a"], b""),
        b"1\nx\t1\n2\ny\t2\n3\n\t3\n"
    );
    // バイト単位で使う (GNU 9.4 はマルチバイト文字を区別しない)
    assert_eq!(
        ok(&dir, &["-d", "\u{3042}", "a", "b", "a", "b"], b""),
        b"1\xe3x\x811\x82x\n2\xe3y\x812\x82y\n3\xe3\x813\x82\n"
    );
}

#[test]
fn unescaped_backslash() {
    let dir = workdir("backslash");
    for (arg, shown) in [
        (r"a\", r"a\"),
        (r"\\\", r"\\\"),
        (r"a:b\", r#""a:b\\""#),
        ("\t\\", r#""\t\\""#),
    ] {
        let out = run(&dir, &["-d", arg, "nofile"], b"");
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert_eq!(
            String::from_utf8(out.stderr).unwrap(),
            format!("paste: delimiter list ends with an unescaped backslash: {shown}\n")
        );
    }
}

#[test]
fn serial() {
    let dir = workdir("serial");
    assert_eq!(
        ok(&dir, &["-s", "a", "nonl", "empty"], b""),
        b"1\t2\t3\np\tq\n\n"
    );
    assert_eq!(ok(&dir, &["-s", "-d", r"\t\0", "a"], b""), b"1\t23\n");
    assert_eq!(
        ok(&dir, &["-s", "-d", ",;", "a", "a"], b""),
        b"1,2;3\n1,2;3\n"
    );
    // 空行も 1 行として区切りに置き換える
    assert_eq!(ok(&dir, &["-s", "-d", "ab"], b"x\n\n\ny"), b"xabay\n");
    assert_eq!(ok(&dir, &["-s", "-", "-"], b"x"), b"x\n\n");
}

#[test]
fn zero_terminated() {
    let dir = workdir("zero");
    assert_eq!(
        ok(&dir, &["-z", "z", "a"], b""),
        b"z1\t1\n2\n3\n\0z2\t\0z3\t\0"
    );
    assert_eq!(ok(&dir, &["-sz", "z"], b""), b"z1\tz2\tz3\0");
}

#[test]
fn stdin_shared_between_operands() {
    let dir = workdir("stdin");
    assert_eq!(
        ok(&dir, &["-", "-"], b"1\n2\n3\n4\n5"),
        b"1\t2\n3\t4\n5\t\n"
    );
    assert_eq!(
        ok(&dir, &["-", "a", "-"], b"1\n2\n3\n4\n5\n"),
        b"1\t1\t2\n3\t2\t4\n5\t3\t\n"
    );
    assert_eq!(ok(&dir, &[], b"in\n"), b"in\n");
}

#[test]
fn missing_file_is_fatal_in_parallel_mode() {
    let dir = workdir("missing");
    let out = run(&dir, &["a", "nofile", "b"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert_eq!(
        out.stderr,
        format!("paste: nofile: {}\n", not_found()).as_bytes()
    );
    // -s ではファイルごとに報告して続ける
    let out = run(&dir, &["-s", "a", "nofile", "b"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"1\t2\t3\nx\ty\n");
    assert_eq!(
        out.stderr,
        format!("paste: nofile: {}\n", not_found()).as_bytes()
    );
}

// Windows でも Unix と同じ文言の読み込みエラーにしている
#[test]
fn directory_is_read_error() {
    let dir = workdir("directory");
    let out = run(&dir, &["a", "d", "b"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"1\t\tx\n2\t\ty\n3\t\t\n");
    assert_eq!(out.stderr, b"paste: d: Is a directory\n".as_slice());
    let out = run(&dir, &["-s", "a", "d", "b"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"1\t2\t3\n\nx\ty\n");
    assert_eq!(out.stderr, b"paste: d: Is a directory\n".as_slice());
}

#[test]
fn long_lines() {
    let dir = workdir("long");
    let line = vec![b'L'; 1 << 20];
    std::fs::write(dir.join("long"), [&line[..], b"\n", &line[..]].concat()).unwrap();
    let out = ok(&dir, &["long", "a"], b"");
    let expected = [&line[..], b"\t1\n", &line[..], b"\t2\n\t3\n"].concat();
    assert!(out == expected);
    let out = ok(&dir, &["-s", "-d", "+", "long"], b"");
    assert!(out == [&line[..], b"+", &line[..], b"\n"].concat());
}

#[test]
fn usage_errors() {
    let dir = workdir("usage");
    let out = run(&dir, &["-x"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "paste: invalid option -- 'x'\nTry 'paste --help' for more information.\n"
    );
    let out = run(&dir, &["--delimiters"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "paste: option '--delimiters' requires an argument\n\
         Try 'paste --help' for more information.\n"
    );
    fsh_testutil::assert_help(
        env!("CARGO_BIN_EXE_paste"),
        &["--help"],
        "Usage: paste [OPTION]... [FILE]...\n",
    );
    fsh_testutil::assert_version(env!("CARGO_BIN_EXE_paste"), &["--version"], "paste");
}

/// 短い行・長い行・空の行を混ぜた `n` 行 (改行でつないだときに行の数が変わらないように、
/// 最後の行は空にしない)。
fn mixed_lines(n: usize, seed: usize) -> Vec<Vec<u8>> {
    (0..n)
        .map(|i| {
            let k = i * 7 + seed;
            let len = match k % 11 {
                _ if i + 1 == n => 1,
                0 => 100,
                1 => 31 + k % 3,
                r => r % 4,
            };
            vec![b'a' + (k % 26) as u8; len]
        })
        .collect()
}

/// `columns` を、間に `ends` の区切り (`None` は無し) を入れて並べた結果。
fn expected(columns: &[&[Vec<u8>]], ends: &[Option<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for row in 0..columns.iter().map(|c| c.len()).max().unwrap() {
        for (column, end) in columns.iter().zip(ends.iter().chain([&None])) {
            out.extend_from_slice(column.get(row).map_or(&[], Vec::as_slice));
            out.extend(end);
        }
        out.push(b'\n');
    }
    out
}

#[test]
fn many_lines_of_various_lengths() {
    let dir = workdir("many");
    // 読み込みのバッファ (256 KiB) を超える量にする
    let (a, b) = (mixed_lines(60_000, 0), mixed_lines(59_000, 5));
    std::fs::write(dir.join("big1"), a.join(&b'\n')).unwrap();
    std::fs::write(dir.join("big2"), b.join(&b'\n')).unwrap();
    let stdin = a.join(&b'\n');
    for (delims, first) in [("\t", Some(b'\t')), ("\\0", None)] {
        assert!(
            ok(&dir, &["-d", delims, "big1", "big2"], b"") == expected(&[&a, &b], &[first]),
            "{delims:?}"
        );
    }
    // 同じ入力から 3 行ずつ
    let columns: [Vec<Vec<u8>>; 3] =
        std::array::from_fn(|k| a.iter().skip(k).step_by(3).cloned().collect());
    let columns = [&columns[0][..], &columns[1], &columns[2]];
    for (delims, ends) in [
        ("ab", [Some(b'a'), Some(b'b')]),
        ("a\\0", [Some(b'a'), None]),
        ("\\n,", [Some(b'\n'), Some(b',')]),
    ] {
        assert!(
            ok(&dir, &["-d", delims, "-", "-", "-"], &stdin) == expected(&columns, &ends),
            "{delims:?}"
        );
    }
    // 1 行につなげる
    for (delims, list) in [
        ("ab", [Some(b'a'), Some(b'b')]),
        ("a\\0", [Some(b'a'), None]),
    ] {
        let mut want = Vec::new();
        for (i, line) in a.iter().enumerate() {
            want.extend_from_slice(line);
            want.extend(if i + 1 == a.len() {
                Some(b'\n')
            } else {
                list[i % 2]
            });
        }
        assert!(
            ok(&dir, &["-s", "-d", delims, "big1"], b"") == want,
            "{delims:?}"
        );
    }
}

#[test]
fn single_input_with_incomplete_last_row() {
    let dir = workdir("single-input");
    for (stdin, want) in [
        (&b""[..], &b""[..]),
        (b"1", b"1,,\n"),
        (b"1\n", b"1,,\n"),
        (b"1\n2", b"1,2,\n"),
        (b"1\n2\n3", b"1,2,3\n"),
        (b"1\n2\n3\n", b"1,2,3\n"),
        (b"\n\n\n\n", b",,\n,,\n"),
    ] {
        assert_eq!(ok(&dir, &["-d", ",", "-", "-", "-"], stdin), want);
    }
}

/// 大きな入力が続いたら、既定の容量のパイプを広げる (`fsh_common::pipegrow`)。小さい入力では変えない。
#[cfg(target_os = "linux")]
#[test]
fn large_input_grows_the_pipe() {
    let input = b"0123456789abcdef\n".repeat(300_000);
    for args in [&["-s"][..], &["-", "-"]] {
        for (input, expected) in [(&input[..], 256 << 10), (&input[..17_000], 64 << 10)] {
            let mut cmd = Command::new(BIN);
            cmd.args(args).env("LC_ALL", "C");
            let Some((stdin, _, _)) = fsh_testutil::pipe_capacities(cmd, input) else {
                return;
            };
            assert_eq!(stdin, expected, "{args:?} {}", input.len());
        }
    }
}

/// 2 つの入力の、空行・短い行・長い行が混ざった並び (短い行の組はまとめて並べる)。
#[test]
fn two_files_with_short_and_long_lines() {
    let dir = workdir("two-files-short-long");
    // 長さの違う行を違う周期で並べ、行数も変える
    let lines = |count: usize, lens: &[usize], c: &str| -> Vec<String> {
        (0..count).map(|i| c.repeat(lens[i % lens.len()])).collect()
    };
    let a = lines(40_000, &[0, 0, 1, 5, 31, 32, 33, 0, 100], "a");
    let b = lines(30_001, &[0, 1, 32, 0, 0, 3, 33], "b");
    std::fs::write(dir.join("a"), a.join("\n")).expect("書き込み");
    std::fs::write(dir.join("b"), b.join("\n") + "\n").expect("書き込み");
    let expected = |a: &[String], b: &[String], delim: &str| -> String {
        (0..a.len().max(b.len()))
            .map(|i| {
                let get = |v: &[String]| v.get(i).cloned().unwrap_or_default();
                format!("{}{delim}{}\n", get(a), get(b))
            })
            .collect()
    };
    assert!(ok(&dir, &["a", "b"], b"") == expected(&a, &b, "\t").as_bytes());
    assert!(ok(&dir, &["b", "a"], b"") == expected(&b, &a, "\t").as_bytes());
    assert!(ok(&dir, &["-d", ",", "a", "a"], b"") == expected(&a, &a, ",").as_bytes());
    assert!(ok(&dir, &["-d", "\\0", "a", "b"], b"") == expected(&a, &b, "").as_bytes());
}
