//! `nl` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `nl` の出力に合わせている。

use fsh_testutil::{stderr_of, workdir};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_nl");

const TRY: &str = "Try 'nl --help' for more information.\n";

fn nl_env(dir: &Path, args: &[&str], stdin: &[u8], env: &[(&str, &str)]) -> Output {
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
    // 出力が大きくても詰まらないよう、別スレッドで書き込む
    let writer = std::thread::spawn(move || {
        let _ = pipe.write_all(&data);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

fn nl_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    nl_env(dir, args, stdin, &[])
}

/// 標準入力から読み、標準出力を返す (終了コード 0 を確認する)。
fn nl(args: &[&str], stdin: &[u8]) -> Vec<u8> {
    let out = nl_in(Path::new("."), args, stdin);
    assert_eq!(out.status.code(), Some(0), "{:?}", stderr_of(&out));
    assert!(out.stderr.is_empty(), "{:?}", stderr_of(&out));
    out.stdout
}

/// 終了コード 1 と標準エラーの内容を確認する (標準出力は空)。
fn assert_fails(out: &Output, stderr: &str) {
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty(), "{:?}", out.stdout);
    assert_eq!(stderr_of(out), stderr);
}

fn fails(args: &[&str], stderr: &str) {
    assert_fails(&nl_in(Path::new("."), args, b"a\n"), stderr);
}

#[test]
fn default_numbers_nonempty_lines() {
    assert_eq!(nl(&[], b"a\n\nb\n"), b"     1\ta\n       \n     2\tb\n");
    assert_eq!(nl(&[], b""), b"");
    // 改行で終わらない最後の行には改行を補う
    assert_eq!(nl(&[], b"x"), b"     1\tx\n");
    // NUL を含む行は空行ではない
    assert_eq!(nl(&[], b"\0\n"), b"     1\t\0\n");
}

#[test]
fn styles() {
    let input = b"a\n\nb\n";
    assert_eq!(nl(&["-ba"], input), b"     1\ta\n     2\t\n     3\tb\n");
    assert_eq!(nl(&["-bn"], input), b"       a\n       \n       b\n");
    assert_eq!(
        nl(&["--body-numbering=pb"], input),
        b"       a\n       \n     1\tb\n"
    );
    // 方式は先頭の 1 文字だけを見る
    assert_eq!(nl(&["-b", "all"], input), nl(&["-ba"], input));
}

#[test]
fn number_format_width_and_separator() {
    assert_eq!(
        nl(&["-ba", "-nrz", "-w3", "-s|"], b"a\n\nb"),
        b"001|a\n002|\n003|b\n"
    );
    assert_eq!(nl(&["-nln", "-w4"], b"a\n"), b"1   \ta\n");
    assert_eq!(nl(&["-nrz", "-w5", "-v-12"], b"a\n"), b"-0012\ta\n");
    assert_eq!(nl(&["-w1", "-v-123"], b"a\n"), b"-123\ta\n");
    assert_eq!(nl(&["-s", "", "-w2"], b"a\n\n"), b" 1a\n  \n");
    assert_eq!(nl(&["-s", "::", "-w2"], b"\n"), b"    \n");
}

#[test]
fn start_and_increment() {
    assert_eq!(
        nl(&["-v", "-2", "-i", "3", "-w2"], b"a\nb\nc\n"),
        b"-2\ta\n 1\tb\n 4\tc\n"
    );
    assert_eq!(nl(&["-i", "0", "-w1"], b"a\nb\n"), b"1\ta\n1\tb\n");
}

#[test]
fn join_blank_lines() {
    assert_eq!(
        nl(&["-ba", "-l2", "-w1"], b"\n\n\n\n\na\n"),
        b"  \n1\t\n  \n2\t\n  \n3\ta\n"
    );
    // -ba 以外では効果が無い
    assert_eq!(nl(&["-l2", "-w1"], b"\n\na\n"), b"  \n  \n1\ta\n");
}

#[test]
fn sections() {
    let input = b"\\:\\:\\:\nh\n\\:\\:\nb\n\\:\nf\n\\:\\:\nb2\n";
    assert_eq!(
        nl(&["-ha", "-fa", "-w1"], input),
        b"\n1\th\n\n1\tb\n\n1\tf\n\n1\tb2\n"
    );
    assert_eq!(
        nl(&["-ha", "-fa", "-p", "-w1"], input),
        b"\n1\th\n\n2\tb\n\n3\tf\n\n4\tb2\n"
    );
    // 既定ではヘッダーとフッターに番号を付けない
    assert_eq!(nl(&["-w1"], input), b"\n  h\n\n1\tb\n\n  f\n\n1\tb2\n");
    // 区切りの後ろに余分な文字があれば本文の行
    assert_eq!(nl(&["-w1"], b"\\:\\:x\n"), b"1\t\\:\\:x\n");
}

#[test]
fn section_delimiters() {
    // 1 文字なら 2 文字目は ':'
    assert_eq!(nl(&["-d", "x", "-w1"], b"x:x:\na\n"), b"\n1\ta\n");
    assert_eq!(nl(&["-d", "ab", "-w1"], b"ababab\na\n"), b"\n  a\n");
    // GNU 拡張: 3 文字以上
    assert_eq!(nl(&["-d", "abc", "-w1"], b"abc\nabcd\n"), b"\n  abcd\n");
    // 空文字列は区切りを無効にする
    assert_eq!(nl(&["-d", "", "-w1"], b"\\:\n"), b"1\t\\:\n");
}

#[test]
fn regex_styles() {
    let input = b"foo\nbar\nfoobar\n{1}\n";
    assert_eq!(
        nl(&["-bp^foo", "-w1"], input),
        b"1\tfoo\n  bar\n2\tfoobar\n  {1}\n"
    );
    assert_eq!(
        nl(&["-bpo\\{2\\}b", "-w1"], input),
        b"  foo\n  bar\n1\tfoobar\n  {1}\n"
    );
    assert_eq!(
        nl(&["-bp\\{1\\}", "-w1"], input),
        b"  foo\n  bar\n  foobar\n1\t{1}\n"
    );
    assert_eq!(
        nl(&["-bp\\(o\\)\\1\\|^b", "-w1"], input),
        b"1\tfoo\n2\tbar\n3\tfoobar\n  {1}\n"
    );
    // UTF-8 ロケールでは `.` は 1 文字
    let utf8 = nl_env(
        Path::new("."),
        &["-bp^.$", "-w1"],
        "é\n".as_bytes(),
        &[("LC_ALL", "C.UTF-8")],
    );
    assert_eq!(utf8.stdout, "1\té\n".as_bytes());
    assert_eq!(nl(&["-bp^.$", "-w1"], "é\n".as_bytes()), "  é\n".as_bytes());
}

#[test]
fn regex_errors() {
    fails(&["-bp\\("], "nl: Unmatched ( or \\(\n");
    fails(&["-hp["], "nl: Invalid regular expression\n");
    fails(&["-fpa\\{1"], "nl: Unmatched \\{\n");
    fails(&["-bp[[:foo:]]"], "nl: Invalid character class name\n");
    fails(&["-bpa\\{99999\\}"], "nl: Regular expression too big\n");
    fails(&["-bp\\1"], "nl: Invalid back reference\n");
}

#[test]
fn invalid_styles_and_formats() {
    fails(
        &["-b", "x"],
        &format!("nl: invalid body numbering style: 'x'\n{TRY}"),
    );
    fails(
        &["-hq", "-f", "", "-n", "rnn"],
        &format!(
            "nl: invalid header numbering style: 'q'\n\
             nl: invalid footer numbering style: ''\n\
             nl: invalid line numbering format: 'rnn'\n{TRY}"
        ),
    );
    // 方式の誤りの後でも --help は有効
    let out = nl_in(Path::new("."), &["-bx", "--help"], b"");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(stderr_of(&out), "nl: invalid body numbering style: 'x'\n");
    assert!(out.stdout.starts_with(b"Usage: nl [OPTION]... [FILE]...\n"));
    // UTF-8 ロケールの引用符
    let out = nl_env(Path::new("."), &["-bx"], b"", &[("LC_ALL", "C.UTF-8")]);
    assert_fails(
        &out,
        &format!("nl: invalid body numbering style: \u{2018}x\u{2019}\n{TRY}"),
    );
}

#[test]
fn invalid_numbers() {
    fails(&["-v", "x"], "nl: invalid starting line number: 'x'\n");
    fails(&["-i", "1k"], "nl: invalid line number increment: '1k'\n");
    fails(
        &["-v", "9223372036854775808"],
        "nl: invalid starting line number: '9223372036854775808': \
         Value too large for defined data type\n",
    );
    fails(
        &["-l", "0"],
        "nl: invalid line number of blank lines: '0': Numerical result out of range\n",
    );
    fails(
        &["-l", "-9999999999"],
        "nl: invalid line number of blank lines: '-9999999999': \
         Value too large for defined data type\n",
    );
    fails(
        &["-w", "-5"],
        "nl: invalid line number field width: '-5': Numerical result out of range\n",
    );
    fails(
        &["-w", "2147483648"],
        "nl: invalid line number field width: '2147483648': \
         Value too large for defined data type\n",
    );
    // 数値の誤りはその場で終了する (それまでの方式の誤りは表示済み)
    fails(
        &["-bx", "-vq", "-hy"],
        "nl: invalid body numbering style: 'x'\nnl: invalid starting line number: 'q'\n",
    );
}

#[test]
fn getopt_errors_continue() {
    fails(
        &["--bogus", "-b", "x"],
        &format!("nl: unrecognized option '--bogus'\nnl: invalid body numbering style: 'x'\n{TRY}"),
    );
    fails(
        &["-b"],
        &format!("nl: option requires an argument -- 'b'\n{TRY}"),
    );
    fails(
        &["--n"],
        &format!(
            "nl: option '--n' is ambiguous; possibilities: '--no-renumber' \
             '--number-separator' '--number-width' '--number-format'\n{TRY}"
        ),
    );
}

#[test]
fn line_number_overflow() {
    let out = nl_in(Path::new("."), &["-v", "9223372036854775807"], b"a\nb\n");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"9223372036854775807\ta\n");
    assert_eq!(stderr_of(&out), "nl: line number overflow\n");
    // 番号を戻すセクションではあふれが解消する
    assert_eq!(
        nl(&["-v", "9223372036854775807", "-w1"], b"a\n\\:\\:\nb\n"),
        b"9223372036854775807\ta\n\n9223372036854775807\tb\n"
    );
}

