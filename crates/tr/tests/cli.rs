//! `tr` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `tr` の出力に合わせている。

use std::io::Write;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_tr");

fn run_env(args: &[&str], stdin: &[u8], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    // 出力が大きい場合に詰まらないよう、標準入力は別スレッドで書く。
    // 標準入力を読まない場合に書き込みが EPIPE になっても無視する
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
    run_env(args, stdin, &[])
}

/// 正常に終わることを確認して標準出力を返す。
fn stdout(args: &[&str], stdin: &[u8]) -> Vec<u8> {
    let out = run(args, stdin);
    assert_eq!(
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).as_ref()
        ),
        (Some(0), ""),
        "{args:?}"
    );
    out.stdout
}

/// 失敗することを確認して標準エラーを返す。
fn failure(args: &[&str]) -> String {
    let out = run(args, b"input");
    assert_eq!(out.status.code(), Some(1), "{args:?}");
    assert!(out.stdout.is_empty(), "{args:?}");
    String::from_utf8(out.stderr).unwrap()
}

#[test]
fn translates() {
    assert_eq!(stdout(&["a-z", "A-Z"], b"hello world"), b"HELLO WORLD");
    assert_eq!(stdout(&["[:upper:]", "[:lower:]"], b"HeLLo"), b"hello");
    assert_eq!(stdout(&["\\\\", "/"], b"a\\b"), b"a/b");
    // SET2 は最後の文字を繰り返して延ばす。-t なら SET1 を切り詰める
    assert_eq!(stdout(&["abcdef", "xy"], b"abcdef"), b"xyyyyy");
    assert_eq!(stdout(&["-t", "abcdef", "xy"], b"abcdef"), b"xycdef");
    assert_eq!(stdout(&["a-h", "x[y*]z"], b"abcdefgh"), b"xyyyyyyz");
    assert_eq!(stdout(&["[a*2]bc", "xyz"], b"abc"), b"yzz");
    assert_eq!(stdout(&["-c", "a-z", "."], b"a-b c\n"), b"a.b.c.");
}

#[test]
fn deletes_and_squeezes() {
    assert_eq!(stdout(&["-d", "lo"], b"hello world"), b"he wrd");
    assert_eq!(stdout(&["-cd", "a-z\\n"], b"hello, world!"), b"helloworld");
    assert_eq!(stdout(&["-s", "a-z "], b"aabbcc  dd"), b"abc d");
    assert_eq!(
        stdout(&["-cs", "a-z", "\\n"], b"hello  world"),
        b"hello\nworld"
    );
    // 削除してから圧縮する
    assert_eq!(stdout(&["-ds", "a", "b"], b"aaabbbccc"), b"bccc");
    assert_eq!(stdout(&["-ds", "x", "a"], b"axaxa"), b"a");
}

#[test]
fn binary_and_large_input() {
    let all: Vec<u8> = (0..=255u8).collect();
    let mut rotated = all[1..].to_vec();
    rotated.push(0);
    assert_eq!(stdout(&["\\000-\\377", "\\001-\\377\\000"], &all), rotated);

    // バッファの境界をまたぐ圧縮・削除
    let data: Vec<u8> = (0..3_000_000u32)
        .map(|i| b"aab  \n\nxy\0"[(i.wrapping_mul(2_654_435_761) >> 28) as usize % 10])
        .collect();
    let mut expected = Vec::new();
    for &b in &data {
        if b == b'x' || (b == b'a' || b == b' ') && expected.last() == Some(&b) {
            continue;
        }
        expected.push(b);
    }
    assert_eq!(stdout(&["-ds", "x", "a "], &data), expected);
}

#[test]
fn operand_errors() {
    let try_help = "Try 'tr --help' for more information.\n";
    assert_eq!(failure(&[]), format!("tr: missing operand\n{try_help}"));
    assert_eq!(
        failure(&["x"]),
        format!(
            "tr: missing operand after 'x'\nTwo strings must be given when translating.\n{try_help}"
        )
    );
    assert_eq!(
        failure(&["-ds", "a"]),
        format!(
            "tr: missing operand after 'a'\n\
             Two strings must be given when both deleting and squeezing repeats.\n{try_help}"
        )
    );
    assert_eq!(
        failure(&["-d", "a", "b"]),
        format!(
            "tr: extra operand 'b'\n\
             Only one string may be given when deleting without squeezing repeats.\n{try_help}"
        )
    );
    assert_eq!(
        failure(&["a", "b", "c"]),
        format!("tr: extra operand 'c'\n{try_help}")
    );
    assert_eq!(
        failure(&["-x", "a"]),
        format!("tr: invalid option -- 'x'\n{try_help}")
    );
    // 最初のオペランド以降はオプションとして扱わない
    assert_eq!(stdout(&["a", "-d"], b"abc"), b"-bc");
}

#[test]
fn spec_errors() {
    let cases: &[(&[&str], &str)] = &[
        (
            &["z-a", "x"],
            "range-endpoints of 'z-a' are in reverse collating sequence order",
        ),
        (&["[:foo:]", "x"], "invalid character class 'foo'"),
        (&["[:a\\001:]", "x"], "invalid character class 'a\\\\001'"),
        (&["[::]", "x"], "missing character class name '[::]'"),
        (&["[==]", "x"], "missing equivalence class character '[==]'"),
        (
            &["[=ab=]", "x"],
            "ab: equivalence class operand must be a single character",
        ),
        (
            &["[a*-1]", "x"],
            "invalid repeat count '-1' in [c*n] construct",
        ),
        (
            &["[a*]", "x"],
            "the [c*] repeat construct may not appear in string1",
        ),
        (
            &["a", "[x*][y*]"],
            "only one [c*] repeat construct may appear in string2",
        ),
        (
            &["-ds", "a", "[x*]"],
            "the [c*] construct may appear in string2 only when translating",
        ),
        (
            &["a", "[=a=]"],
            "[=c=] expressions may not appear in string2 when translating",
        ),
        (
            &["a-z", "[:digit:]"],
            "when translating, the only character classes that may appear in\n\
             string2 are 'upper' and 'lower'",
        ),
        (
            &["a-z", "[:upper:]"],
            "misaligned [:upper:] and/or [:lower:] construct",
        ),
        (
            &["[:upper:]0-9", "[:lower:]"],
            "when translating with string1 longer than string2,\n\
             the latter string must not end with a character class",
        ),
        (
            &["a-c", ""],
            "when not truncating set1, string2 must be non-empty",
        ),
        (
            &["-c", "[:upper:]", "xy"],
            "when translating with complemented character classes,\n\
             string2 must map all characters in the domain to one",
        ),
        (
            &["[a*18446744073709551614]b", "x"],
            "too many characters in set",
        ),
    ];
    for (args, msg) in cases {
        assert_eq!(failure(args), format!("tr: {msg}\n"), "{args:?}");
    }
}

#[test]
fn warnings() {
    let out = run(&["\\400", "xy"], b"\x20\x30\x40");
    assert_eq!(out.stdout, b"xy@");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "tr: warning: the ambiguous octal escape \\400 is being\n\
         \tinterpreted as the 2-byte sequence \\040, 0\n"
    );
    let out = run(&["a\\", "xy"], b"a\\b");
    assert_eq!(out.stdout, b"xyb");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "tr: warning: an unescaped backslash at end of string is not portable\n"
    );
    // 文字列がバックスラッシュ 1 文字だけの場合 (先頭で桁あふれしないこと)
    let out = run(&["\\", "x"], b"a\\b");
    assert!(out.status.success());
    assert_eq!(out.stdout, b"axb");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "tr: warning: an unescaped backslash at end of string is not portable\n"
    );
}

#[test]
fn quotes_depend_on_locale() {
    let out = run_env(&["x"], b"", &[("LC_ALL", "C.UTF-8")]);
    assert!(String::from_utf8(out.stderr)
        .unwrap()
        .starts_with("tr: missing operand after \u{2018}x\u{2019}\n"));
    // -A は C ロケールにする
    let out = run_env(&["-A", "x"], b"", &[("LC_ALL", "C.UTF-8")]);
    assert!(String::from_utf8(out.stderr)
        .unwrap()
        .starts_with("tr: missing operand after 'x'\n"));
}

#[test]
fn help_and_version() {
    let help = fsh_testutil::assert_help(
        BIN,
        &["--help"],
        "Usage: tr [OPTION]... STRING1 [STRING2]\n",
    );
    assert!(
        help.contains("  -c, -C, --complement    use the complement of ARRAY1\n"),
        "{help}"
    );
    fsh_testutil::assert_version(BIN, &["--version"], "tr");
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let mut child = Command::new(BIN)
        .args(["a", "b"])
        .stdin(Stdio::piped())
        .stdout(fsh_testutil::dev_full())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"abc").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "tr: write error: No space left on device\n"
    );
}

/// 警告を標準エラーに書けなければ、GNU の `close_stdout` と同じく終了コードは 1 (出力はそのまま)。
#[cfg(target_os = "linux")]
#[test]
fn stderr_write_failure() {
    for err in [
        fsh_testutil::dev_full(),
        std::fs::File::open("/dev/null").unwrap(),
    ] {
        let mut child = Command::new(BIN)
            .args(["a\\", "b"])
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(err)
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"a\\c").unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.stdout, b"bbc");
        assert_eq!(out.status.code(), Some(1));
    }
}

/// 大きな入出力が続いたら、既定の容量のパイプを広げる (`fsh_common::pipegrow`)。
#[cfg(target_os = "linux")]
#[test]
fn large_transfers_grow_the_pipes() {
    let cmd = || {
        let mut cmd = Command::new(BIN);
        cmd.args(["a-z", "A-Z"]).env("LC_ALL", "C");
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

/// 1 つのメッセージで送れない大きさの出力は、GNU と同じ単位に分けてソケットへ送る。
#[cfg(target_os = "linux")]
#[test]
fn long_messages() {
    let dir = fsh_testutil::fresh_dir(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("long_messages"),
    );
    let path = dir.join("f");
    let data = b"0123456\n".repeat(50_000);
    std::fs::write(&path, &data).expect("write");
    let mut cmd = Command::new(BIN);
    cmd.args(["0", "x"]);
    // 1 つ目は、上限が 4 KiB と 8 KiB の間になる大きさ
    for send_buffer in [3000, 30_000] {
        cmd.stdin(std::fs::File::open(&path).expect("open"));
        fsh_testutil::assert_long_messages(
            &mut cmd,
            send_buffer,
            &b"x123456\n".repeat(50_000),
            4096,
        );
    }
}