#[test]
fn files_and_numbering_continues() {
    let dir = workdir!("files");
    std::fs::write(dir.join("a"), b"a1\na2").unwrap();
    std::fs::write(dir.join("b"), b"b1\n").unwrap();
    let out = nl_in(&dir, &["-w1", "a", "-", "b"], b"s1\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout, b"1\ta1\n2\ta2\n3\ts1\n4\tb1\n");
}

#[test]
fn missing_files_and_directories() {
    let dir = workdir!("missing");
    std::fs::write(dir.join("a"), b"x\n").unwrap();
    std::fs::create_dir(dir.join("sub")).unwrap();
    let enoent = fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2));
    let out = nl_in(&dir, &["-w1", "nonexistent", "a", "a b"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"1\tx\n");
    assert_eq!(
        stderr_of(&out),
        format!("nl: nonexistent: {enoent}\nnl: 'a b': {enoent}\n")
    );
    let out = nl_in(&dir, &["sub"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr_of(&out), "nl: sub: Is a directory\n");
}

#[test]
fn posixly_correct_stops_at_first_operand() {
    let dir = workdir!("posix");
    std::fs::write(dir.join("a"), b"x\n").unwrap();
    let out = nl_in(&dir, &["a", "-ba"], b"");
    assert_eq!(out.status.code(), Some(0));
    let out = nl_env(&dir, &["a", "-ba"], b"", &[("POSIXLY_CORRECT", "1")]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"     1\tx\n");
}

#[test]
fn long_lines() {
    let mut input = vec![b'x'; 1 << 20];
    input.push(b'\n');
    input.extend_from_slice(b"yy");
    let out = nl(&["-w1"], &input);
    let mut expected = b"1\t".to_vec();
    expected.extend_from_slice(&input);
    expected.extend_from_slice(b"\n");
    expected.splice(2 + (1 << 20) + 1..2 + (1 << 20) + 1, *b"2\t");
    assert_eq!(out, expected);
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(BIN, &["--help"], "Usage: nl [OPTION]... [FILE]...\n");
    fsh_testutil::assert_version(BIN, &["--vers"], "nl");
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
    // 出力は 64 KiB 以下ずつ書くので広げない
    assert_eq!((stdin, stdout), (256 << 10, 64 << 10));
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
    let expected: String = (1..=50_000).map(|i| format!("{i:6}\t0123456\n")).collect();
    let mut cmd = Command::new(BIN);
    cmd.arg(&path);
    // 1 つ目は、上限が 4 KiB と 8 KiB の間になる大きさ
    for send_buffer in [3000, 30_000] {
        fsh_testutil::assert_long_messages(&mut cmd, send_buffer, expected.as_bytes(), 4096);
    }
}
